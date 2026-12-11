//! Textures placed in pieces of heaps that stay: what D3D12 Memory Allocator does for
//! `larp-gpu`'s `texheap.rs` on D3D12 (its `d3d12ma/shim.cpp`), here in Rust over this crate's
//! heaps.
//!
//! The rules are the shim's:
//! - heaps of one size ([`TextureHeaps::new`]'s `block`) in two pools: small textures (at most
//!   [`SMALL_MOST`] bytes, neither targets nor multisampled) apart from the others, since tens of
//!   thousands of pieces of a few KiB taken and given back among pieces of megabytes leave free
//!   space no large texture fits in. (D3D12's split of targets from other textures is for its
//!   lowest heap tier; Vulkan has none. Vulkan also says the alignment each texture needs, so the
//!   shim's 4 KiB placement is what the driver answers anyway.)
//! - whether a pool may make a heap is the caller's word (`grow`: the budget's). Without it a
//!   texture takes free space of the heaps there are, and where none has room a heap is made
//!   all the same, which [`Placement::how`] says ([`How::PastTarget`]).
//! - a texture larger than a heap has a heap of its own ([`How::OwnHeap`]).
//! - a piece goes back when its texture is dropped (the caller drops it once no submission
//!   that names it runs), and holds what the texture before it held: nothing is cleared.
//!
//! A pool's piece is the best fit among its free ranges (the smallest that holds the texture at
//! its alignment); a range given back joins its neighbors. A heap left empty is given back to the
//! system while its pool keeps another empty one.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use ash::vk;

use crate::device::Device;
use crate::error::Result;
use crate::memory::{Heap, HeapKind, Image, ImageDesc, Texture};

/// The most a texture takes to go to the pool of small ones (the shim's `SMALL_MOST`).
pub const SMALL_MOST: u64 = 128 << 10;

/// Where a texture was put.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// A piece of a heap there was, or of one made with the caller's leave.
    InHeap,
    /// A heap made without the caller's leave: no heap there had room.
    PastTarget,
    /// A heap of its own: it is larger than a heap of the pools'.
    OwnHeap,
}

/// What [`TextureHeaps::texture`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The bytes the texture takes.
    pub bytes: u64,
    pub how: How,
    /// In the pool of small textures.
    pub small: bool,
}

/// The heaps' bytes and the pieces taken ([`TextureHeaps::bytes`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapBytes {
    /// The bytes of every heap: the pools' and the textures' own.
    pub all: u64,
    /// Of them, the bytes of pieces taken.
    pub taken: u64,
    /// The pools' heaps: how many, and their bytes.
    pub blocks: u64,
    pub block_bytes: u64,
}

struct Block<H> {
    heap: H,
    /// Free ranges: offset to length.
    free: BTreeMap<u64, u64>,
    taken: u64,
}

struct Pool<H> {
    blocks: Vec<Option<Block<H>>>,
    /// Every free range of every block, by length: (length, block, offset).
    by_size: BTreeSet<(u64, usize, u64)>,
}

impl<H> Default for Pool<H> {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            by_size: BTreeSet::new(),
        }
    }
}

impl<H> Pool<H> {
    fn empty_blocks(&self) -> usize {
        self.blocks
            .iter()
            .flatten()
            .filter(|b| b.taken == 0)
            .count()
    }

    /// The best fit for `size` at `align`: (block, the range's offset and length, where the
    /// piece starts).
    fn find(&self, size: u64, align: u64) -> Option<(usize, u64, u64, u64)> {
        self.by_size
            .range((size, 0, 0)..)
            .find_map(|&(len, block, offset)| {
                let at = offset.next_multiple_of(align);
                (at + size <= offset + len).then_some((block, offset, len, at))
            })
    }

    fn take(&mut self, block: usize, offset: u64, len: u64, at: u64, size: u64) {
        let b = self.blocks[block].as_mut().unwrap();
        b.free.remove(&offset);
        self.by_size.remove(&(len, block, offset));
        if at > offset {
            b.free.insert(offset, at - offset);
            self.by_size.insert((at - offset, block, offset));
        }
        let (end, piece_end) = (offset + len, at + size);
        if end > piece_end {
            b.free.insert(piece_end, end - piece_end);
            self.by_size.insert((end - piece_end, block, piece_end));
        }
        b.taken += size;
    }

    /// Gives `size` bytes at `at` of `block` back, joined with the free ranges beside them; the
    /// heap if it is then empty and the pool has another empty one.
    fn give(&mut self, block: usize, at: u64, size: u64) -> Option<H> {
        let b = self.blocks[block].as_mut().unwrap();
        b.taken -= size;
        let (mut start, mut end) = (at, at + size);
        if let Some((&o, &l)) = b.free.range(..at).next_back()
            && o + l == at
        {
            b.free.remove(&o);
            self.by_size.remove(&(l, block, o));
            start = o;
        }
        if let Some(&l) = b.free.get(&end) {
            b.free.remove(&end);
            self.by_size.remove(&(l, block, end));
            end += l;
        }
        b.free.insert(start, end - start);
        self.by_size.insert((end - start, block, start));
        if b.taken == 0 && self.empty_blocks() > 1 {
            let b = self.blocks[block].take().unwrap();
            for (&o, &l) in &b.free {
                self.by_size.remove(&(l, block, o));
            }
            return Some(b.heap);
        }
        None
    }

    fn add(&mut self, heap: H, size: u64) -> usize {
        let block = Block {
            heap,
            free: BTreeMap::from([(0, size)]),
            taken: 0,
        };
        let i = match self.blocks.iter().position(Option::is_none) {
            Some(i) => {
                self.blocks[i] = Some(block);
                i
            }
            None => {
                self.blocks.push(Some(block));
                self.blocks.len() - 1
            }
        };
        self.by_size.insert((size, i, 0));
        i
    }
}

#[derive(Default)]
struct Inner {
    /// [0] textures, [1] small textures.
    pools: [Pool<Arc<Heap>>; 2],
    /// Bytes of the textures' own heaps, and of pieces taken in the pools.
    own: u64,
    taken: u64,
}

/// The allocator: its pools, for the device's life (every texture holds it).
pub struct TextureHeaps {
    device: Arc<Device>,
    block: u64,
    inner: Arc<Mutex<Inner>>,
}

/// A texture placed by [`TextureHeaps`]: its piece goes back when it is dropped.
pub struct PlacedImage {
    // (dropped first: the image goes before its memory is given out again)
    pub image: Image,
    piece: Piece,
}

struct Piece {
    inner: Arc<Mutex<Inner>>,
    /// The pool and block, or none for a heap of its own.
    at: Option<(usize, usize)>,
    offset: u64,
    size: u64,
}

impl Drop for Piece {
    fn drop(&mut self) {
        let mut inner = lock(&self.inner);
        let freed = match self.at {
            Some((pool, block)) => {
                inner.taken -= self.size;
                inner.pools[pool].give(block, self.offset, self.size)
            }
            None => {
                inner.own -= self.size;
                None
            }
        };
        drop(inner);
        // (the heap is freed outside the lock)
        drop(freed);
    }
}

fn lock(inner: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    inner.lock().unwrap_or_else(|e| e.into_inner())
}

impl TextureHeaps {
    /// Pools of heaps of `block` bytes (`texheap.rs`' `BLOCK`, 64 MiB), none made yet.
    pub fn new(device: &Arc<Device>, block: u64) -> Self {
        Self {
            device: device.clone(),
            block,
            inner: Arc::default(),
        }
    }

    /// A texture of `desc` placed in a piece of a heap; with `grow`, its pool may make a heap for
    /// it (module comment).
    pub fn texture(&self, desc: ImageDesc, grow: bool) -> Result<(PlacedImage, Placement)> {
        let (size, align) = Image::allocation(&self.device, &desc);
        if size > self.block {
            let image = Image::committed(&self.device, desc)?;
            lock(&self.inner).own += image.heap.size;
            let size = image.heap.size;
            let placed = PlacedImage {
                image,
                piece: Piece {
                    inner: self.inner.clone(),
                    at: None,
                    offset: 0,
                    size,
                },
            };
            let placement = Placement {
                bytes: size,
                how: How::OwnHeap,
                small: false,
            };
            return Ok((placed, placement));
        }
        let small = size <= SMALL_MOST
            && !desc.render_target
            && !desc.depth_stencil
            && desc.samples == vk::SampleCountFlags::TYPE_1;
        let p = usize::from(small);
        let mut how = How::InHeap;
        let (block, at, heap) = {
            let mut inner = lock(&self.inner);
            let found = inner.pools[p].find(size, align);
            let (block, offset, len, at) = match found {
                Some(f) => f,
                None => {
                    if !grow {
                        how = How::PastTarget;
                    }
                    // (made under the lock: two textures that find no room make one heap)
                    let heap = Heap::new(&self.device, HeapKind::Default, self.block)?;
                    let block = inner.pools[p].add(heap, self.block);
                    (block, 0, self.block, 0)
                }
            };
            inner.pools[p].take(block, offset, len, at, size);
            inner.taken += size;
            let heap = inner.pools[p].blocks[block].as_ref().unwrap().heap.clone();
            (block, at, heap)
        };
        let piece = Piece {
            inner: self.inner.clone(),
            at: Some((p, block)),
            offset: at,
            size,
        };
        // (a texture not made gives its piece back as `piece` drops)
        let image = Image::placed(&heap, at, desc)?;
        let placement = Placement {
            bytes: size,
            how,
            small,
        };
        Ok((PlacedImage { image, piece }, placement))
    }

    /// The heaps' bytes and the pieces taken (`larp_d3d12ma_bytes` and `_blocks`). A piece given
    /// back is free space of its heap: letting textures go lowers `taken`, and as a rule not the
    /// card's memory in use.
    pub fn bytes(&self) -> HeapBytes {
        let inner = lock(&self.inner);
        let (blocks, block_bytes) = inner
            .pools
            .iter()
            .flat_map(|p| p.blocks.iter().flatten())
            .fold((0, 0), |(n, b), block| (n + 1, b + block.heap.size));
        HeapBytes {
            all: block_bytes + inner.own,
            taken: inner.taken + inner.own,
            blocks,
            block_bytes,
        }
    }
}

impl std::ops::Deref for PlacedImage {
    type Target = Image;
    fn deref(&self) -> &Image {
        &self.image
    }
}

impl Texture for PlacedImage {
    fn image(&self) -> vk::Image {
        self.image.raw
    }
    fn desc(&self) -> &ImageDesc {
        &self.image.desc
    }
    fn device(&self) -> &Arc<Device> {
        &self.image.heap.device
    }
}

impl PlacedImage {
    /// Where it lies: its heap and offset.
    pub fn place(&self) -> (&Arc<Heap>, u64) {
        (&self.image.heap, self.piece.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(pool: &Pool<()>, block: usize) -> Vec<(u64, u64)> {
        let b = pool.blocks[block].as_ref().unwrap();
        b.free.iter().map(|(&o, &l)| (o, l)).collect()
    }

    /// Takes the best fit, as `TextureHeaps::texture` does: (block, offset).
    fn place(pool: &mut Pool<()>, size: u64, align: u64) -> Option<(usize, u64)> {
        let (block, offset, len, at) = pool.find(size, align)?;
        pool.take(block, offset, len, at, size);
        Some((block, at))
    }

    /// The index agrees with the blocks' ranges.
    fn consistent(pool: &Pool<()>) {
        let from_blocks: BTreeSet<_> = pool
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| Some((i, b.as_ref()?)))
            .flat_map(|(i, b)| b.free.iter().map(move |(&o, &l)| (l, i, o)))
            .collect();
        assert_eq!(from_blocks, pool.by_size);
    }

    #[test]
    fn pieces_are_best_fits_at_their_alignment_and_join_again() {
        let mut pool = Pool::<()>::default();
        assert_eq!(pool.find(1, 1), None);
        let b = pool.add((), 1024);
        let a = place(&mut pool, 100, 64).unwrap();
        assert_eq!(a, (b, 0));
        // Aligned past the first piece: the gap before it stays free.
        let c = place(&mut pool, 200, 256).unwrap();
        assert_eq!(c, (b, 256));
        assert_eq!(ranges(&pool, b), vec![(100, 156), (456, 568)]);
        // The best fit: the smaller range that holds it.
        let d = place(&mut pool, 150, 4).unwrap();
        assert_eq!(d, (b, 100));
        assert_eq!(ranges(&pool, b), vec![(250, 6), (456, 568)]);
        consistent(&pool);
        // Given back, each joins what is free beside it.
        assert!(pool.give(b, 256, 200).is_none());
        assert_eq!(ranges(&pool, b), vec![(250, 774)]);
        assert!(pool.give(b, 0, 100).is_none());
        assert!(pool.give(b, 100, 150).is_none());
        assert_eq!(ranges(&pool, b), vec![(0, 1024)]);
        assert_eq!(pool.blocks[b].as_ref().unwrap().taken, 0);
        consistent(&pool);
    }

    #[test]
    fn an_empty_heap_goes_back_while_another_empty_one_stays() {
        let mut pool = Pool::<()>::default();
        let first = pool.add((), 100);
        let x = place(&mut pool, 100, 1).unwrap();
        assert_eq!(x, (first, 0));
        assert_eq!(pool.find(1, 1), None);
        let second = pool.add((), 100);
        let y = place(&mut pool, 60, 1).unwrap();
        assert_eq!(y, (second, 0));
        // The first empties while the second holds a piece: it stays, the pool's one empty heap.
        assert!(pool.give(first, 0, 100).is_none());
        // The second empties too: one of the two empty heaps goes.
        assert!(pool.give(second, 0, 60).is_some());
        assert!(pool.blocks[second].is_none());
        consistent(&pool);
        // A heap made again takes the empty slot.
        assert_eq!(pool.add((), 100), second);
        consistent(&pool);
    }

    #[test]
    fn many_pieces_taken_and_given_back_leave_the_heaps_whole() {
        // A stream of textures of many sizes, given back in another order.
        let mut pool = Pool::<()>::default();
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let block = 1 << 20;
        let mut held = Vec::new();
        for round in 0..2000 {
            let size = 1 + next() % (64 << 10);
            let align = 1 << (next() % 17);
            let got = match place(&mut pool, size, align) {
                Some(g) => g,
                None => {
                    pool.add((), block);
                    place(&mut pool, size, align).unwrap()
                }
            };
            assert_eq!(got.1 % align, 0);
            held.push((got.0, got.1, size));
            if round % 3 == 2 {
                let i = (next() % held.len() as u64) as usize;
                let (b, at, size) = held.swap_remove(i);
                pool.give(b, at, size);
            }
        }
        // No two pieces overlap.
        let mut sorted = held.clone();
        sorted.sort();
        for w in sorted.windows(2) {
            assert!(w[0].0 != w[1].0 || w[0].1 + w[0].2 <= w[1].1, "{w:?}");
        }
        consistent(&pool);
        for (b, at, size) in held {
            pool.give(b, at, size);
        }
        consistent(&pool);
        let left: Vec<_> = pool.blocks.iter().flatten().collect();
        assert_eq!(left.len(), 1, "one empty heap is kept");
        assert_eq!(left[0].free.len(), 1);
        assert_eq!(left[0].taken, 0);
    }
}
