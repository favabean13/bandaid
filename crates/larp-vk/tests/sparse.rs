//! Reserved buffers and tile mappings (`CreateReservedResource`, `UpdateTileMappings`): tiles
//! mapped to a heap's are written and read back, and a heap's tile mapped elsewhere in the
//! buffer brings its bytes with it.

mod common;

use std::sync::Arc;
use std::time::Duration;

use larp_vk::{
    Barrier, Buffer, Device, Fence, Heap, HeapKind, List, QueueKind, State, TILE, TileRange,
};

fn run(d: &Arc<Device>, list: &mut List, wait: (&Fence, u64), signal: (&Fence, u64)) {
    list.end().unwrap();
    d.queue(QueueKind::Graphics)
        .submit(d, &[list.raw], &[wait], &[signal])
        .unwrap();
}

#[test]
fn mapped_tiles_hold_their_heaps_bytes_wherever_they_are_mapped() {
    let Some(d) = common::device() else { return };
    if !d.caps.sparse_buffers {
        eprintln!("skipped: no sparse buffers");
        assert!(Buffer::reserved(&d, TILE).is_err());
        return;
    }
    // Four tiles, the last one short; a heap of two tiles.
    let buffer = Buffer::reserved(&d, 4 * TILE - 100).unwrap();
    assert_eq!(buffer.size, 4 * TILE - 100);
    assert_ne!(buffer.address, 0);
    // SAFETY: (nothing to view: it has no heap)
    assert!(unsafe { buffer.mapped() }.is_none());
    let heap = Heap::new(&d, HeapKind::Default, 2 * TILE).unwrap();
    let readback = Buffer::committed(&d, HeapKind::Readback, 3 * TILE).unwrap();
    let fence = Fence::new(&d, 0).unwrap();
    let queue = d.queue(QueueKind::Graphics);
    // Tile 1 to the heap's first, tile 3 (the short one) to its second.
    queue
        .map_tiles(
            &d,
            &buffer,
            &[
                TileRange {
                    tile: 1,
                    tiles: 1,
                    memory: Some((&heap, 0)),
                },
                TileRange {
                    tile: 3,
                    tiles: 1,
                    memory: Some((&heap, 1)),
                },
            ],
            &[],
            &[(&fence, 1)],
        )
        .unwrap();
    let mut first = List::new(&d, QueueKind::Graphics).unwrap();
    first.begin().unwrap();
    first.fill(&buffer, TILE, TILE, 0xAAAA_0001);
    first.fill(&buffer, 3 * TILE, TILE - 100, 0xBBBB_0003);
    first.barrier(&[Barrier::Buffer {
        buffer: &buffer,
        before: State::CopyDest,
        after: State::CopySource,
    }]);
    first.copy_buffer(&readback, 0, &buffer, TILE, TILE);
    first.copy_buffer(&readback, TILE, &buffer, 3 * TILE, TILE - 100);
    run(&d, &mut first, (&fence, 1), (&fence, 2));
    // Tile 1 to nothing, tile 0 to the heap's first: tile 0 now holds what tile 1 held.
    queue
        .map_tiles(
            &d,
            &buffer,
            &[
                TileRange {
                    tile: 1,
                    tiles: 1,
                    memory: None,
                },
                TileRange {
                    tile: 0,
                    tiles: 1,
                    memory: Some((&heap, 0)),
                },
            ],
            &[(&fence, 2)],
            &[(&fence, 3)],
        )
        .unwrap();
    let mut second = List::new(&d, QueueKind::Graphics).unwrap();
    second.begin().unwrap();
    second.copy_buffer(&readback, 2 * TILE, &buffer, 0, TILE);
    run(&d, &mut second, (&fence, 3), (&fence, 4));
    assert!(fence.wait(4, Some(Duration::from_secs(30))).unwrap());
    // SAFETY: the lists have run.
    let bytes = unsafe { readback.mapped() }.unwrap();
    let word = |at: u64| u32::from_le_bytes(bytes[at as usize..][..4].try_into().unwrap());
    let tile = |t: u64, len: u64| (0..len / 4).map(move |i| t * TILE + i * 4);
    assert!(tile(0, TILE).all(|a| word(a) == 0xAAAA_0001));
    assert!(tile(1, TILE - 100).all(|a| word(a) == 0xBBBB_0003));
    assert!(
        tile(2, TILE).all(|a| word(a) == 0xAAAA_0001),
        "moved with its memory"
    );
    // Out of the buffer, or a heap's tile past its end: refused.
    let out = |tile, memory| {
        queue.map_tiles(
            &d,
            &buffer,
            &[TileRange {
                tile,
                tiles: 1,
                memory,
            }],
            &[],
            &[],
        )
    };
    assert!(out(4, None).is_err());
    assert!(out(0, Some((&heap, 2))).is_err());
    // A buffer that is not reserved has no tiles.
    assert!(queue.map_tiles(&d, &readback, &[], &[], &[]).is_err());
    common::no_validation_errors(&d);
}
