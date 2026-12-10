//! A function's blocks in SSA form, made structured for SPIR-V.
//!
//! The translator's control flow is the console program's: reducible (`crate::structure`), but with no
//! declared structure. SPIR-V for Vulkan needs every conditional branch and every loop to declare
//! where it ends (`OpSelectionMerge`, `OpLoopMerge`), with rules on how a construct may be left.
//! [`Func::structurize`] makes the graph so:
//!
//! 1. The entry block gets no predecessors (a block of its own in front when it had some).
//! 2. Each loop (a header and the blocks that reach a back edge to it) gets one continue block,
//!    which every back edge goes through, and one exit: where its exits go to more than one block,
//!    they go to one new block instead, which goes on to where each came from by a number the exits
//!    set (the loop's merge). A header whose own branch is not a test to leave gets a block after
//!    it for that branch, since a header declares one construct only.
//! 3. Each other conditional branch that is not a break or a continue of its loop declares the
//!    first block every path from it that stays in its loop meets (its immediate post-dominator,
//!    the loop's continue block being the end of the loop body, a return the end of the program).
//!    A block is the merge of one construct only: where an inner and an outer construct would end
//!    on one block, the inner one ends on a new block in front of it.
//!
//! The new blocks only forward control; values a phi took from the edges they now stand on are
//! forwarded by phis of their own. Afterwards [`Func::repair`] gives each value that no longer
//! dominates one of its uses (exits now meet before going on) a function variable it is stored to
//! and loaded from, and [`Func::write`] writes the blocks in an order where each follows its
//! dominator.

use std::collections::HashMap;

use super::{Builder, inst, op, storage};

/// What the structurizer does, on stderr, in tests run with `LARP_CFG_TRACE` set.
macro_rules! trace {
    ($($t:tt)*) => {
        #[cfg(test)]
        if std::env::var_os("LARP_CFG_TRACE").is_some() {
            eprintln!($($t)*);
        }
    };
}

/// An operand: an id, or a literal word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum A {
    Id(u32),
    Lit(u32),
}

/// An instruction of a block's body: opcode, result type and result id (0: none), operands.
#[derive(Clone, Debug)]
pub struct Ins {
    pub op: u16,
    pub ty: u32,
    pub res: u32,
    pub args: Vec<A>,
}

impl Ins {
    pub fn new(op: u16, ty: u32, res: u32, args: Vec<A>) -> Self {
        Self { op, ty, res, args }
    }
}

#[derive(Clone, Debug)]
pub struct Phi {
    pub ty: u32,
    pub res: u32,
    /// (value, predecessor block).
    pub incoming: Vec<(u32, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Term {
    Br(usize),
    /// Condition id, then the targets when true and when false.
    CondBr(u32, usize, usize),
    Ret,
    Unreachable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Merge {
    Selection(usize),
    /// Merge block, continue target.
    Loop(usize, usize),
}

#[derive(Clone, Debug)]
pub struct Block {
    pub label: u32,
    pub phis: Vec<Phi>,
    pub body: Vec<Ins>,
    pub term: Term,
    pub merge: Option<Merge>,
}

/// One function's blocks; block 0 is the entry.
#[derive(Default)]
pub struct Func {
    pub blocks: Vec<Block>,
}

fn succs(t: Term) -> ([usize; 2], usize) {
    match t {
        Term::Br(a) => ([a, 0], 1),
        Term::CondBr(_, a, b) if a == b => ([a, 0], 1),
        Term::CondBr(_, a, b) => ([a, b], 2),
        Term::Ret | Term::Unreachable => ([0, 0], 0),
    }
}

/// Dominators of the blocks reached from the entry.
struct Dom {
    idom: Vec<usize>,
    /// Pre- and post-order numbers in the dominator tree (dominance by interval).
    pre: Vec<u32>,
    post: Vec<u32>,
    depth: Vec<u32>,
    rpo: Vec<usize>,
}

const NONE: usize = usize::MAX;

impl Dom {
    fn reached(&self, b: usize) -> bool {
        self.idom[b] != NONE
    }
    fn dominates(&self, a: usize, b: usize) -> bool {
        self.reached(a)
            && self.reached(b)
            && self.pre[a] <= self.pre[b]
            && self.post[b] <= self.post[a]
    }
}

/// A loop: its header, continue block (after [`Func::structurize`]'s second step), and the blocks of
/// its body.
#[derive(Clone)]
struct Loop {
    header: usize,
    latches: Vec<usize>,
    body: Vec<bool>,
}

/// What a block is to the constructs: at most one of these.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Merge(usize),
    Continue(usize),
}

impl Func {
    /// A new block (terminated by `Unreachable` until told otherwise); its index.
    pub fn block(&mut self, b: &mut Builder) -> usize {
        self.blocks.push(Block {
            label: b.id(),
            phis: Vec::new(),
            body: Vec::new(),
            term: Term::Unreachable,
            merge: None,
        });
        self.blocks.len() - 1
    }

    fn preds(&self) -> Vec<Vec<usize>> {
        let mut p = vec![Vec::new(); self.blocks.len()];
        for (i, b) in self.blocks.iter().enumerate() {
            let (s, n) = succs(b.term);
            for &t in &s[..n] {
                if !p[t].contains(&i) {
                    p[t].push(i);
                }
            }
        }
        p
    }

    fn dom(&self) -> Dom {
        let n = self.blocks.len();
        // reverse postorder from the entry
        let mut order = Vec::with_capacity(n);
        let mut seen = vec![false; n];
        let mut stack: Vec<(usize, usize)> = vec![(0, 0)];
        seen[0] = true;
        while let Some(&mut (b, ref mut i)) = stack.last_mut() {
            let (s, k) = succs(self.blocks[b].term);
            if *i < k {
                let t = s[*i];
                *i += 1;
                if !seen[t] {
                    seen[t] = true;
                    stack.push((t, 0));
                }
            } else {
                order.push(b);
                stack.pop();
            }
        }
        order.reverse();
        let mut index = vec![NONE; n];
        for (i, &b) in order.iter().enumerate() {
            index[b] = i;
        }
        let preds = self.preds();
        let mut idom = vec![NONE; n];
        idom[0] = 0;
        let mut changed = true;
        while changed {
            changed = false;
            for &b in &order[1..] {
                let mut new = NONE;
                for &p in &preds[b] {
                    if idom[p] == NONE {
                        continue;
                    }
                    new = if new == NONE {
                        p
                    } else {
                        let (mut x, mut y) = (p, new);
                        while x != y {
                            while index[x] > index[y] {
                                x = idom[x];
                            }
                            while index[y] > index[x] {
                                y = idom[y];
                            }
                        }
                        x
                    };
                }
                if idom[b] != new {
                    idom[b] = new;
                    changed = true;
                }
            }
        }
        // the dominator tree's intervals
        let mut kids = vec![Vec::new(); n];
        for &b in &order[1..] {
            kids[idom[b]].push(b);
        }
        let (mut pre, mut post, mut depth) = (vec![0; n], vec![0; n], vec![0; n]);
        let mut clock = 0;
        let mut stack = vec![(0usize, 0usize)];
        pre[0] = 0;
        while let Some(&mut (b, ref mut i)) = stack.last_mut() {
            if *i < kids[b].len() {
                let k = kids[b][*i];
                *i += 1;
                clock += 1;
                pre[k] = clock;
                depth[k] = depth[b] + 1;
                stack.push((k, 0));
            } else {
                clock += 1;
                post[b] = clock;
                stack.pop();
            }
        }
        Dom {
            idom,
            pre,
            post,
            depth,
            rpo: order,
        }
    }

    /// The loops, by header; `Err` for a graph that is not reducible.
    fn loops(&self, dom: &Dom) -> Result<Vec<Loop>, String> {
        let n = self.blocks.len();
        let mut by_header: HashMap<usize, Vec<usize>> = HashMap::new();
        // Retreating edges by a depth-first walk: each must go to a block that dominates its source.
        let mut state = vec![0u8; n]; // 0 new, 1 on the stack, 2 done
        let mut stack = vec![(0usize, 0usize)];
        state[0] = 1;
        while let Some(&mut (b, ref mut i)) = stack.last_mut() {
            let (s, k) = succs(self.blocks[b].term);
            if *i < k {
                let t = s[*i];
                *i += 1;
                match state[t] {
                    0 => {
                        state[t] = 1;
                        stack.push((t, 0));
                    }
                    1 => {
                        if !dom.dominates(t, b) {
                            return Err("the control flow is not reducible".into());
                        }
                        by_header.entry(t).or_default().push(b);
                    }
                    _ => {}
                }
            } else {
                state[b] = 2;
                stack.pop();
            }
        }
        let preds = self.preds();
        let mut loops: Vec<Loop> = by_header
            .into_iter()
            .map(|(header, latches)| {
                let mut body = vec![false; n];
                body[header] = true;
                let mut work: Vec<usize> = latches.clone();
                while let Some(b) = work.pop() {
                    if !body[b] {
                        body[b] = true;
                        work.extend(preds[b].iter().copied().filter(|&p| dom.reached(p)));
                    }
                }
                Loop {
                    header,
                    latches,
                    body,
                }
            })
            .collect();
        loops.sort_by_key(|l| dom.pre[l.header]);
        Ok(loops)
    }

    fn retarget(&mut self, from: usize, old: usize, new: usize) {
        let t = &mut self.blocks[from].term;
        *t = match *t {
            Term::Br(a) if a == old => Term::Br(new),
            Term::CondBr(c, a, b) => Term::CondBr(
                c,
                if a == old { new } else { a },
                if b == old { new } else { b },
            ),
            other => other,
        };
    }

    /// A new block on the edges from `sources` to `to`: they go to it, it goes to `to`, and the phis of
    /// `to` take what they took from `sources` from it (through a phi of its own where they are
    /// several). Its index.
    fn forward(&mut self, to: usize, sources: &[usize], b: &mut Builder) -> usize {
        let f = self.block(b);
        self.blocks[f].term = Term::Br(to);
        for &s in sources {
            self.retarget(s, to, f);
        }
        let phis = std::mem::take(&mut self.blocks[to].phis);
        let mut kept = Vec::with_capacity(phis.len());
        for mut p in phis {
            let (moved, stay): (Vec<_>, Vec<_>) = p
                .incoming
                .into_iter()
                .partition(|(_, from)| sources.contains(from));
            p.incoming = stay;
            if moved.is_empty() {
                // (no source fed this phi: an edge the phi has no entry for yet)
            } else if moved.len() == 1 {
                p.incoming.push((moved[0].0, f));
            } else {
                let res = b.id();
                self.blocks[f].phis.push(Phi {
                    ty: p.ty,
                    res,
                    incoming: moved,
                });
                p.incoming.push((res, f));
            }
            kept.push(p);
        }
        self.blocks[to].phis = kept;
        f
    }

    /// Makes the function structured (the module comment's steps); `Err` where it cannot.
    pub fn structurize(&mut self, b: &mut Builder) -> Result<(), String> {
        self.simplify();
        // 1. An entry with no predecessors.
        if self.preds()[0].iter().any(|_| true) {
            let old = std::mem::replace(
                &mut self.blocks[0],
                Block {
                    label: b.id(),
                    phis: Vec::new(),
                    body: Vec::new(),
                    term: Term::Unreachable,
                    merge: None,
                },
            );
            self.blocks.push(old);
            let moved = self.blocks.len() - 1;
            for i in 0..self.blocks.len() {
                if i != 0 {
                    self.retarget(i, 0, moved);
                }
                for p in &mut self.blocks[i].phis {
                    for e in &mut p.incoming {
                        if e.1 == 0 {
                            e.1 = moved;
                        }
                    }
                }
            }
            // The variables the entry declares stay at the top of the function.
            let vars: Vec<Ins> = {
                let body = &mut self.blocks[moved].body;
                let k = body.iter().take_while(|i| i.op == op::VARIABLE).count();
                body.drain(..k).collect()
            };
            self.blocks[0].body = vars;
            self.blocks[0].term = Term::Br(moved);
        }
        // 2. Loops: one continue block and one exit each; headers that only head their loop.
        let mut done: Vec<usize> = Vec::new();
        let mut loop_info: HashMap<usize, (usize, usize)> = HashMap::new();
        loop {
            let dom = self.dom();
            let loops = self.loops(&dom)?;
            let Some(l) = loops.into_iter().find(|l| !done.contains(&l.header)) else {
                break;
            };
            let h = l.header;
            let (merge, cont) = self.normalise_loop(l, b);
            trace!(
                "loop {} merge {} continue {}",
                self.blocks[h].label, self.blocks[merge].label, self.blocks[cont].label
            );
            done.push(h);
            loop_info.insert(h, (merge, cont));
        }
        // 3. Constructs left for several blocks: a funnel in front of those blocks, outer ones first,
        // before any merge is chosen (a funnel moves edges a chosen merge would depend on).
        let mut funnels = 0;
        'again: loop {
            let dom = self.dom();
            let loops = self.loops(&dom)?;
            let mut heads: Vec<usize> = dom
                .rpo
                .iter()
                .copied()
                .filter(|&i| {
                    !loop_info.contains_key(&i)
                        && matches!(self.blocks[i].term, Term::CondBr(_, t, f) if t != f)
                })
                .collect();
            heads.sort_by_key(|&i| (dom.depth[i], dom.pre[i]));
            for h in heads {
                let inner = innermost(&loops, h);
                if self.breaks_or_continues(h, inner, &loop_info) {
                    continue;
                }
                let exits = self.exits(h, inner, &loop_info, &HashMap::new(), &dom);
                if exits.len() >= 2 {
                    funnels += 1;
                    if funnels > 4 * self.blocks.len() {
                        return Err(format!(
                            "a conditional branch whose paths leave it for {} different blocks",
                            exits.len()
                        ));
                    }
                    self.funnel(&exits, inner, &mut loop_info, &dom, b);
                    continue 'again;
                }
            }
            break;
        }
        // 4. Every header's merge, outer constructs first.
        let mut role: HashMap<usize, Role> = HashMap::new();
        // conditional branches that break or continue: they declare nothing
        let mut settled: Vec<usize> = Vec::new();
        // the merges already declared (made while converting: the discard diamonds)
        for (i, blk) in self.blocks.iter().enumerate() {
            if let Some(Merge::Selection(m)) = blk.merge {
                role.insert(m, Role::Merge(i));
            }
        }
        for (&h, &(_, c)) in &loop_info {
            role.insert(c, Role::Continue(h));
        }
        // each loop's merge is its own from the start, the innermost loop's where they share one:
        // an outer construct ending there too then puts a block of its own in front of it
        {
            let dom = self.dom();
            let mut by_depth: Vec<(usize, usize)> =
                loop_info.iter().map(|(&h, &(m, _))| (h, m)).collect();
            by_depth.sort_by_key(|&(h, _)| dom.depth[h]);
            for (h, m) in by_depth {
                if !matches!(role.get(&m), Some(Role::Continue(_))) {
                    role.insert(m, Role::Merge(h));
                }
            }
        }
        loop {
            let dom = self.dom();
            // the next header to settle, the outermost first
            let mut pending: Vec<usize> = dom
                .rpo
                .iter()
                .copied()
                .filter(|&i| {
                    self.blocks[i].merge.is_none()
                        && !settled.contains(&i)
                        && (loop_info.contains_key(&i)
                            || matches!(self.blocks[i].term, Term::CondBr(_, t, f) if t != f))
                })
                .collect();
            pending.sort_by_key(|&i| (dom.depth[i], dom.pre[i]));
            let Some(&h) = pending.first() else { break };
            if let Some(&(m, c)) = loop_info.get(&h) {
                let m = self.claim(h, m, &mut role, &dom, &mut loop_info, b);
                self.blocks[h].merge = Some(Merge::Loop(m, c));
                continue;
            }
            let loops = self.loops(&dom)?;
            let inner = innermost(&loops, h);
            if self.breaks_or_continues(h, inner, &loop_info) {
                settled.push(h);
                continue;
            }
            let exits = self.exits(h, inner, &loop_info, &role, &dom);
            let m = match exits[..] {
                [m] => self.claim(h, m, &mut role, &dom, &mut loop_info, b),
                [] => match self.post_dominator(h, inner, &loop_info, &dom) {
                    Some(m) => self.claim(h, m, &mut role, &dom, &mut loop_info, b),
                    None => {
                        let u = self.block(b);
                        role.insert(u, Role::Merge(h));
                        u
                    }
                },
                _ => {
                    funnels += 1;
                    if funnels > 4 * self.blocks.len() {
                        return Err(format!(
                            "a conditional branch whose paths leave it for {} different blocks",
                            exits.len()
                        ));
                    }
                    self.funnel(&exits, inner, &mut loop_info, &dom, b);
                    continue;
                }
            };
            self.blocks[h].merge = Some(Merge::Selection(m));
        }
        self.thin();
        Ok(())
    }

    /// Takes out the blocks that only go on to another and that no construct names: their
    /// predecessors, all in the same construct as they are, go straight on.
    fn thin(&mut self) {
        let mut named = vec![false; self.blocks.len()];
        for blk in &self.blocks {
            match blk.merge {
                Some(Merge::Selection(m)) => named[m] = true,
                Some(Merge::Loop(m, c)) => {
                    named[m] = true;
                    named[c] = true;
                }
                None => {}
            }
        }
        let mut preds = self.preds();
        for f in 1..self.blocks.len() {
            let blk = &self.blocks[f];
            let Term::Br(t) = blk.term else { continue };
            if named[f]
                || t == f
                || !blk.phis.is_empty()
                || !blk.body.is_empty()
                || blk.merge.is_some()
            {
                continue;
            }
            // a predecessor that goes to `t` already would branch to it twice
            if preds[f].iter().any(|&p| p == f || preds[t].contains(&p)) {
                continue;
            }
            let from = std::mem::take(&mut preds[f]);
            for &p in &from {
                self.retarget(p, f, t);
            }
            for phi in &mut self.blocks[t].phis {
                if let Some(k) = phi.incoming.iter().position(|e| e.1 == f) {
                    let v = phi.incoming.remove(k).0;
                    phi.incoming.extend(from.iter().map(|&p| (v, p)));
                }
            }
            preds[t].retain(|&p| p != f);
            preds[t].extend(from.iter().copied());
            self.blocks[f].term = Term::Unreachable;
        }
    }

    /// Branches with one target branch unconditionally.
    fn simplify(&mut self) {
        for blk in &mut self.blocks {
            if let Term::CondBr(_, a, b) = blk.term
                && a == b
            {
                blk.term = Term::Br(a);
            }
        }
    }

    /// Step 2 for loop `l`: its merge and continue block.
    fn normalise_loop(&mut self, l: Loop, b: &mut Builder) -> (usize, usize) {
        let h = l.header;
        // the continue block
        let cont = if l.latches.len() == 1
            && l.latches[0] != h
            && self.blocks[l.latches[0]].term == Term::Br(h)
        {
            l.latches[0]
        } else {
            self.forward(h, &l.latches, b)
        };
        let mut body = l.body.clone();
        body.resize(self.blocks.len(), false);
        body[cont] = true;
        // the exits
        let mut targets: Vec<usize> = Vec::new();
        let mut exiting: Vec<usize> = Vec::new();
        for (i, blk) in self.blocks.iter().enumerate() {
            if !body[i] {
                continue;
            }
            let (s, k) = succs(blk.term);
            for &t in &s[..k] {
                if !body[t] {
                    if !targets.contains(&t) {
                        targets.push(t);
                    }
                    if !exiting.contains(&i) {
                        exiting.push(i);
                    }
                }
            }
        }
        let merge = match targets.len() {
            0 => self.block(b),
            // a block of its own where the one target is reached from outside the loop too
            1 if self.preds()[targets[0]].iter().all(|p| body[*p]) => targets[0],
            1 => self.forward(targets[0], &exiting, b),
            _ => self.exit_hub(&targets, &exiting, &body, b),
        };
        // a header whose branch is no test to leave gets a block after it for the branch
        if let Term::CondBr(_, t, f) = self.blocks[h].term
            && t != merge
            && f != merge
        {
            let h2 = self.block(b);
            self.blocks[h2].term = self.blocks[h].term;
            self.blocks[h].term = Term::Br(h2);
            // phis of the targets name the block they come from
            let (s, k) = succs(self.blocks[h2].term);
            for &t in &s[..k] {
                for p in &mut self.blocks[t].phis {
                    for e in &mut p.incoming {
                        if e.1 == h {
                            e.1 = h2;
                        }
                    }
                }
            }
        }
        (merge, cont)
    }

    /// One exit for a loop whose exits go to several `targets`: the exiting blocks go to a new
    /// block with the number of their target in a phi, and from there a chain of tests goes on to
    /// each target. The targets' phis take their values through phis of the new block. Its index.
    fn exit_hub(
        &mut self,
        targets: &[usize],
        exiting: &[usize],
        body: &[bool],
        b: &mut Builder,
    ) -> usize {
        let u32t = b.ty_int(32);
        let boolt = b.ty_bool();
        let hub = self.block(b);
        let sel = b.id();
        let mut sel_in = Vec::new();
        // the values each target's phis take, by exiting block, to be carried
        let mut carried: Vec<Vec<(usize, Phi)>> = vec![Vec::new(); targets.len()];
        for (k, &t) in targets.iter().enumerate() {
            for p in &self.blocks[t].phis {
                carried[k].push((t, p.clone()));
            }
        }
        for &x in exiting {
            let term = self.blocks[x].term;
            let index = |t: usize| targets.iter().position(|&y| y == t);
            match term {
                Term::Br(t) => {
                    let k = index(t).unwrap();
                    sel_in.push((b.const_u32(u32t, k as u32), x));
                    self.blocks[x].term = Term::Br(hub);
                }
                Term::CondBr(c, t, f) => match (body[t], body[f]) {
                    (false, false) => {
                        let (kt, kf) = (index(t).unwrap(), index(f).unwrap());
                        let (ct, cf) = (b.const_u32(u32t, kt as u32), b.const_u32(u32t, kf as u32));
                        let v = b.id();
                        self.blocks[x].body.push(Ins::new(
                            op::SELECT,
                            u32t,
                            v,
                            vec![A::Id(c), A::Id(ct), A::Id(cf)],
                        ));
                        sel_in.push((v, x));
                        self.blocks[x].term = Term::Br(hub);
                    }
                    (true, false) => {
                        sel_in.push((b.const_u32(u32t, index(f).unwrap() as u32), x));
                        self.blocks[x].term = Term::CondBr(c, t, hub);
                    }
                    (false, true) => {
                        sel_in.push((b.const_u32(u32t, index(t).unwrap() as u32), x));
                        self.blocks[x].term = Term::CondBr(c, hub, f);
                    }
                    (true, true) => unreachable!(),
                },
                _ => unreachable!(),
            }
        }
        self.blocks[hub].phis.push(Phi {
            ty: u32t,
            res: sel,
            incoming: sel_in,
        });
        // The targets' phis: each value an exiting block gave goes through a phi of the hub (undefined
        // from the other exiting blocks), and the target takes it from its test block.
        let mut through: Vec<Vec<(u32, u32)>> = vec![Vec::new(); targets.len()]; // (old phi res, hub phi res)
        for (k, list) in carried.iter().enumerate() {
            for (_, p) in list {
                let undef = b.undef(p.ty);
                let incoming: Vec<(u32, usize)> = exiting
                    .iter()
                    .map(|&x| {
                        (
                            p.incoming.iter().find(|e| e.1 == x).map_or(undef, |e| e.0),
                            x,
                        )
                    })
                    .collect();
                let res = b.id();
                self.blocks[hub].phis.push(Phi {
                    ty: p.ty,
                    res,
                    incoming,
                });
                through[k].push((p.res, res));
            }
        }
        // the chain of tests
        let mut at = hub;
        let last = targets.len() - 1;
        for k in 0..last {
            let kc = b.const_u32(u32t, k as u32);
            let c = b.id();
            self.blocks[at]
                .body
                .push(Ins::new(op::I_EQUAL, boolt, c, vec![A::Id(sel), A::Id(kc)]));
            if k + 1 == last {
                self.blocks[at].term = Term::CondBr(c, targets[k], targets[last]);
                self.reroute_phis(targets[k], exiting, at, &through[k]);
                self.reroute_phis(targets[last], exiting, at, &through[last]);
            } else {
                let next = self.block(b);
                self.blocks[at].term = Term::CondBr(c, targets[k], next);
                self.reroute_phis(targets[k], exiting, at, &through[k]);
                at = next;
            }
        }
        hub
    }

    /// `t`'s phis drop their entries from `exiting` and take the hub's phi through `from`.
    fn reroute_phis(&mut self, t: usize, exiting: &[usize], from: usize, through: &[(u32, u32)]) {
        for p in &mut self.blocks[t].phis {
            p.incoming.retain(|e| !exiting.contains(&e.1));
            if let Some(&(_, hub_phi)) = through.iter().find(|(old, _)| *old == p.res) {
                p.incoming.push((hub_phi, from));
            }
        }
    }

    /// Gives header `h` block `m` as its merge, or a block in front of `m` where `m` is not `h`'s
    /// alone: it has a role, heads a loop, or is reached from outside `h`. Where an inner construct
    /// ends on `m`, that one takes a block of its own in front of `m` first. The merge.
    fn claim(
        &mut self,
        h: usize,
        m: usize,
        role: &mut HashMap<usize, Role>,
        dom: &Dom,
        headers: &mut HashMap<usize, (usize, usize)>,
        b: &mut Builder,
    ) -> usize {
        // the blocks made here, which `dom` does not know: each is dominated by the construct's header
        let mut made: Vec<(usize, usize)> = Vec::new();
        let from_region = |owner: usize, s: &Self, made: &[(usize, usize)]| -> Vec<usize> {
            // edges into m from blocks `owner` dominates, but not m's own back edges
            s.preds()[m]
                .iter()
                .copied()
                .filter(|&p| match made.iter().find(|x| x.0 == p) {
                    Some(&(_, o)) => o == owner || dom.dominates(owner, o),
                    None => {
                        dom.reached(p)
                            && dom.dominates(owner, p)
                            && !dom.dominates(m, p)
                            && s.blocks[p].term != Term::Unreachable
                    }
                })
                .collect()
        };
        if let Some(Role::Merge(other)) = role.get(&m).copied()
            && other != h
            && other != NONE
            && dom.dominates(h, other)
        {
            // the other construct is inside this one: it takes a new block in front of m
            let sources = from_region(other, self, &made);
            let f = self.forward(m, &sources, b);
            trace!(
                "  {} ends on {} in front of {}",
                self.blocks[other].label, self.blocks[f].label, self.blocks[m].label
            );
            made.push((f, other));
            role.insert(f, Role::Merge(other));
            role.remove(&m);
            match &mut self.blocks[other].merge {
                Some(Merge::Selection(x)) | Some(Merge::Loop(x, _)) => *x = f,
                None => {}
            }
            if let Some(v) = headers.get_mut(&other) {
                v.0 = f;
            }
        }
        trace!(
            "claim {} -> {} ({:?})",
            self.blocks[h].label,
            self.blocks[m].label,
            role.get(&m)
        );
        let alone = role.get(&m).is_none_or(|&r| r == Role::Merge(h))
            && (!headers.contains_key(&m) || m == h)
            && (dom.dominates(h, m) || !dom.reached(m));
        if alone {
            role.insert(m, Role::Merge(h));
            m
        } else {
            let sources = from_region(h, self, &made);
            let f = self.forward(m, &sources, b);
            trace!(
                "  {} ends on {} from {:?}",
                self.blocks[h].label,
                self.blocks[f].label,
                self.labels(&sources)
            );
            role.insert(f, Role::Merge(h));
            f
        }
    }

    /// Where a construct is left for several blocks (`targets`), from header `h` in loop `inner`:
    /// the edges to them from the blocks of the region that do not come after them go to one new
    /// block instead, which goes on to each by a number (as a loop's exits do). Loops whose merge
    /// was one of them, and whose exits now go to the new block, end on it.
    fn funnel(
        &mut self,
        targets: &[usize],
        inner: Option<&Loop>,
        loop_info: &mut HashMap<usize, (usize, usize)>,
        dom: &Dom,
        b: &mut Builder,
    ) {
        let n = self.blocks.len();
        let cont = inner.map(|l| loop_info[&l.header].1);
        let in_region = |x: usize| {
            dom.reached(x)
                && Some(x) != cont
                && match inner {
                    Some(l) => x < l.body.len() && l.body[x],
                    None => true,
                }
        };
        let back = |from: usize, to: usize| loop_info.contains_key(&to) && dom.dominates(to, from);
        // the blocks reached from the targets
        let mut after = vec![false; n];
        let mut stack: Vec<usize> = targets.to_vec();
        while let Some(x) = stack.pop() {
            if after[x] || !in_region(x) {
                continue;
            }
            after[x] = true;
            let (s, k) = succs(self.blocks[x].term);
            for &t in &s[..k] {
                if !back(x, t) {
                    stack.push(t);
                }
            }
        }
        let exiting: Vec<usize> = (0..n)
            .filter(|&x| {
                in_region(x) && !after[x] && {
                    let (s, k) = succs(self.blocks[x].term);
                    s[..k].iter().any(|t| targets.contains(t))
                }
            })
            .collect();
        let stays: Vec<bool> = (0..n).map(|t| !targets.contains(&t)).collect();
        let hub = self.exit_hub(targets, &exiting, &stays, b);
        trace!(
            "funnel {:?} from {:?} to {}",
            self.labels(targets),
            self.labels(&exiting),
            self.blocks[hub].label
        );
        // (a loop that comes after the targets keeps its exits, and so its merge)
        for (&lh, v) in loop_info.iter_mut() {
            if targets.contains(&v.0) && lh < after.len() && !after[lh] {
                v.0 = hub;
            }
        }
    }

    /// Whether conditional branch `h` breaks out of loop `inner` or continues it: such a branch
    /// declares no construct.
    fn breaks_or_continues(
        &self,
        h: usize,
        inner: Option<&Loop>,
        loop_info: &HashMap<usize, (usize, usize)>,
    ) -> bool {
        let (Some(l), Term::CondBr(_, t, f)) = (inner, self.blocks[h].term) else {
            return false;
        };
        let (m, c) = loop_info[&l.header];
        let m = match self.blocks[l.header].merge {
            Some(Merge::Loop(m2, _)) => m2,
            _ => m,
        };
        [t, f].iter().any(|&x| x == m || x == c)
    }

    /// Where the blocks `h` dominates (short of where an enclosing construct ends, in loop `inner` but for its continue block, or in the program)
    /// branch to blocks it does not, other than to `inner`'s merge or continue block and back edges:
    /// the blocks the construct `h` heads is left for.
    fn exits(
        &self,
        h: usize,
        inner: Option<&Loop>,
        loop_info: &HashMap<usize, (usize, usize)>,
        role: &HashMap<usize, Role>,
        dom: &Dom,
    ) -> Vec<usize> {
        let (cont, lmerge) = match inner {
            Some(l) => {
                let (m, c) = loop_info[&l.header];
                let m = match self.blocks[l.header].merge {
                    Some(Merge::Loop(m2, _)) => m2,
                    _ => m,
                };
                (Some(c), Some(m))
            }
            None => (None, None),
        };
        let inside = |x: usize| {
            dom.reached(x)
                && dom.dominates(h, x)
                && Some(x) != cont
                // where an enclosing construct ends is past this one, whoever reaches it
                && (x == h || !matches!(role.get(&x), Some(&Role::Merge(o)) if o != h && o != NONE && dom.dominates(o, h)))
                && inner.is_none_or(|l| x < l.body.len() && l.body[x])
        };
        let mut out = Vec::new();
        for &x in &dom.rpo {
            if !inside(x) {
                continue;
            }
            let (s, k) = succs(self.blocks[x].term);
            for &t in &s[..k] {
                let back = loop_info.contains_key(&t) && dom.dominates(t, x);
                if back || inside(t) || Some(t) == cont || Some(t) == lmerge || out.contains(&t) {
                    continue;
                }
                out.push(t);
            }
        }
        out
    }

    /// The first block every path from `h` meets, short of leaving: a path that returns, breaks
    /// out of loop `inner`, continues it, or goes round a loop inside, has left. `None` where the
    /// paths meet nowhere before they leave.
    fn post_dominator(
        &self,
        h: usize,
        inner: Option<&Loop>,
        loop_info: &HashMap<usize, (usize, usize)>,
        dom: &Dom,
    ) -> Option<usize> {
        let n = self.blocks.len();
        let cont = inner.map(|l| loop_info[&l.header].1);
        let in_region = |x: usize| match inner {
            Some(l) => x < l.body.len() && l.body[x] && Some(x) != cont,
            None => dom.reached(x),
        };
        // a back edge: to a loop header from a block of its loop
        let back = |from: usize, to: usize| loop_info.contains_key(&to) && dom.dominates(to, from);
        // where every path has left
        const OUT: usize = usize::MAX - 1;
        let mut pdom = vec![OUT; n];
        let mut depth = vec![0u32; n];
        let lca = |pdom: &[usize], depth: &[u32], mut a: usize, mut b: usize| -> usize {
            let d = |x: usize| if x == OUT { 0 } else { depth[x] };
            while a != b {
                if d(a) >= d(b) && a != OUT {
                    a = pdom[a];
                } else {
                    b = pdom[b];
                }
            }
            a
        };
        for &x in dom.rpo.iter().rev() {
            if !in_region(x) {
                continue;
            }
            let (s, k) = succs(self.blocks[x].term);
            let mut acc = NONE;
            for &t in &s[..k] {
                if back(x, t) || !in_region(t) {
                    continue;
                }
                acc = if acc == NONE {
                    t
                } else {
                    lca(&pdom, &depth, acc, t)
                };
            }
            pdom[x] = if acc == NONE { OUT } else { acc };
            depth[x] = if pdom[x] == OUT {
                1
            } else {
                depth[pdom[x]] + 1
            };
        }
        match pdom[h] {
            OUT => None,
            m => Some(m),
        }
    }

    /// Gives each value used where its definition no longer dominates the use a function variable:
    /// stored after the definition, loaded before each such use.
    pub fn repair(&mut self, b: &mut Builder) {
        let dom = self.dom();
        // where each value is defined: (block, position; usize::MAX for a phi)
        let mut def: HashMap<u32, (usize, usize, u32)> = HashMap::new();
        for (i, blk) in self.blocks.iter().enumerate() {
            for p in &blk.phis {
                def.insert(p.res, (i, NONE, p.ty));
            }
            for (k, ins) in blk.body.iter().enumerate() {
                if ins.res != 0 {
                    def.insert(ins.res, (i, k, ins.ty));
                }
            }
        }
        // whether value `v` may be read in block `at` as it is (the def-block of each value is fixed:
        // only positions within blocks move below)
        let def_block: HashMap<u32, usize> = def.iter().map(|(&v, &(d, _, _))| (v, d)).collect();
        let ok = |v: u32, at: usize| match def_block.get(&v) {
            None => true,
            Some(&d) => d == at || dom.dominates(d, at) || !dom.reached(at),
        };
        let mut demoted: Vec<u32> = Vec::new();
        for (i, blk) in self.blocks.iter().enumerate() {
            for ins in &blk.body {
                for a in &ins.args {
                    if let A::Id(v) = *a
                        && !ok(v, i)
                        && !demoted.contains(&v)
                    {
                        demoted.push(v);
                    }
                }
            }
            for p in &blk.phis {
                for &(v, from) in &p.incoming {
                    if !ok(v, from) && !demoted.contains(&v) {
                        demoted.push(v);
                    }
                }
            }
            if let Term::CondBr(c, ..) = blk.term
                && !ok(c, i)
                && !demoted.contains(&c)
            {
                demoted.push(c);
            }
        }
        if demoted.is_empty() {
            return;
        }
        let mut var_of: HashMap<u32, (u32, u32)> = HashMap::new(); // value -> (variable, type)
        let mut decls = Vec::new();
        for &v in &demoted {
            let (_, _, ty) = def[&v];
            let pty = b.ty_pointer(storage::FUNCTION, ty);
            let var = b.id();
            decls.push(Ins::new(
                op::VARIABLE,
                pty,
                var,
                vec![A::Lit(storage::FUNCTION)],
            ));
            var_of.insert(v, (var, ty));
        }
        // stores after the definitions
        for v in &demoted {
            let (d, k, _) = def[v];
            let (var, _) = var_of[v];
            let store = Ins::new(op::STORE, 0, 0, vec![A::Id(var), A::Id(*v)]);
            let at = if k == NONE {
                // after the block's variables (the entry's) and before its other instructions
                self.blocks[d]
                    .body
                    .iter()
                    .take_while(|i| i.op == op::VARIABLE)
                    .count()
            } else {
                k + 1
            };
            self.blocks[d].body.insert(at, store);
            // the positions after it moved
            for (_, e) in def.iter_mut() {
                if e.0 == d && e.1 != NONE && e.1 >= at {
                    e.1 += 1;
                }
            }
        }
        // loads before the uses
        for i in 0..self.blocks.len() {
            let mut body = Vec::with_capacity(self.blocks[i].body.len());
            for mut ins in std::mem::take(&mut self.blocks[i].body) {
                if ins.op != op::STORE
                    || !matches!(ins.args.get(1), Some(A::Id(v)) if var_of.contains_key(v) && def_block[v] == i)
                {
                    for a in &mut ins.args {
                        if let A::Id(v) = *a
                            && let Some(&(var, ty)) = var_of.get(&v)
                            && !ok(v, i)
                        {
                            let l = b.id();
                            body.push(Ins::new(op::LOAD, ty, l, vec![A::Id(var)]));
                            *a = A::Id(l);
                        }
                    }
                }
                body.push(ins);
            }
            self.blocks[i].body = body;
            if let Term::CondBr(c, t, f) = self.blocks[i].term
                && let Some(&(var, ty)) = var_of.get(&c)
                && !ok(c, i)
            {
                let l = b.id();
                self.blocks[i]
                    .body
                    .push(Ins::new(op::LOAD, ty, l, vec![A::Id(var)]));
                self.blocks[i].term = Term::CondBr(l, t, f);
            }
        }
        for i in 0..self.blocks.len() {
            let phis = std::mem::take(&mut self.blocks[i].phis);
            let mut kept = Vec::with_capacity(phis.len());
            for mut p in phis {
                for e in &mut p.incoming {
                    if let Some(&(var, ty)) = var_of.get(&e.0)
                        && !ok(e.0, e.1)
                    {
                        let l = b.id();
                        self.blocks[e.1]
                            .body
                            .push(Ins::new(op::LOAD, ty, l, vec![A::Id(var)]));
                        e.0 = l;
                    }
                }
                kept.push(p);
            }
            self.blocks[i].phis = kept;
        }
        // the variables at the top of the entry
        let mut entry = decls;
        entry.extend(std::mem::take(&mut self.blocks[0].body));
        self.blocks[0].body = entry;
    }

    /// Phis with exactly one entry per predecessor (undefined for an edge they had none for).
    fn fix_phis(&mut self, b: &mut Builder) {
        let dom = self.dom();
        let mut preds = self.preds();
        for p in &mut preds {
            p.retain(|&x| dom.reached(x));
        }
        for (i, blk) in self.blocks.iter_mut().enumerate() {
            for p in &mut blk.phis {
                let mut incoming = Vec::with_capacity(preds[i].len());
                for &from in &preds[i] {
                    let v = p
                        .incoming
                        .iter()
                        .find(|e| e.1 == from)
                        .map_or_else(|| b.undef(p.ty), |e| e.0);
                    incoming.push((v, from));
                }
                p.incoming = incoming;
            }
        }
    }

    /// Writes the function: `OpFunction` to `OpFunctionEnd`.
    pub fn write(&mut self, b: &mut Builder, id: u32, ret: u32, fty: u32) {
        // A block no path reaches is written only where a merge names it, and then as nothing but
        // `OpUnreachable`: it is no predecessor of anything.
        let dom = self.dom();
        for (i, blk) in self.blocks.iter_mut().enumerate() {
            if !dom.reached(i) {
                blk.phis.clear();
                blk.body.clear();
                blk.merge = None;
                blk.term = Term::Unreachable;
            }
        }
        self.fix_phis(b);
        let dom = self.dom();
        let mut order = dom.rpo.clone();
        // blocks no path reaches (a merge nothing goes to) come last
        for i in 0..self.blocks.len() {
            if !dom.reached(i) && self.is_named(i) {
                order.push(i);
            }
        }
        let f = b.functions();
        inst(f, op::FUNCTION, &[ret, id, 0, fty]);
        for &i in &order {
            let blk = &self.blocks[i];
            inst(f, op::LABEL, &[blk.label]);
            for p in &blk.phis {
                let mut ops = vec![p.ty, p.res];
                for &(v, from) in &p.incoming {
                    ops.push(v);
                    ops.push(self.blocks[from].label);
                }
                inst(f, op::PHI, &ops);
            }
            for ins in &blk.body {
                let mut ops = Vec::with_capacity(ins.args.len() + 2);
                if ins.ty != 0 {
                    ops.push(ins.ty);
                }
                if ins.res != 0 {
                    ops.push(ins.res);
                }
                ops.extend(ins.args.iter().map(|a| match *a {
                    A::Id(x) | A::Lit(x) => x,
                }));
                inst(f, ins.op, &ops);
            }
            match blk.merge {
                Some(Merge::Selection(m)) => {
                    inst(f, op::SELECTION_MERGE, &[self.blocks[m].label, 0])
                }
                Some(Merge::Loop(m, c)) => inst(
                    f,
                    op::LOOP_MERGE,
                    &[self.blocks[m].label, self.blocks[c].label, 0],
                ),
                None => {}
            }
            match blk.term {
                Term::Br(t) => inst(f, op::BRANCH, &[self.blocks[t].label]),
                Term::CondBr(c, t, e) => inst(
                    f,
                    op::BRANCH_CONDITIONAL,
                    &[c, self.blocks[t].label, self.blocks[e].label],
                ),
                Term::Ret => inst(f, op::RETURN, &[]),
                Term::Unreachable => inst(f, op::UNREACHABLE, &[]),
            }
        }
        inst(f, op::FUNCTION_END, &[]);
    }

    /// The blocks' labels, for traces.
    #[cfg(test)]
    fn labels(&self, x: &[usize]) -> Vec<u32> {
        x.iter().map(|&i| self.blocks[i].label).collect()
    }

    /// Whether a block no path reaches is named by a merge (and so must be written).
    fn is_named(&self, x: usize) -> bool {
        self.blocks.iter().any(|blk| match blk.merge {
            Some(Merge::Selection(m)) => m == x,
            Some(Merge::Loop(m, c)) => m == x || c == x,
            None => false,
        })
    }
}

/// The innermost loop block `h` is in, other than one it heads.
fn innermost(loops: &[Loop], h: usize) -> Option<&Loop> {
    loops
        .iter()
        .filter(|l| l.body[h] && l.header != h)
        .min_by_key(|l| l.body.iter().filter(|x| **x).count())
}

#[cfg(test)]
mod tests;
