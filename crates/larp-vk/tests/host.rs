//! The process's own memory as a heap (`OpenExistingHeapFromAddress`): the card reads what the
//! CPU wrote there and the CPU reads what the card wrote, with no copy in between.

mod common;

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::time::Duration;

use larp_vk::{
    Barrier, Buffer, Fence, Heap, HeapKind, Image, ImageDesc, List, QueueKind, State, vk,
};

#[test]
fn the_card_reads_and_writes_the_processs_memory_in_place() {
    let Some(d) = common::device() else { return };
    let Some(align) = d.host_alignment() else {
        eprintln!("skipped: no VK_EXT_external_memory_host");
        // SAFETY: (refused before anything is imported)
        assert!(unsafe { Heap::from_host(&d, std::ptr::null_mut(), 4096) }.is_err());
        return;
    };
    let size = (4 * align).max(65536);
    let layout = Layout::from_size_align(size as usize, align as usize).unwrap();
    // SAFETY: a non-zero size.
    let memory = unsafe { alloc_zeroed(layout) };
    assert!(!memory.is_null());
    // Addresses and lengths off the alignment are refused.
    // SAFETY: (refused before anything is imported)
    assert!(unsafe { Heap::from_host(&d, memory.add(4), size - align) }.is_err());
    assert!(unsafe { Heap::from_host(&d, memory, size - 4) }.is_err());
    {
        // SAFETY: `memory` is the process's, and outlives the heap (freed below, after the
        // queue's work and the heap are gone).
        let heap = unsafe { Heap::from_host(&d, memory, size) }.unwrap();
        assert!(heap.imported);
        assert_eq!(heap.mapped(), Some(memory));
        // Images are not placed in it, as D3D12 places none.
        let image = ImageDesc {
            dim: vk::ImageType::TYPE_2D,
            format: vk::Format::R8G8B8A8_UNORM,
            width: 4,
            height: 4,
            depth_or_layers: 1,
            mips: 1,
            samples: vk::SampleCountFlags::TYPE_1,
            render_target: false,
            depth_stencil: false,
            unordered_access: false,
            shader_resource: true,
        };
        assert!(Image::placed(&heap, 0, image).is_err());
        // The first half the CPU writes and the card copies out; the second the card fills.
        let half = size / 2;
        let source = Buffer::placed(&heap, 0, half).unwrap();
        let target = Buffer::placed(&heap, half, half).unwrap();
        assert_ne!(source.address, 0);
        // SAFETY: no queue's work uses the buffer yet.
        let bytes = unsafe { source.mapped() }.unwrap();
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i * 7 + 3) as u8;
        }
        let readback = Buffer::committed(&d, HeapKind::Readback, half).unwrap();
        let fence = Fence::new(&d, 0).unwrap();
        let mut list = List::new(&d, QueueKind::Graphics).unwrap();
        list.begin().unwrap();
        list.copy_buffer(&readback, 0, &source, 0, half);
        list.fill(&target, 0, half, 0x5EED_F00D);
        list.barrier(&[Barrier::Buffer {
            buffer: &target,
            before: State::CopyDest,
            after: State::Common,
        }]);
        list.end().unwrap();
        d.queue(QueueKind::Graphics)
            .submit(&d, &[list.raw], &[], &[(&fence, 1)])
            .unwrap();
        assert!(fence.wait(1, Some(Duration::from_secs(30))).unwrap());
        // SAFETY: the queue's work is done.
        let read = unsafe { readback.mapped() }.unwrap();
        assert!(
            read.iter()
                .enumerate()
                .all(|(i, &b)| b == (i * 7 + 3) as u8)
        );
        // The card's writes, read where they lie.
        // SAFETY: the queue's work is done, and nothing else views these bytes.
        let filled =
            unsafe { std::slice::from_raw_parts(memory.add(half as usize), half as usize) };
        assert!(
            filled
                .chunks_exact(4)
                .all(|w| u32::from_le_bytes(w.try_into().unwrap()) == 0x5EED_F00D)
        );
        drop((source, target, readback, list));
        common::no_validation_errors(&d);
    }
    // SAFETY: the heap and its buffers are gone, and the queue is idle.
    unsafe { dealloc(memory, layout) };
}
