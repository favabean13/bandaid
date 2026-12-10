//! Console programs translated by `larp-shader` for Vulkan, run on the device and checked by
//! what they write: the whole chain from GFX10 code to results.

mod common;

use std::sync::Arc;
use std::time::Duration;

use larp_shader::native::{ComputeIo, StageIo};
use larp_shader::{HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource};
use larp_vk::{
    Barrier, Buffer, DescriptorHeaps, Fence, HeapKind, List, Pipeline, QueueKind, RootLayout,
    RootShape, State, View,
};

// GFX10 encodings, as `larp-shader`'s own tests write them.
const S_ENDPGM: u32 = 0xBF81_0000;

const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
    0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
}

const fn s_load_dwordx4(dst: u8, base: u8) -> [u32; 2] {
    [
        0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1),
        125 << 25,
    ]
}

const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
    0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
}

const fn vop2(op: u8, vdst: u8, vsrc1: u8, src0: u16) -> u32 {
    (op as u32) << 25 | (vdst as u32) << 17 | (vsrc1 as u32) << 9 | (src0 as u32 & 0x1FF)
}

const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
    [
        0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
        0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
    ]
}

const V_MOV_B32: u16 = 0x001;
const V_ADD_NC_U32: u8 = 0x25;
const V_SUB_NC_U32: u8 = 0x26;

/// A one-thread compute program: root constants in s0..s3, a UAV table in s4.
fn program(body: &[u32]) -> NativeProgram {
    // s[8:11]: the UAV's descriptor, from the table s[4:5] points at
    let mut words = vec![s_mov_b32(5, 0x80)];
    words.extend_from_slice(&s_load_dwordx4(8, 4));
    words.extend_from_slice(body);
    words.push(S_ENDPGM);
    NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 8,
        layout: vec![
            RootParam {
                root: RootType::Constants,
                table_offset_dwords: 0,
                sgprs: 4,
                base_register: 0,
                user_data: 0,
                slot: 0,
            },
            RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 4,
                slot: 1,
            },
        ],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        }],
        io: StageIo::Cs(ComputeIo {
            rsrc2: 5 << 1,
            threads: [1, 1, 1],
        }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        postfx: Vec::new(),
    }
}

fn words(buffer: &Buffer) -> Vec<u32> {
    // SAFETY: the queue that wrote it is done, and nothing else maps it.
    unsafe { buffer.mapped() }
        .unwrap()
        .chunks_exact(4)
        .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
        .collect()
}

fn upload(device: &Arc<larp_vk::Device>, values: &[u32], bytes: u64) -> Buffer {
    let b = Buffer::committed(device, HeapKind::Upload, bytes).unwrap();
    // SAFETY: the buffer is new; no queue has it yet.
    let m = unsafe { b.mapped() }.unwrap();
    m.fill(0);
    for (i, v) in values.iter().enumerate() {
        m[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    b
}

#[test]
fn a_translated_compute_program_adds_and_stores() {
    // v1 = s0, v2 = s1; v0 = v1 + v2, stored at 0; v3 = v1 - v2, stored at 4
    let mut body = vec![
        vop1(V_MOV_B32, 1, 0),
        vop1(V_MOV_B32, 2, 1),
        vop2(V_ADD_NC_U32, 0, 2, 256 + 1),
    ];
    body.extend_from_slice(&buffer_store_dword(0, 8, 0));
    body.push(vop2(V_SUB_NC_U32, 3, 2, 256 + 1));
    body.extend_from_slice(&buffer_store_dword(3, 8, 4));
    let shader = larp_shader::emit::translate_native_spirv(&program(&body)).expect("translates");
    eprintln!(
        "user data {:?}, root srvs {:?}, root uavs {:?}, {} SPIR-V words",
        shader.user_data,
        shader.root_srvs,
        shader.root_uavs,
        shader.spirv.len()
    );
    let Some(d) = common::device() else { return };

    // The host's side of the binding contract (`larp_shader::emit`'s module notes).
    let heaps = DescriptorHeaps::new(&d, 4096, 16).unwrap();
    let out = Buffer::committed(&d, HeapKind::Readback, 256).unwrap();
    // SAFETY: the buffer is new; no queue has it yet.
    unsafe { out.mapped() }.unwrap().fill(0xEE);
    const OUT_SLOT: u32 = 7;
    heaps.write_view(
        OUT_SLOT,
        View::Bytes {
            buffer: out.raw,
            offset: 0,
            range: 256,
        },
    );
    // the table's list at byte 0 of t<SLOT_TABLES>: its one entry is the UAV's heap slot
    let tables = upload(&d, &[OUT_SLOT], 256);
    // no byte bias for any slot (t<SLOT_SHIFTS>)
    let shifts = upload(&d, &[], 4096 * 4);
    // the user data: two constants, then the table (its list at byte 0, times 8)
    let user_dwords = shader.user_data_dwords();
    let mut user = vec![0u32; user_dwords as usize];
    for u in &shader.user_data {
        user[u.index as usize] = match (u.slot, u.dword) {
            (0, 0) => 40,
            (0, 1) => 2,
            (0, _) => 0,
            (1, _) => 0,
            other => panic!("user data of an unknown parameter {other:?}"),
        };
    }
    let ring = upload(&d, &user, 4096);

    let views: Vec<(u8, &Buffer)> = shader
        .root_srvs
        .iter()
        .map(|&s| match s {
            larp_shader::emit::SLOT_TABLES => (s, &tables),
            larp_shader::emit::SLOT_SHIFTS => (s, &shifts),
            other => panic!("a root SRV {other} the test does not bind"),
        })
        .collect();
    let shape = RootShape {
        user_data_bytes: (user_dwords * 4).max(16),
        srvs: shader.root_srvs.clone(),
        uavs: shader.root_uavs.clone(),
        cbvs: shader.root_cbvs.clone(),
        ..Default::default()
    };
    assert!(shader.root_uavs.is_empty() && shader.root_cbvs.is_empty());
    let root = Arc::new(RootLayout::new(&d, &heaps, shape).unwrap());
    let pipeline = Pipeline::compute(&d, &root, &shader.spirv, None).unwrap();

    let mut list = List::new(&d, QueueKind::Compute).unwrap();
    list.begin().unwrap();
    list.bind(&pipeline, &heaps);
    let srvs: Vec<_> = views.iter().map(|&(s, b)| (s, b, 0, b.size)).collect();
    list.set_root(&ring, 0, &[], &srvs, &[]).unwrap();
    list.dispatch(1, 1, 1);
    list.barrier(&[Barrier::Buffer {
        buffer: &out,
        before: State::UnorderedAccess,
        after: State::Common,
    }]);
    list.end().unwrap();
    let done = Fence::new(&d, 0).unwrap();
    d.queue(QueueKind::Compute)
        .submit(&d, &[list.raw], &[], &[(&done, 1)])
        .unwrap();
    assert!(done.wait(1, Some(Duration::from_secs(30))).unwrap());
    let got = words(&out);
    assert_eq!(got[0], 42, "s0 + s1");
    assert_eq!(got[1], 38, "s0 - s1");
    assert_eq!(got[2], 0xEEEE_EEEE, "nothing else written");
    common::no_validation_errors(&d);
}
