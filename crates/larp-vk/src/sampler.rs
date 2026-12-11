//! Samplers from D3D12 sampler descriptions. A Vulkan device makes a limited number of sampler
//! objects (`maxSamplerAllocationCount`, 4000 on some), where D3D12 writes descriptions into a
//! heap as often as it likes: each description is made into a sampler once, kept by the device,
//! and the heap's slots name the same one ([`Device::sampler`]).

use ash::vk;

use crate::d3d12;
use crate::device::Device;
use crate::error::{Error, Result, vk_err};

/// `D3D12_SAMPLER_DESC`, by D3D12's values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SamplerDesc {
    /// `D3D12_FILTER`.
    pub filter: u32,
    /// `D3D12_TEXTURE_ADDRESS_MODE` of U, V and W.
    pub address: [u32; 3],
    pub mip_lod_bias: f32,
    pub max_anisotropy: u32,
    /// `D3D12_COMPARISON_FUNC` (comparison filters).
    pub comparison: u32,
    pub border: [f32; 4],
    pub min_lod: f32,
    pub max_lod: f32,
}

impl Default for SamplerDesc {
    fn default() -> Self {
        Self {
            filter: 0x15, // MIN_MAG_MIP_LINEAR
            address: [3; 3],
            mip_lod_bias: 0.0,
            max_anisotropy: 1,
            comparison: 1,
            border: [0.0; 4],
            min_lod: 0.0,
            max_lod: f32::MAX,
        }
    }
}

impl SamplerDesc {
    /// The bits that tell descriptions apart.
    pub(crate) fn key(&self) -> [u32; 14] {
        let f = |v: f32| v.to_bits();
        [
            self.filter,
            self.address[0],
            self.address[1],
            self.address[2],
            f(self.mip_lod_bias),
            self.max_anisotropy,
            self.comparison,
            f(self.border[0]),
            f(self.border[1]),
            f(self.border[2]),
            f(self.border[3]),
            f(self.min_lod),
            f(self.max_lod),
            0,
        ]
    }
}

fn address(v: u32) -> Result<vk::SamplerAddressMode> {
    use vk::SamplerAddressMode as A;
    Ok(match v {
        1 => A::REPEAT,
        2 => A::MIRRORED_REPEAT,
        3 => A::CLAMP_TO_EDGE,
        4 => A::CLAMP_TO_BORDER,
        5 => A::MIRROR_CLAMP_TO_EDGE,
        _ => return Err(Error::Other(format!("texture address mode {v}"))),
    })
}

impl Device {
    /// The sampler of `desc`, made at its first ask and kept with the device.
    pub fn sampler(&self, desc: &SamplerDesc) -> Result<vk::Sampler> {
        let key = desc.key();
        let mut made = self.samplers.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&s) = made.get(&key) {
            return Ok(s);
        }
        let f = desc.filter;
        let linear = |bit: u32| {
            if f >> bit & 1 != 0 {
                vk::Filter::LINEAR
            } else {
                vk::Filter::NEAREST
            }
        };
        let anisotropic = f & 0x40 != 0;
        // D3D12's reduction: standard, comparison, minimum, maximum.
        let reduction = f >> 7 & 3;
        let limits = &self.props.limits;
        let (border, custom) = match desc.border {
            [0.0, 0.0, 0.0, 0.0] => (vk::BorderColor::FLOAT_TRANSPARENT_BLACK, None),
            [0.0, 0.0, 0.0, 1.0] => (vk::BorderColor::FLOAT_OPAQUE_BLACK, None),
            [1.0, 1.0, 1.0, 1.0] => (vk::BorderColor::FLOAT_OPAQUE_WHITE, None),
            c if self.caps.border_colors => (vk::BorderColor::FLOAT_CUSTOM_EXT, Some(c)),
            c => {
                // (the nearest of the three)
                let white = c[0] + c[1] + c[2] > 1.5;
                let color = match (white, c[3] > 0.5) {
                    (true, _) => vk::BorderColor::FLOAT_OPAQUE_WHITE,
                    (false, true) => vk::BorderColor::FLOAT_OPAQUE_BLACK,
                    (false, false) => vk::BorderColor::FLOAT_TRANSPARENT_BLACK,
                };
                (color, None)
            }
        };
        let mut custom_info = vk::SamplerCustomBorderColorCreateInfoEXT::default()
            .custom_border_color(vk::ClearColorValue {
                float32: custom.unwrap_or_default(),
            })
            .format(vk::Format::UNDEFINED);
        let mut reduction_info =
            vk::SamplerReductionModeCreateInfo::default().reduction_mode(match reduction {
                2 => vk::SamplerReductionMode::MIN,
                3 => vk::SamplerReductionMode::MAX,
                _ => vk::SamplerReductionMode::WEIGHTED_AVERAGE,
            });
        let mut info = vk::SamplerCreateInfo::default()
            .mag_filter(linear(2))
            .min_filter(linear(4))
            .mipmap_mode(if f & 1 != 0 {
                vk::SamplerMipmapMode::LINEAR
            } else {
                vk::SamplerMipmapMode::NEAREST
            })
            .address_mode_u(address(desc.address[0])?)
            .address_mode_v(address(desc.address[1])?)
            .address_mode_w(address(desc.address[2])?)
            .mip_lod_bias(
                desc.mip_lod_bias
                    .clamp(-limits.max_sampler_lod_bias, limits.max_sampler_lod_bias),
            )
            .anisotropy_enable(anisotropic)
            .max_anisotropy((desc.max_anisotropy.max(1) as f32).min(limits.max_sampler_anisotropy))
            .compare_enable(reduction == 1)
            .compare_op(d3d12::compare(desc.comparison).unwrap_or(vk::CompareOp::NEVER))
            .min_lod(desc.min_lod)
            .max_lod(desc.max_lod.max(desc.min_lod))
            .border_color(border);
        if anisotropic {
            // (anisotropic filtering is linear between texels, as D3D12's is; the mip levels
            // follow the filter's own bit: `MIN_MAG_ANISOTROPIC_MIP_POINT`)
            info = info
                .mag_filter(vk::Filter::LINEAR)
                .min_filter(vk::Filter::LINEAR);
        }
        if reduction >= 2 {
            info = info.push_next(&mut reduction_info);
        }
        if custom.is_some() {
            info = info.push_next(&mut custom_info);
        }
        let sampler =
            unsafe { self.raw.create_sampler(&info, None) }.map_err(vk_err("vkCreateSampler"))?;
        made.insert(key, sampler);
        Ok(sampler)
    }
}
