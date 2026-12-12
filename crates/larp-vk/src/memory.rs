//! D3D12 heaps and the resources placed in them.
//!
//! A [`Heap`] is one `VkDeviceMemory`; buffers and images are placed at offsets in it as
//! `CreatePlacedResource` places them, or get a heap of their own (`CreateCommittedResource`).
//! Like D3D12's resource heap tier 2, a heap holds buffers and images alike: its memory type is
//! one every buffer and the usual images can live in.
//!
//! Buffers are made for every use a D3D12 buffer may be put to (D3D12 buffers carry no usage);
//! images for every use their D3D12 flags allow, with any compatible format for views
//! (`MUTABLE_FORMAT`: D3D12's typeless formats and views of other formats).

use std::sync::Arc;

use ash::vk;

use crate::device::Device;
use crate::error::{Error, Result, vk_err};

/// D3D12's heap types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapKind {
    /// `D3D12_HEAP_TYPE_DEFAULT`: card memory.
    Default,
    /// `D3D12_HEAP_TYPE_UPLOAD`: memory the CPU writes and the card reads.
    Upload,
    /// `D3D12_HEAP_TYPE_READBACK`: memory the card writes and the CPU reads (cached).
    Readback,
    /// Card memory the CPU can write (`D3D12_HEAP_TYPE_GPU_UPLOAD`, resizable BAR; NVAPI's CVV
    /// on D3D12). Falls back to [`HeapKind::Upload`] where there is none.
    CardUpload,
}

impl HeapKind {
    fn flags(self) -> &'static [vk::MemoryPropertyFlags] {
        use vk::MemoryPropertyFlags as F;
        const DEFAULT: [F; 1] = [F::DEVICE_LOCAL];
        const UPLOAD: [F; 1] = [F::from_raw(
            F::HOST_VISIBLE.as_raw() | F::HOST_COHERENT.as_raw(),
        )];
        const READBACK: [F; 2] = [
            F::from_raw(
                F::HOST_VISIBLE.as_raw() | F::HOST_COHERENT.as_raw() | F::HOST_CACHED.as_raw(),
            ),
            F::from_raw(F::HOST_VISIBLE.as_raw() | F::HOST_COHERENT.as_raw()),
        ];
        const CARD_UPLOAD: [F; 2] = [
            F::from_raw(
                F::DEVICE_LOCAL.as_raw() | F::HOST_VISIBLE.as_raw() | F::HOST_COHERENT.as_raw(),
            ),
            F::from_raw(F::HOST_VISIBLE.as_raw() | F::HOST_COHERENT.as_raw()),
        ];
        match self {
            HeapKind::Default => &DEFAULT,
            HeapKind::Upload => &UPLOAD,
            HeapKind::Readback => &READBACK,
            HeapKind::CardUpload => &CARD_UPLOAD,
        }
    }

    fn mapped(self) -> bool {
        self != HeapKind::Default
    }
}

pub struct Heap {
    pub(crate) device: Arc<Device>,
    pub raw: vk::DeviceMemory,
    pub size: u64,
    pub kind: HeapKind,
    pub(crate) memory_type: u32,
    /// The CPU's address of the heap's first byte (heaps the CPU reads or writes).
    pub(crate) mapped: *mut u8,
    /// The process's own memory, imported (`crate::host`): not mapped by Vulkan, and only
    /// buffers made for it are placed in it.
    pub imported: bool,
}

// (the mapping is plain memory; the heap is used by one owner at a time or read-only)
unsafe impl Send for Heap {}
unsafe impl Sync for Heap {}

/// Every use a D3D12 buffer may be put to.
pub(crate) fn buffer_usage(device: &Device) -> vk::BufferUsageFlags {
    use vk::BufferUsageFlags as U;
    let mut u = U::TRANSFER_SRC
        | U::TRANSFER_DST
        | U::UNIFORM_TEXEL_BUFFER
        | U::STORAGE_TEXEL_BUFFER
        | U::UNIFORM_BUFFER
        | U::STORAGE_BUFFER
        | U::INDEX_BUFFER
        | U::VERTEX_BUFFER
        | U::INDIRECT_BUFFER
        | U::SHADER_DEVICE_ADDRESS;
    if device.caps.ray_query {
        u |= U::ACCELERATION_STRUCTURE_STORAGE_KHR
            | U::ACCELERATION_STRUCTURE_BUILD_INPUT_READ_ONLY_KHR;
    }
    u
}

impl Heap {
    /// `CreateHeap`: `size` bytes of `kind`.
    pub fn new(device: &Arc<Device>, kind: HeapKind, size: u64) -> Result<Arc<Self>> {
        // The memory types a buffer and a sampled, stored, rendered 2D image can both use.
        let probe = vk::BufferCreateInfo::default()
            .size(65536)
            .usage(buffer_usage(device));
        let info = vk::DeviceBufferMemoryRequirements::default().create_info(&probe);
        let mut req = vk::MemoryRequirements2::default();
        unsafe {
            device
                .raw
                .get_device_buffer_memory_requirements(&info, &mut req)
        };
        let buffer_bits = req.memory_requirements.memory_type_bits;
        let image = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk::Format::R8G8B8A8_UNORM)
            .extent(vk::Extent3D {
                width: 256,
                height: 256,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(
                vk::ImageUsageFlags::SAMPLED
                    | vk::ImageUsageFlags::STORAGE
                    | vk::ImageUsageFlags::COLOR_ATTACHMENT,
            );
        let info = vk::DeviceImageMemoryRequirements::default().create_info(&image);
        let mut req = vk::MemoryRequirements2::default();
        unsafe {
            device
                .raw
                .get_device_image_memory_requirements(&info, &mut req)
        };
        let both = buffer_bits & req.memory_requirements.memory_type_bits;
        let bits = if both != 0 { both } else { buffer_bits };
        let memory_type = kind
            .flags()
            .iter()
            .find_map(|&f| device.memory_type(bits, f))
            .or_else(|| {
                (kind == HeapKind::CardUpload)
                    .then(|| device.memory_type(bits, HeapKind::Upload.flags()[0]))
                    .flatten()
            })
            .ok_or_else(|| Error::Other(format!("no memory type for a {kind:?} heap")))?;
        let mut flags =
            vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(size)
            .memory_type_index(memory_type)
            .push_next(&mut flags);
        let raw = unsafe { device.raw.allocate_memory(&info, None) }
            .map_err(vk_err("vkAllocateMemory"))?;
        let mapped = if kind.mapped() {
            match unsafe {
                device
                    .raw
                    .map_memory(raw, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
            } {
                Ok(p) => p.cast(),
                Err(e) => {
                    unsafe { device.raw.free_memory(raw, None) };
                    return Err(vk_err("vkMapMemory")(e));
                }
            }
        } else {
            std::ptr::null_mut()
        };
        Ok(Arc::new(Self {
            device: device.clone(),
            raw,
            size,
            kind,
            memory_type,
            mapped,
            imported: false,
        }))
    }

    /// The CPU's view of the heap's bytes (heaps other than [`HeapKind::Default`]).
    pub fn mapped(&self) -> Option<*mut u8> {
        (!self.mapped.is_null()).then_some(self.mapped)
    }

    pub(crate) fn check(
        &self,
        req: &vk::MemoryRequirements,
        offset: u64,
        what: &str,
    ) -> Result<()> {
        if req.memory_type_bits >> self.memory_type & 1 == 0 {
            return Err(Error::Other(format!(
                "{what} cannot live in a {:?} heap's memory type",
                self.kind
            )));
        }
        if !offset.is_multiple_of(req.alignment) || offset + req.size > self.size {
            return Err(Error::Other(format!(
                "{what} of {} bytes (alignment {}) does not fit at {offset} in a heap of {}",
                req.size, req.alignment, self.size
            )));
        }
        Ok(())
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        unsafe {
            if !self.mapped.is_null() && !self.imported {
                self.device.raw.unmap_memory(self.raw);
            }
            self.device.raw.free_memory(self.raw, None);
        }
    }
}

pub struct Buffer {
    pub raw: vk::Buffer,
    pub size: u64,
    /// The buffer's GPU address (`GetGPUVirtualAddress`).
    pub address: u64,
    /// The heap it lies in; none for a reserved buffer, whose memory is mapped tile by tile
    /// (`crate::sparse`).
    pub heap: Option<Arc<Heap>>,
    pub offset: u64,
    pub(crate) device: Arc<Device>,
}

impl Buffer {
    /// `CreatePlacedResource` of a buffer: `size` bytes at `offset` in `heap`.
    pub fn placed(heap: &Arc<Heap>, offset: u64, size: u64) -> Result<Self> {
        let device = &heap.device;
        let mut external = vk::ExternalMemoryBufferCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT);
        let mut info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(buffer_usage(device));
        if heap.imported {
            info = info.push_next(&mut external);
        }
        let raw =
            unsafe { device.raw.create_buffer(&info, None) }.map_err(vk_err("vkCreateBuffer"))?;
        let req = unsafe { device.raw.get_buffer_memory_requirements(raw) };
        let bound = heap.check(&req, offset, "a buffer").and_then(|()| {
            unsafe { device.raw.bind_buffer_memory(raw, heap.raw, offset) }
                .map_err(vk_err("vkBindBufferMemory"))
        });
        if let Err(e) = bound {
            unsafe { device.raw.destroy_buffer(raw, None) };
            return Err(e);
        }
        let address = unsafe {
            device
                .raw
                .get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(raw))
        };
        Ok(Self {
            raw,
            size,
            address,
            heap: Some(heap.clone()),
            offset,
            device: device.clone(),
        })
    }

    /// `CreateCommittedResource` of a buffer: one with a heap of its own.
    pub fn committed(device: &Arc<Device>, kind: HeapKind, size: u64) -> Result<Self> {
        // (the size a buffer of `size` takes, which may be more)
        let probe = vk::BufferCreateInfo::default()
            .size(size)
            .usage(buffer_usage(device));
        let info = vk::DeviceBufferMemoryRequirements::default().create_info(&probe);
        let mut req = vk::MemoryRequirements2::default();
        unsafe {
            device
                .raw
                .get_device_buffer_memory_requirements(&info, &mut req)
        };
        let heap = Heap::new(device, kind, req.memory_requirements.size)?;
        Self::placed(&heap, 0, size)
    }

    /// The CPU's view of the buffer's bytes, in a heap the CPU sees.
    ///
    /// # Safety
    ///
    /// No other view of these bytes may be alive while the slice is, and no queue may write
    /// them (nor read them, while the slice is written) until the slice is gone.
    #[allow(
        clippy::mut_from_ref,
        reason = "mapped memory, which the caller vouches for"
    )]
    pub unsafe fn mapped(&self) -> Option<&mut [u8]> {
        let p = self.heap.as_ref()?.mapped()?;
        Some(unsafe {
            std::slice::from_raw_parts_mut(p.add(self.offset as usize), self.size as usize)
        })
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe { self.device.raw.destroy_buffer(self.raw, None) };
    }
}

/// An image's shape, as a D3D12 resource description gives it.
#[derive(Debug, Clone, Copy)]
pub struct ImageDesc {
    pub dim: vk::ImageType,
    pub format: vk::Format,
    pub width: u32,
    pub height: u32,
    /// Depth of a 3D image, else array layers.
    pub depth_or_layers: u32,
    pub mips: u32,
    pub samples: vk::SampleCountFlags,
    /// `ALLOW_RENDER_TARGET`.
    pub render_target: bool,
    /// `ALLOW_DEPTH_STENCIL`.
    pub depth_stencil: bool,
    /// `ALLOW_UNORDERED_ACCESS`.
    pub unordered_access: bool,
    /// Not `DENY_SHADER_RESOURCE`.
    pub shader_resource: bool,
}

impl ImageDesc {
    /// The image's creation info (its usage and flags are what vendor SDKs ask of a tagged
    /// image: Streamline).
    pub fn info(&self) -> vk::ImageCreateInfo<'static> {
        use vk::ImageUsageFlags as U;
        let mut usage = U::TRANSFER_SRC | U::TRANSFER_DST;
        if self.shader_resource {
            usage |= U::SAMPLED;
        }
        if self.render_target {
            usage |= U::COLOR_ATTACHMENT;
        }
        if self.depth_stencil {
            usage |= U::DEPTH_STENCIL_ATTACHMENT;
        }
        if self.unordered_access {
            usage |= U::STORAGE;
        }
        let three = self.dim == vk::ImageType::TYPE_3D;
        let mut flags = vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE;
        if self.dim == vk::ImageType::TYPE_2D
            && self.depth_or_layers.is_multiple_of(6)
            && self.samples == vk::SampleCountFlags::TYPE_1
        {
            // a D3D12 2D array may be viewed as cubes
            flags |= vk::ImageCreateFlags::CUBE_COMPATIBLE;
        }
        if three && self.render_target {
            flags |= vk::ImageCreateFlags::TYPE_2D_ARRAY_COMPATIBLE;
        }
        vk::ImageCreateInfo::default()
            .flags(flags)
            .image_type(self.dim)
            .format(self.format)
            .extent(vk::Extent3D {
                width: self.width,
                height: self.height.max(1),
                depth: if three { self.depth_or_layers } else { 1 },
            })
            .mip_levels(self.mips.max(1))
            .array_layers(if three {
                1
            } else {
                self.depth_or_layers.max(1)
            })
            .samples(self.samples)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .initial_layout(vk::ImageLayout::UNDEFINED)
    }
}

/// What lists and views need of a texture: one of [`Image`]'s, or a swap chain's back buffer.
pub trait Texture {
    fn image(&self) -> vk::Image;
    fn desc(&self) -> &ImageDesc;
    fn device(&self) -> &Arc<Device>;
    /// The aspects of its format.
    fn aspects(&self) -> vk::ImageAspectFlags {
        crate::list::aspects(self.desc().format)
    }
}

impl Texture for Image {
    fn image(&self) -> vk::Image {
        self.raw
    }
    fn desc(&self) -> &ImageDesc {
        &self.desc
    }
    fn device(&self) -> &Arc<Device> {
        &self.heap.device
    }
}

pub struct Image {
    pub raw: vk::Image,
    pub desc: ImageDesc,
    pub heap: Arc<Heap>,
    pub offset: u64,
}

impl Image {
    /// `CreatePlacedResource` of a texture.
    pub fn placed(heap: &Arc<Heap>, offset: u64, desc: ImageDesc) -> Result<Self> {
        let device = &heap.device;
        if heap.imported {
            // (as D3D12 places only buffers in a heap opened from the process's memory)
            return Err(Error::Other(
                "an image cannot be placed in the process's own memory".into(),
            ));
        }
        let raw = unsafe { device.raw.create_image(&desc.info(), None) }
            .map_err(vk_err("vkCreateImage"))?;
        let req = unsafe { device.raw.get_image_memory_requirements(raw) };
        let bound = heap.check(&req, offset, "an image").and_then(|()| {
            unsafe { device.raw.bind_image_memory(raw, heap.raw, offset) }
                .map_err(vk_err("vkBindImageMemory"))
        });
        if let Err(e) = bound {
            unsafe { device.raw.destroy_image(raw, None) };
            return Err(e);
        }
        Ok(Self {
            raw,
            desc,
            heap: heap.clone(),
            offset,
        })
    }

    /// `GetResourceAllocationInfo`: the bytes and alignment a texture takes in a heap.
    pub fn allocation(device: &Device, desc: &ImageDesc) -> (u64, u64) {
        let info = desc.info();
        let info = vk::DeviceImageMemoryRequirements::default().create_info(&info);
        let mut req = vk::MemoryRequirements2::default();
        unsafe {
            device
                .raw
                .get_device_image_memory_requirements(&info, &mut req)
        };
        (
            req.memory_requirements.size,
            req.memory_requirements.alignment,
        )
    }

    /// `CreateCommittedResource` of a texture.
    pub fn committed(device: &Arc<Device>, desc: ImageDesc) -> Result<Self> {
        let (size, _) = Self::allocation(device, &desc);
        let heap = Heap::new(device, HeapKind::Default, size)?;
        Self::placed(&heap, 0, desc)
    }

    /// The aspects of the image's format.
    pub fn aspects(&self) -> vk::ImageAspectFlags {
        crate::list::aspects(self.desc.format)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        unsafe { self.heap.device.raw.destroy_image(self.raw, None) };
    }
}
