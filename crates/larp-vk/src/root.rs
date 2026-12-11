//! Root signatures as pipeline layouts, in the shape the translated programs bind
//! (`larp_shader::emit::translate_spirv`):
//!
//! - set 0: binding 0, the user data (`b0, space0`) of every stage but the pixel stage, and
//!   binding 1, the pixel stage's (D3D12 gives each stage a root parameter of its own), dynamic
//!   uniform buffers: one set per ring buffer, bound per draw at the draw's offsets; binding
//!   768 + n, static sampler n;
//! - set 1, push descriptors: root CBV n at binding n, root SRV (or ray-tracing structure) n at
//!   256 + n, root UAV n at 512 + n, as D3D12's root views are set per draw;
//! - set 2, the view heap; set 3, the sampler heap ([`crate::DescriptorHeaps`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use ash::vk;

use crate::descriptor::DescriptorHeaps;
use crate::device::Device;
use crate::error::{Result, vk_err};

/// Binding of register 0 of each class in sets 0 and 1.
pub const SHIFT_CBV: u32 = 0;
pub const SHIFT_SRV: u32 = 256;
pub const SHIFT_UAV: u32 = 512;
pub const SHIFT_SAMPLER: u32 = 768;

/// What a root signature holds, as the translation of a program reports it
/// (`larp_shader::emit::HostShader`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct RootShape {
    /// The user data's bytes (a multiple of 16; 0 for none).
    pub user_data_bytes: u32,
    /// Static samplers, `s<n>` at position n.
    pub static_samplers: Vec<vk::Sampler>,
    /// Root parameters read as CBVs, SRVs (raw buffers), UAVs (raw buffers) and ray-tracing
    /// structures.
    pub cbvs: Vec<u8>,
    pub srvs: Vec<u8>,
    pub uavs: Vec<u8>,
    pub structures: Vec<u8>,
    /// The pixel stage's user data's bytes (set 0, binding 1; 0 for the size of the others').
    pub pixel_user_data_bytes: u32,
    /// Further bindings of set 1, pushed per draw ([`crate::List::set_root_pushed`]): the
    /// layer's own programs' tables and root views by register, of any descriptor type.
    pub pushed: Vec<(u32, vk::DescriptorType)>,
}

/// A descriptor pushed to set 1 ([`crate::List::set_root_pushed`]).
#[derive(Debug, Clone, Copy)]
pub enum Pushed {
    /// Bytes `offset..offset + range` of a buffer (uniform or storage).
    Buffer(vk::Buffer, u64, u64),
    /// An image view in a layout (sampled or storage).
    Image(vk::ImageView, vk::ImageLayout),
    Sampler(vk::Sampler),
    /// A texel buffer view (uniform or storage).
    Texel(vk::BufferView),
    Structure(vk::AccelerationStructureKHR),
}

pub struct RootLayout {
    device: Arc<Device>,
    pub shape: RootShape,
    pub set0_layout: vk::DescriptorSetLayout,
    pub set1_layout: vk::DescriptorSetLayout,
    pub layout: vk::PipelineLayout,
    pool: vk::DescriptorPool,
    /// Set 0 for each ring buffer the user data is read from.
    user_sets: Mutex<HashMap<vk::Buffer, vk::DescriptorSet>>,
}

/// The most ring buffers one root layout binds its user data from.
const MOST_RINGS: u32 = 64;

impl RootLayout {
    pub fn new(device: &Arc<Device>, heaps: &DescriptorHeaps, shape: RootShape) -> Result<Self> {
        let all = vk::ShaderStageFlags::ALL;
        let mut set0: Vec<_> = (0..2)
            .map(|binding| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(binding)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                    .descriptor_count(1)
                    .stage_flags(all)
            })
            .collect();
        for (n, s) in shape.static_samplers.iter().enumerate() {
            set0.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(SHIFT_SAMPLER + n as u32)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .descriptor_count(1)
                    .stage_flags(all)
                    .immutable_samplers(std::slice::from_ref(s)),
            );
        }
        let one = |binding: u32, ty| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(binding)
                .descriptor_type(ty)
                .descriptor_count(1)
                .stage_flags(all)
        };
        let mut set1: Vec<_> = shape
            .cbvs
            .iter()
            .map(|&r| one(SHIFT_CBV + u32::from(r), vk::DescriptorType::UNIFORM_BUFFER))
            .collect();
        set1.extend(
            shape
                .srvs
                .iter()
                .map(|&r| one(SHIFT_SRV + u32::from(r), vk::DescriptorType::STORAGE_BUFFER)),
        );
        set1.extend(shape.structures.iter().map(|&r| {
            one(
                SHIFT_SRV + u32::from(r),
                vk::DescriptorType::ACCELERATION_STRUCTURE_KHR,
            )
        }));
        set1.extend(
            shape
                .uavs
                .iter()
                .map(|&r| one(SHIFT_UAV + u32::from(r), vk::DescriptorType::STORAGE_BUFFER)),
        );
        for &(binding, ty) in &shape.pushed {
            if !set1.iter().any(|b| b.binding == binding) {
                set1.push(one(binding, ty));
            }
        }
        let make = |bindings: &[vk::DescriptorSetLayoutBinding], flags| {
            let info = vk::DescriptorSetLayoutCreateInfo::default()
                .flags(flags)
                .bindings(bindings);
            unsafe { device.raw.create_descriptor_set_layout(&info, None) }
                .map_err(vk_err("vkCreateDescriptorSetLayout"))
        };
        let set0_layout = make(&set0, vk::DescriptorSetLayoutCreateFlags::empty())?;
        let set1_layout = match make(
            &set1,
            vk::DescriptorSetLayoutCreateFlags::PUSH_DESCRIPTOR_KHR,
        ) {
            Ok(l) => l,
            Err(e) => {
                unsafe { device.raw.destroy_descriptor_set_layout(set0_layout, None) };
                return Err(e);
            }
        };
        let sets = [
            set0_layout,
            set1_layout,
            heaps.view_layout,
            heaps.sampler_layout,
        ];
        let info = vk::PipelineLayoutCreateInfo::default().set_layouts(&sets);
        let layout = unsafe { device.raw.create_pipeline_layout(&info, None) }
            .map_err(vk_err("vkCreatePipelineLayout"));
        let sizes = [vk::DescriptorPoolSize {
            ty: vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
            descriptor_count: 2 * MOST_RINGS,
        }];
        let pool = layout.and_then(|layout| {
            let info = vk::DescriptorPoolCreateInfo::default()
                .max_sets(MOST_RINGS)
                .pool_sizes(&sizes);
            match unsafe { device.raw.create_descriptor_pool(&info, None) } {
                Ok(pool) => Ok((layout, pool)),
                Err(e) => {
                    unsafe { device.raw.destroy_pipeline_layout(layout, None) };
                    Err(vk_err("vkCreateDescriptorPool")(e))
                }
            }
        });
        let (layout, pool) = match pool {
            Ok(x) => x,
            Err(e) => {
                unsafe {
                    device.raw.destroy_descriptor_set_layout(set0_layout, None);
                    device.raw.destroy_descriptor_set_layout(set1_layout, None);
                }
                return Err(e);
            }
        };
        Ok(Self {
            device: device.clone(),
            shape,
            set0_layout,
            set1_layout,
            layout,
            pool,
            user_sets: Mutex::new(HashMap::new()),
        })
    }

    /// Set 0 with the user data read from `ring` (made once per ring buffer); each draw binds
    /// it at the offset of its user data.
    pub fn user_set(&self, ring: vk::Buffer) -> Result<vk::DescriptorSet> {
        let mut sets = self.user_sets.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&s) = sets.get(&ring) {
            return Ok(s);
        }
        let layouts = [self.set0_layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.pool)
            .set_layouts(&layouts);
        let set = unsafe { self.device.raw.allocate_descriptor_sets(&info) }
            .map_err(vk_err("vkAllocateDescriptorSets"))?[0];
        let range = |bytes: u32| u64::from(bytes.max(16));
        let others = range(self.shape.user_data_bytes);
        let pixel = if self.shape.pixel_user_data_bytes == 0 {
            others
        } else {
            range(self.shape.pixel_user_data_bytes)
        };
        let buffers = [others, pixel].map(|range| {
            [vk::DescriptorBufferInfo::default()
                .buffer(ring)
                .offset(0)
                .range(range)]
        });
        let writes: Vec<_> = buffers
            .iter()
            .enumerate()
            .map(|(binding, buffer)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(binding as u32)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                    .buffer_info(buffer)
            })
            .collect();
        unsafe { self.device.raw.update_descriptor_sets(&writes, &[]) };
        sets.insert(ring, set);
        Ok(set)
    }
}

impl Drop for RootLayout {
    fn drop(&mut self) {
        unsafe {
            self.device.raw.destroy_descriptor_pool(self.pool, None);
            self.device.raw.destroy_pipeline_layout(self.layout, None);
            self.device
                .raw
                .destroy_descriptor_set_layout(self.set0_layout, None);
            self.device
                .raw
                .destroy_descriptor_set_layout(self.set1_layout, None);
        }
    }
}
