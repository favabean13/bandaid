//! Shapes of control flow made structured, each checked by `spirv-val` (where installed).

use super::super::{builtin, cap, deco, exec, validate};
use super::*;

/// A compute program around a function under test: `x` is the lane's global index, `out[x]` a
/// storage buffer word.
struct T {
    b: Builder,
    f: Func,
    u32t: u32,
    boolt: u32,
    x: u32,
    buf: u32,
    ptr: u32,
    gid_var: u32,
    v3: u32,
}

impl T {
    /// The function with `n` blocks (block 0 loads `x`); every block ends `Unreachable` until set.
    fn new(n: usize) -> T {
        let mut b = Builder::new();
        b.capability(cap::SHADER);
        let u32t = b.ty_int(32);
        let boolt = b.ty_bool();
        let v3 = b.ty_vector(u32t, 3);
        let in_v3 = b.ty_pointer(storage::INPUT, v3);
        let gid_var = b.variable(in_v3, storage::INPUT, None);
        b.decorate(gid_var, deco::BUILT_IN, &[builtin::GLOBAL_INVOCATION_ID]);
        let rta = b.ty_runtime_array(u32t, 4);
        let block = b.named_struct("Words", &[rta], |b, id| {
            b.decorate(id, deco::BLOCK, &[]);
            b.member_decorate(id, 0, deco::OFFSET, &[0]);
        });
        let pb = b.ty_pointer(storage::STORAGE_BUFFER, block);
        let buf = b.variable(pb, storage::STORAGE_BUFFER, None);
        b.decorate(buf, deco::DESCRIPTOR_SET, &[0]);
        b.decorate(buf, deco::BINDING, &[0]);
        let ptr = b.ty_pointer(storage::STORAGE_BUFFER, u32t);
        let mut f = Func::default();
        for _ in 0..n {
            f.block(&mut b);
        }
        let (gid, x) = (b.id(), b.id());
        f.blocks[0]
            .body
            .push(Ins::new(op::LOAD, v3, gid, vec![A::Id(gid_var)]));
        f.blocks[0].body.push(Ins::new(
            op::COMPOSITE_EXTRACT,
            u32t,
            x,
            vec![A::Id(gid), A::Lit(0)],
        ));
        T {
            b,
            f,
            u32t,
            boolt,
            x,
            buf,
            ptr,
            gid_var,
            v3,
        }
    }

    fn k(&mut self, v: u32) -> u32 {
        self.b.const_u32(self.u32t, v)
    }

    /// `x < k`, computed in `blk`.
    fn cond(&mut self, blk: usize, k: u32) -> u32 {
        let (c, kk) = (self.b.id(), self.k(k));
        self.f.blocks[blk].body.push(Ins::new(
            op::U_LESS_THAN,
            self.boolt,
            c,
            vec![A::Id(self.x), A::Id(kk)],
        ));
        c
    }

    /// `x + k`, computed in `blk`.
    fn val(&mut self, blk: usize, k: u32) -> u32 {
        let (v, kk) = (self.b.id(), self.k(k));
        self.f.blocks[blk].body.push(Ins::new(
            op::I_ADD,
            self.u32t,
            v,
            vec![A::Id(self.x), A::Id(kk)],
        ));
        v
    }

    fn store(&mut self, blk: usize, v: u32) {
        let (at, zero) = (self.b.id(), self.k(0));
        self.f.blocks[blk].body.push(Ins::new(
            op::ACCESS_CHAIN,
            self.ptr,
            at,
            vec![A::Id(self.buf), A::Id(zero), A::Id(self.x)],
        ));
        self.f.blocks[blk]
            .body
            .push(Ins::new(op::STORE, 0, 0, vec![A::Id(at), A::Id(v)]));
    }

    fn phi(&mut self, blk: usize, incoming: Vec<(u32, usize)>) -> u32 {
        let res = self.b.id();
        self.f.blocks[blk].phis.push(Phi {
            ty: self.u32t,
            res,
            incoming,
        });
        res
    }

    fn br(&mut self, blk: usize, to: usize) {
        self.f.blocks[blk].term = Term::Br(to);
    }

    fn cbr(&mut self, blk: usize, k: u32, t: usize, e: usize) {
        let c = self.cond(blk, k);
        self.f.blocks[blk].term = Term::CondBr(c, t, e);
    }

    fn ret(&mut self, blk: usize) {
        self.f.blocks[blk].term = Term::Ret;
    }

    /// Structures, repairs, writes and validates; the module's text for messages.
    #[track_caller]
    fn check(mut self) {
        self.f.structurize(&mut self.b).unwrap();
        self.f.repair(&mut self.b);
        let void = self.b.ty_void();
        let fty = self.b.ty_function(void, &[]);
        let main = self.b.id();
        self.f.write(&mut self.b, main, void, fty);
        self.b
            .entry_point(exec::GL_COMPUTE, main, "main", &[self.gid_var, self.buf]);
        self.b
            .execution_mode(main, exec::MODE_LOCAL_SIZE, &[32, 1, 1]);
        let _ = (self.v3, self.boolt);
        let words = self.b.finish();
        if let Some(Err(e)) = validate(&words) {
            let path = std::env::temp_dir().join(format!("larp-cfg-{}.spv", std::process::id()));
            std::fs::write(&path, super::super::bytes(&words)).unwrap();
            panic!("spirv-val refused the module ({}):\n{e}", path.display());
        }
    }
}

#[test]
fn if_then() {
    let mut t = T::new(3);
    let v = t.val(0, 1);
    t.cbr(0, 5, 1, 2);
    let w = t.val(1, 2);
    t.br(1, 2);
    let p = t.phi(2, vec![(v, 0), (w, 1)]);
    t.store(2, p);
    t.ret(2);
    t.check();
}

#[test]
fn nested_ifs_ending_on_one_block() {
    let mut t = T::new(5);
    t.cbr(0, 5, 1, 4);
    t.cbr(1, 3, 2, 3);
    let a = t.val(2, 1);
    t.br(2, 4);
    let b = t.val(3, 2);
    t.br(3, 4);
    let c = t.val(0, 3);
    let p = t.phi(4, vec![(a, 2), (b, 3), (c, 0)]);
    t.store(4, p);
    t.ret(4);
    t.check();
}

#[test]
fn loop_with_breaks_and_continues() {
    // 1: header (while), 2: test, 3: continue, 4: break or continue, 5: after
    let mut t = T::new(6);
    let zero = t.k(0);
    t.br(0, 1);
    let i = t.b.id();
    let i3 = t.val(3, 1);
    let i4 = t.val(4, 2);
    t.f.blocks[1].phis.push(Phi {
        ty: t.u32t,
        res: i,
        incoming: vec![(zero, 0), (i3, 3), (i4, 4)],
    });
    t.cbr(1, 100, 2, 5);
    t.cbr(2, 50, 3, 4);
    t.br(3, 1);
    t.cbr(4, 7, 5, 1);
    let p = t.phi(5, vec![(i, 1), (i4, 4)]);
    t.store(5, p);
    t.ret(5);
    t.check();
}

#[test]
fn loop_leaving_to_two_places() {
    let mut t = T::new(7);
    t.br(0, 1);
    t.cbr(1, 9, 2, 5);
    let a = t.val(2, 4);
    t.cbr(2, 3, 6, 3);
    t.br(3, 1);
    let c = t.val(1, 1);
    t.store(5, c);
    t.ret(5);
    // 6 reads a value of the loop body directly (2 dominated 6 before the exits met)
    t.store(6, a);
    t.ret(6);
    t.check();
}

#[test]
fn break_out_of_two_loops() {
    let mut t = T::new(10);
    t.br(0, 1);
    t.cbr(1, 9, 2, 9);
    t.cbr(2, 8, 3, 8);
    t.cbr(3, 2, 9, 4);
    t.br(4, 2);
    t.br(8, 1);
    let a = t.val(1, 1);
    let b = t.val(3, 2);
    let p = t.phi(9, vec![(a, 1), (b, 3)]);
    t.store(9, p);
    t.ret(9);
    t.check();
}

#[test]
fn returns_at_the_top() {
    let mut t = T::new(5);
    t.cbr(0, 5, 1, 2);
    let a = t.val(1, 1);
    t.store(1, a);
    t.ret(1);
    t.cbr(2, 9, 3, 4);
    t.br(3, 4);
    t.ret(4);
    t.check();
}

#[test]
fn return_inside_a_loop() {
    let mut t = T::new(5);
    t.br(0, 1);
    t.cbr(1, 9, 2, 4);
    t.cbr(2, 4, 3, 1);
    let a = t.val(2, 7);
    t.store(3, a);
    t.ret(3);
    t.ret(4);
    t.check();
}

#[test]
fn a_selection_ending_on_a_loop_header() {
    let mut t = T::new(4);
    t.cbr(0, 5, 1, 2);
    t.br(1, 2);
    t.cbr(2, 3, 2, 3);
    t.ret(3);
    t.check();
}

#[test]
fn the_entry_is_a_loop_header() {
    let mut t = T::new(2);
    let c = t.cond(0, 3);
    t.f.blocks[0].term = Term::CondBr(c, 0, 1);
    t.ret(1);
    t.check();
}

#[test]
fn do_while() {
    let mut t = T::new(4);
    t.br(0, 1);
    let a = t.val(1, 1);
    t.br(1, 2);
    t.cbr(2, 6, 1, 3);
    t.store(3, a);
    t.ret(3);
    t.check();
}

#[test]
fn a_loop_that_never_ends() {
    let mut t = T::new(4);
    t.br(0, 1);
    t.cbr(1, 2, 2, 3);
    let a = t.val(2, 1);
    t.store(2, a);
    t.br(2, 1);
    t.br(3, 1);
    t.check();
}

#[test]
fn nested_loops_sharing_an_exit() {
    // the inner loop's exit is the outer loop's continue block
    let mut t = T::new(6);
    t.br(0, 1);
    t.br(1, 2);
    t.cbr(2, 4, 3, 4);
    t.br(3, 2);
    t.cbr(4, 8, 1, 5);
    t.ret(5);
    t.check();
}

#[test]
fn ifs_inside_a_loop_meeting_at_the_latch() {
    let mut t = T::new(6);
    t.br(0, 1);
    t.cbr(1, 3, 2, 3);
    t.br(2, 4);
    t.cbr(3, 7, 4, 5);
    t.br(4, 1);
    t.ret(5);
    t.check();
}

/// Random programs of nested ifs, loops, breaks, continues and returns.
#[test]
fn random_structured_programs() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    // LARP_CFG_CASES and LARP_CFG_BUDGET run more and larger ones
    let cases: u32 = std::env::var("LARP_CFG_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let size: i32 = std::env::var("LARP_CFG_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    for case in 0..cases {
        let mut t = T::new(1);
        let mut budget = size;
        let exit = t.f.block(&mut t.b);
        t.ret(exit);
        let mut g = Gen {
            next: &mut next,
            budget: &mut budget,
        };
        let first = g.region(&mut t, exit, None, 0);
        t.br(0, first);
        let words_case = case;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.check()));
        if let Err(e) = r {
            panic!("case {words_case}: {:?}", e.downcast_ref::<String>());
        }
    }
}

struct Gen<'a> {
    next: &'a mut dyn FnMut() -> u64,
    budget: &'a mut i32,
}

impl Gen<'_> {
    /// Blocks for a region that goes on to `after`; inside a loop, `lp` is (continue, break). The
    /// region's first block.
    fn region(&mut self, t: &mut T, after: usize, lp: Option<(usize, usize)>, depth: u32) -> usize {
        let start = t.f.block(&mut t.b);
        *self.budget -= 1;
        let pick = if *self.budget <= 0 || depth > 5 {
            0
        } else {
            (self.next)() % 7
        };
        let k = ((self.next)() % 64) as u32;
        match pick {
            // straight on
            0 => {
                let v = t.val(start, k);
                t.store(start, v);
                t.br(start, after);
            }
            // if / else
            1 | 2 => {
                let join = t.f.block(&mut t.b);
                let a = self.region(t, join, lp, depth + 1);
                let b = if pick == 1 {
                    join
                } else {
                    self.region(t, join, lp, depth + 1)
                };
                t.cbr(start, k, a, b);
                let rest = self.region(t, after, lp, depth + 1);
                t.br(join, rest);
            }
            // a loop
            3 => {
                let header = t.f.block(&mut t.b);
                let exit = t.f.block(&mut t.b);
                let body = self.region(t, header, Some((header, exit)), depth + 1);
                t.cbr(header, k, body, exit);
                t.br(start, header);
                let rest = self.region(t, after, lp, depth + 1);
                t.br(exit, rest);
            }
            // a break or a continue, where there is a loop
            4 | 5 if lp.is_some() => {
                let (cont, brk) = lp.unwrap();
                let rest = self.region(t, after, lp, depth + 1);
                t.cbr(start, k, if pick == 4 { brk } else { cont }, rest);
            }
            // a return
            _ => {
                let r = t.f.block(&mut t.b);
                let v = t.val(r, k);
                t.store(r, v);
                t.ret(r);
                let rest = self.region(t, after, lp, depth + 1);
                t.cbr(start, k, r, rest);
            }
        }
        start
    }
}

/// Random reducible graphs: forward edges anywhere ahead, back edges to dominators, phis where
/// blocks meet, and values used far from where they are made. Not structured as they come.
#[test]
fn random_reducible_graphs() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let cases: u32 = std::env::var("LARP_CFG_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let size: u64 = std::env::var("LARP_CFG_BUDGET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(24);
    let only: Option<u32> = std::env::var("LARP_CFG_ONLY")
        .ok()
        .and_then(|v| v.parse().ok());
    for case in 0..cases {
        let n = 3 + (next() % size) as usize;
        let mut t = T::new(n);
        // forward edges
        for i in 0..n {
            let ahead = |r: u64| i + 1 + (r % 5) as usize;
            let k = (next() % 64) as u32;
            match next() % 8 {
                _ if i + 1 >= n => t.ret(i),
                0 if i > 0 => t.ret(i),
                1 | 2 => t.br(i, ahead(next()).min(n - 1)),
                _ => {
                    let a = ahead(next()).min(n - 1);
                    let mut e = ahead(next()).min(n - 1);
                    if e == a {
                        e = if a + 1 < n { a + 1 } else { i + 1 };
                    }
                    t.cbr(i, k, a, e);
                }
            }
        }
        // back edges, to a block that dominates the one they leave
        let dom = t.f.dom();
        for j in 1..n {
            if !dom.reached(j) || next() % 4 != 0 {
                continue;
            }
            let mut ancestors = vec![j];
            let mut x = j;
            while x != 0 {
                x = dom.idom[x];
                ancestors.push(x);
            }
            let to = ancestors[(next() % ancestors.len() as u64) as usize];
            let k = (next() % 64) as u32;
            match t.f.blocks[j].term {
                Term::Br(s) => {
                    let c = t.cond(j, k);
                    t.f.blocks[j].term = Term::CondBr(c, to, s);
                }
                Term::CondBr(c, a, _) if next() % 2 == 0 => {
                    t.f.blocks[j].term = Term::CondBr(c, a, to)
                }
                _ => {}
            }
        }
        // values: one per block, stored where a block it dominates runs; phis where blocks meet
        let mut v = vec![0u32; n];
        let mut preds = vec![Vec::new(); n];
        for i in 0..n {
            v[i] = t.val(i, (next() % 64) as u32);
            let (s, k) = succs(t.f.blocks[i].term);
            for &x in &s[..k] {
                if !preds[x].contains(&i) {
                    preds[x].push(i);
                }
            }
        }
        for i in 1..n {
            if dom.reached(i) && next() % 2 == 0 {
                let mut x = i;
                for _ in 0..next() % 4 {
                    if x != 0 {
                        x = dom.idom[x];
                    }
                }
                let w = v[x];
                t.store(i, w);
            }
            if preds[i].len() >= 2 {
                let incoming = preds[i].iter().map(|&p| (v[p], p)).collect();
                let r = t.phi(i, incoming);
                t.store(i, r);
            }
        }
        if only.is_some_and(|o| o != case) {
            continue;
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.check()));
        if let Err(e) = r {
            panic!("case {case}: {:?}", e.downcast_ref::<String>());
        }
    }
}
