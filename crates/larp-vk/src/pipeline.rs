//! Pipelines from translated programs.

use std::sync::Arc;

use ash::vk;

use crate::device::Device;
use crate::error::{Error, Result, vk_err};
use crate::root::RootLayout;

pub struct Pipeline {
    device: Arc<Device>,
    pub raw: vk::Pipeline,
    pub bind_point: vk::PipelineBindPoint,
    pub root: Arc<RootLayout>,
}

impl Pipeline {
    /// A compute pipeline of `spirv` (entry point `main`) bound as `root` lays out. With
    /// `wave_size`, the program runs in subgroups of exactly that many lanes, every one full
    /// (`HostShader::wave_size`; D3D12's `WaveSize`).
    pub fn compute(
        device: &Arc<Device>,
        root: &Arc<RootLayout>,
        spirv: &[u32],
        wave_size: Option<u32>,
    ) -> Result<Self> {
        let module = unsafe {
            device
                .raw
                .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(spirv), None)
        }
        .map_err(vk_err("vkCreateShaderModule"))?;
        let mut size = vk::PipelineShaderStageRequiredSubgroupSizeCreateInfo::default();
        let mut stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(c"main");
        if let Some(w) = wave_size {
            let (lo, hi) = device.caps.subgroup_sizes;
            if w < lo || w > hi {
                unsafe { device.raw.destroy_shader_module(module, None) };
                return Err(Error::Other(format!(
                    "a program of {w}-lane waves on a device of {lo} to {hi}"
                )));
            }
            size = size.required_subgroup_size(w);
            stage = stage
                .flags(vk::PipelineShaderStageCreateFlags::REQUIRE_FULL_SUBGROUPS)
                .push_next(&mut size);
        }
        let info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(root.layout);
        let made = unsafe {
            device
                .raw
                .create_compute_pipelines(vk::PipelineCache::null(), &[info], None)
        };
        unsafe { device.raw.destroy_shader_module(module, None) };
        let raw = made.map_err(|(_, e)| vk_err("vkCreateComputePipelines")(e))?[0];
        Ok(Self {
            device: device.clone(),
            raw,
            bind_point: vk::PipelineBindPoint::COMPUTE,
            root: root.clone(),
        })
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        unsafe { self.device.raw.destroy_pipeline(self.raw, None) };
    }
}
