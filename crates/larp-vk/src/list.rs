//! Command lists, recorded as D3D12's are: resources move between D3D12 resource states, and the
//! states give the Vulkan stages, accesses and image layouts of each barrier.

use std::sync::Arc;

use ash::vk;

use crate::descriptor::DescriptorHeaps;
use crate::device::{Device, QueueKind};
use crate::error::{Result, vk_err};
use crate::memory::{Buffer, Image};
use crate::pipeline::Pipeline;
use crate::root::{RootLayout, SHIFT_CBV, SHIFT_SRV, SHIFT_UAV};

/// A D3D12 resource state (`D3D12_RESOURCE_STATES`), as far as barriers between them differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// `COMMON` (also `PRESENT` of anything but a swap chain image): any use.
    Common,
    /// The swap chain's `PRESENT`.
    Present,
    RenderTarget,
    UnorderedAccess,
    DepthWrite,
    DepthRead,
    /// `PIXEL_SHADER_RESOURCE | NON_PIXEL_SHADER_RESOURCE` (either).
    ShaderResource,
    CopyDest,
    CopySource,
    ResolveDest,
    ResolveSource,
    IndirectArgument,
    /// `VERTEX_AND_CONSTANT_BUFFER | INDEX_BUFFER`.
    VertexIndexConstant,
    /// `GENERIC_READ` and other combinations of read states.
    GenericRead,
    /// What an image holds is not kept (a resource just made, or aliased in).
    Undefined,
}

impl State {
    /// From `D3D12_RESOURCE_STATES` bits.
    pub fn from_d3d12(bits: u32) -> Self {
        const VERTEX_CONSTANT: u32 = 0x1;
        const INDEX: u32 = 0x2;
        const RENDER_TARGET: u32 = 0x4;
        const UNORDERED: u32 = 0x8;
        const DEPTH_WRITE: u32 = 0x10;
        const DEPTH_READ: u32 = 0x20;
        const NON_PIXEL: u32 = 0x40;
        const PIXEL: u32 = 0x80;
        const INDIRECT: u32 = 0x200;
        const COPY_DEST: u32 = 0x400;
        const COPY_SOURCE: u32 = 0x800;
        const RESOLVE_DEST: u32 = 0x1000;
        const RESOLVE_SOURCE: u32 = 0x2000;
        match bits {
            0 => State::Common,
            RENDER_TARGET => State::RenderTarget,
            UNORDERED => State::UnorderedAccess,
            DEPTH_WRITE => State::DepthWrite,
            COPY_DEST => State::CopyDest,
            COPY_SOURCE => State::CopySource,
            RESOLVE_DEST => State::ResolveDest,
            RESOLVE_SOURCE => State::ResolveSource,
            INDIRECT => State::IndirectArgument,
            b if b & !(NON_PIXEL | PIXEL) == 0 => State::ShaderResource,
            b if b & DEPTH_READ != 0 && b & !(DEPTH_READ | NON_PIXEL | PIXEL) == 0 => {
                State::DepthRead
            }
            b if b & !(VERTEX_CONSTANT | INDEX) == 0 => State::VertexIndexConstant,
            _ => State::GenericRead,
        }
    }

    /// The stages that use a resource in this state, what they do with it, and an image's
    /// layout in it.
    pub fn usage(self) -> (vk::PipelineStageFlags2, vk::AccessFlags2, vk::ImageLayout) {
        use vk::AccessFlags2 as A;
        use vk::ImageLayout as L;
        use vk::PipelineStageFlags2 as S;
        let shaders =
            S::VERTEX_SHADER | S::FRAGMENT_SHADER | S::COMPUTE_SHADER | S::GEOMETRY_SHADER;
        let shaders = shaders | S::MESH_SHADER_EXT;
        match self {
            State::Common => (
                S::ALL_COMMANDS,
                A::MEMORY_READ | A::MEMORY_WRITE,
                L::GENERAL,
            ),
            State::Present => (S::NONE, A::NONE, L::PRESENT_SRC_KHR),
            State::RenderTarget => (
                S::COLOR_ATTACHMENT_OUTPUT,
                A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE,
                L::ATTACHMENT_OPTIMAL,
            ),
            State::UnorderedAccess => (
                shaders,
                A::SHADER_STORAGE_READ | A::SHADER_STORAGE_WRITE,
                L::GENERAL,
            ),
            State::DepthWrite => (
                S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS,
                A::DEPTH_STENCIL_ATTACHMENT_READ | A::DEPTH_STENCIL_ATTACHMENT_WRITE,
                L::ATTACHMENT_OPTIMAL,
            ),
            State::DepthRead => (
                S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS | shaders,
                A::DEPTH_STENCIL_ATTACHMENT_READ | A::SHADER_SAMPLED_READ,
                L::READ_ONLY_OPTIMAL,
            ),
            State::ShaderResource => (
                shaders,
                A::SHADER_SAMPLED_READ | A::SHADER_STORAGE_READ,
                L::READ_ONLY_OPTIMAL,
            ),
            State::CopyDest => (S::ALL_TRANSFER, A::TRANSFER_WRITE, L::TRANSFER_DST_OPTIMAL),
            State::CopySource => (S::ALL_TRANSFER, A::TRANSFER_READ, L::TRANSFER_SRC_OPTIMAL),
            State::ResolveDest => (S::RESOLVE, A::TRANSFER_WRITE, L::TRANSFER_DST_OPTIMAL),
            State::ResolveSource => (S::RESOLVE, A::TRANSFER_READ, L::TRANSFER_SRC_OPTIMAL),
            State::IndirectArgument => (S::DRAW_INDIRECT, A::INDIRECT_COMMAND_READ, L::GENERAL),
            State::VertexIndexConstant => (
                S::VERTEX_INPUT | shaders,
                A::VERTEX_ATTRIBUTE_READ | A::INDEX_READ | A::UNIFORM_READ,
                L::GENERAL,
            ),
            State::GenericRead => (S::ALL_COMMANDS, A::MEMORY_READ, L::GENERAL),
            State::Undefined => (S::NONE, A::NONE, L::UNDEFINED),
        }
    }
}

/// The aspects of a format's texels.
pub fn aspects(format: vk::Format) -> vk::ImageAspectFlags {
    use vk::Format as F;
    use vk::ImageAspectFlags as A;
    match format {
        F::D16_UNORM | F::D32_SFLOAT | F::X8_D24_UNORM_PACK32 => A::DEPTH,
        F::S8_UINT => A::STENCIL,
        F::D16_UNORM_S8_UINT | F::D24_UNORM_S8_UINT | F::D32_SFLOAT_S8_UINT => {
            A::DEPTH | A::STENCIL
        }
        _ => A::COLOR,
    }
}

/// A D3D12 resource barrier.
#[derive(Clone, Copy)]
pub enum Barrier<'a> {
    /// A buffer from one state to another.
    Buffer {
        buffer: &'a Buffer,
        before: State,
        after: State,
    },
    /// Subresources of an image (mip levels and array layers) from one state to another; all
    /// of them with `None`.
    Image {
        image: &'a Image,
        before: State,
        after: State,
        mips: Option<(u32, u32)>,
        layers: Option<(u32, u32)>,
    },
    /// `D3D12_RESOURCE_BARRIER_TYPE_UAV`: unordered accesses before against those after.
    Uav,
    /// `D3D12_RESOURCE_BARRIER_TYPE_ALIASING`: all work before against all after.
    Aliasing,
}

/// A command list and its allocator: one primary command buffer from a pool of its own.
pub struct List {
    device: Arc<Device>,
    pool: vk::CommandPool,
    pub raw: vk::CommandBuffer,
    /// The layout of the last pipeline bound, for root arguments.
    bound: Option<(vk::PipelineBindPoint, Arc<RootLayout>)>,
}

impl List {
    pub fn new(device: &Arc<Device>, queue: QueueKind) -> Result<Self> {
        let info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(device.queue(queue).family)
            .flags(vk::CommandPoolCreateFlags::TRANSIENT);
        let pool = unsafe { device.raw.create_command_pool(&info, None) }
            .map_err(vk_err("vkCreateCommandPool"))?;
        let info = vk::CommandBufferAllocateInfo::default()
            .command_pool(pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let raw = match unsafe { device.raw.allocate_command_buffers(&info) } {
            Ok(b) => b[0],
            Err(e) => {
                unsafe { device.raw.destroy_command_pool(pool, None) };
                return Err(vk_err("vkAllocateCommandBuffers")(e));
            }
        };
        Ok(Self {
            device: device.clone(),
            pool,
            raw,
            bound: None,
        })
    }

    /// `ID3D12CommandAllocator::Reset` and `ID3D12GraphicsCommandList::Reset`: recording
    /// starts again (the list's last submission must have finished).
    pub fn begin(&mut self) -> Result<()> {
        unsafe {
            self.device
                .raw
                .reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())
        }
        .map_err(vk_err("vkResetCommandPool"))?;
        let info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe { self.device.raw.begin_command_buffer(self.raw, &info) }
            .map_err(vk_err("vkBeginCommandBuffer"))?;
        self.bound = None;
        Ok(())
    }

    /// `Close`.
    pub fn end(&mut self) -> Result<()> {
        unsafe { self.device.raw.end_command_buffer(self.raw) }
            .map_err(vk_err("vkEndCommandBuffer"))
    }

    /// `ResourceBarrier`.
    pub fn barrier(&mut self, barriers: &[Barrier<'_>]) {
        let mut memory = Vec::new();
        let mut buffers = Vec::new();
        let mut images = Vec::new();
        for b in barriers {
            match *b {
                Barrier::Buffer {
                    buffer,
                    before,
                    after,
                } => {
                    let (ss, sa, _) = before.usage();
                    let (ds, da, _) = after.usage();
                    buffers.push(
                        vk::BufferMemoryBarrier2::default()
                            .src_stage_mask(ss)
                            .src_access_mask(sa)
                            .dst_stage_mask(ds)
                            .dst_access_mask(da)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .buffer(buffer.raw)
                            .offset(0)
                            .size(vk::WHOLE_SIZE),
                    );
                }
                Barrier::Image {
                    image,
                    before,
                    after,
                    mips,
                    layers,
                } => {
                    let (ss, sa, old) = before.usage();
                    let (ds, da, new) = after.usage();
                    let all_layers = if image.desc.dim == vk::ImageType::TYPE_3D {
                        1
                    } else {
                        image.desc.depth_or_layers.max(1)
                    };
                    let (base_mip, mip_count) = mips.unwrap_or((0, image.desc.mips.max(1)));
                    let (base_layer, layer_count) = layers.unwrap_or((0, all_layers));
                    images.push(
                        vk::ImageMemoryBarrier2::default()
                            .src_stage_mask(ss)
                            .src_access_mask(sa)
                            .dst_stage_mask(ds)
                            .dst_access_mask(da)
                            .old_layout(old)
                            .new_layout(new)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .image(image.raw)
                            .subresource_range(vk::ImageSubresourceRange {
                                aspect_mask: image.aspects(),
                                base_mip_level: base_mip,
                                level_count: mip_count,
                                base_array_layer: base_layer,
                                layer_count,
                            }),
                    );
                }
                Barrier::Uav => {
                    let (s, a, _) = State::UnorderedAccess.usage();
                    memory.push(
                        vk::MemoryBarrier2::default()
                            .src_stage_mask(s)
                            .src_access_mask(a)
                            .dst_stage_mask(s)
                            .dst_access_mask(a),
                    );
                }
                Barrier::Aliasing => memory.push(
                    vk::MemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
                        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .dst_access_mask(
                            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                        ),
                ),
            }
        }
        if !self.device.caps.mesh_shader {
            // (mesh stages are named only where the device has them)
            let strip = |s: vk::PipelineStageFlags2| s & !vk::PipelineStageFlags2::MESH_SHADER_EXT;
            for b in &mut buffers {
                b.src_stage_mask = strip(b.src_stage_mask);
                b.dst_stage_mask = strip(b.dst_stage_mask);
            }
            for b in &mut images {
                b.src_stage_mask = strip(b.src_stage_mask);
                b.dst_stage_mask = strip(b.dst_stage_mask);
            }
            for b in &mut memory {
                b.src_stage_mask = strip(b.src_stage_mask);
                b.dst_stage_mask = strip(b.dst_stage_mask);
            }
        }
        let info = vk::DependencyInfo::default()
            .memory_barriers(&memory)
            .buffer_memory_barriers(&buffers)
            .image_memory_barriers(&images);
        unsafe { self.device.raw.cmd_pipeline_barrier2(self.raw, &info) };
    }

    /// `SetPipelineState` with `SetDescriptorHeaps`: binds the pipeline and the heaps it reads.
    pub fn bind(&mut self, pipeline: &Pipeline, heaps: &DescriptorHeaps) {
        let d = &self.device.raw;
        unsafe {
            d.cmd_bind_pipeline(self.raw, pipeline.bind_point, pipeline.raw);
            d.cmd_bind_descriptor_sets(
                self.raw,
                pipeline.bind_point,
                pipeline.root.layout,
                2,
                &[heaps.view_set, heaps.sampler_set],
                &[],
            );
        }
        self.bound = Some((pipeline.bind_point, pipeline.root.clone()));
    }

    /// The root arguments of the next draw or dispatch: the user data at `user_offset` in
    /// `ring` (a multiple of the device's `minUniformBufferOffsetAlignment`), and the root views,
    /// each `(root parameter, buffer, offset, bytes)`.
    pub fn set_root(
        &mut self,
        ring: &Buffer,
        user_offset: u32,
        cbvs: &[(u8, &Buffer, u64, u64)],
        srvs: &[(u8, &Buffer, u64, u64)],
        uavs: &[(u8, &Buffer, u64, u64)],
    ) -> Result<()> {
        let Some((point, root)) = self.bound.clone() else {
            return Err(crate::Error::Other(
                "root arguments before a pipeline".into(),
            ));
        };
        let set0 = root.user_set(ring.raw)?;
        unsafe {
            self.device.raw.cmd_bind_descriptor_sets(
                self.raw,
                point,
                root.layout,
                0,
                &[set0],
                &[user_offset],
            );
        }
        let mut infos = Vec::new();
        let mut kinds = Vec::new();
        for (shift, ty, views) in [
            (SHIFT_CBV, vk::DescriptorType::UNIFORM_BUFFER, cbvs),
            (SHIFT_SRV, vk::DescriptorType::STORAGE_BUFFER, srvs),
            (SHIFT_UAV, vk::DescriptorType::STORAGE_BUFFER, uavs),
        ] {
            for &(slot, buffer, offset, range) in views {
                infos.push([vk::DescriptorBufferInfo::default()
                    .buffer(buffer.raw)
                    .offset(offset)
                    .range(range)]);
                kinds.push((shift + u32::from(slot), ty));
            }
        }
        let writes: Vec<_> = infos
            .iter()
            .zip(&kinds)
            .map(|(info, &(binding, ty))| {
                vk::WriteDescriptorSet::default()
                    .dst_binding(binding)
                    .descriptor_type(ty)
                    .buffer_info(info)
            })
            .collect();
        if !writes.is_empty() {
            unsafe {
                self.device
                    .push
                    .cmd_push_descriptor_set(self.raw, point, root.layout, 1, &writes)
            };
        }
        Ok(())
    }

    /// `Dispatch`.
    pub fn dispatch(&mut self, x: u32, y: u32, z: u32) {
        unsafe { self.device.raw.cmd_dispatch(self.raw, x, y, z) };
    }

    /// `CopyBufferRegion`.
    pub fn copy_buffer(
        &mut self,
        to: &Buffer,
        to_offset: u64,
        from: &Buffer,
        from_offset: u64,
        bytes: u64,
    ) {
        let region = vk::BufferCopy {
            src_offset: from_offset,
            dst_offset: to_offset,
            size: bytes,
        };
        unsafe {
            self.device
                .raw
                .cmd_copy_buffer(self.raw, from.raw, to.raw, &[region])
        };
    }

    /// Fills `bytes` bytes at `offset` of `buffer` with `word` (`ClearUnorderedAccessViewUint`
    /// of a raw buffer).
    pub fn fill(&mut self, buffer: &Buffer, offset: u64, bytes: u64, word: u32) {
        unsafe {
            self.device
                .raw
                .cmd_fill_buffer(self.raw, buffer.raw, offset, bytes, word)
        };
    }
}

impl Drop for List {
    fn drop(&mut self) {
        unsafe { self.device.raw.destroy_command_pool(self.pool, None) };
    }
}
