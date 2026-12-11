//! The cards a device may be made on, as DXGI lists adapters: each card's name, ids, LUID and
//! memory, in the order [`crate::Device::new`] prefers them (discrete cards first).

use ash::vk;

use crate::device::DeviceOptions;
use crate::error::{Error, Result, vk_err};

/// A card (`DXGI_ADAPTER_DESC1`'s part of it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// `VkPhysicalDeviceIDProperties::deviceUUID`: names the card to [`DeviceOptions::uuid`].
    pub uuid: [u8; 16],
    /// The card's LUID where the driver gives one (Windows): DXGI's for the same card.
    pub luid: Option<[u8; 8]>,
    pub kind: vk::PhysicalDeviceType,
    /// Bytes of the card's own memory, and of the system's it may use.
    pub local_bytes: u64,
    pub shared_bytes: u64,
    pub driver_version: u32,
}

impl Adapter {
    /// Whether the card is the processor emulating one (lavapipe, SwiftShader).
    pub fn software(&self) -> bool {
        self.kind == vk::PhysicalDeviceType::CPU
    }
}

/// `deviceUUID` and `deviceLUID` (where valid) of a physical device.
pub(crate) fn ids(instance: &ash::Instance, pd: vk::PhysicalDevice) -> ([u8; 16], Option<[u8; 8]>) {
    let mut id = vk::PhysicalDeviceIDProperties::default();
    let mut p2 = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
    unsafe { instance.get_physical_device_properties2(pd, &mut p2) };
    let luid = (id.device_luid_valid != 0).then_some(id.device_luid);
    (id.device_uuid, luid)
}

/// The cards of Vulkan 1.3, discrete first.
pub fn adapters(options: &DeviceOptions) -> Result<Vec<Adapter>> {
    let loader = options
        .loader
        .clone()
        .or_else(|| std::env::var_os("LARP_VK_LOADER").map(Into::into));
    let entry = match &loader {
        Some(path) => unsafe { ash::Entry::load_from(path) }
            .map_err(|e| Error::Load(format!("{}: {e}", path.display())))?,
        None => unsafe { ash::Entry::load() }.map_err(|e| Error::Load(e.to_string()))?,
    };
    let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_3);
    let info = vk::InstanceCreateInfo::default().application_info(&app);
    let instance =
        unsafe { entry.create_instance(&info, None) }.map_err(vk_err("vkCreateInstance"))?;
    let listed = (|| {
        let devices = unsafe { instance.enumerate_physical_devices() }
            .map_err(vk_err("vkEnumeratePhysicalDevices"))?;
        let mut out = Vec::new();
        for pd in devices {
            let props = unsafe { instance.get_physical_device_properties(pd) };
            if props.api_version < vk::API_VERSION_1_3 {
                continue;
            }
            let memory = unsafe { instance.get_physical_device_memory_properties(pd) };
            let heaps = &memory.memory_heaps[..memory.memory_heap_count as usize];
            let local = |h: &&vk::MemoryHeap| h.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL);
            let mut local_bytes: u64 = heaps.iter().filter(local).map(|h| h.size).sum();
            let mut shared_bytes: u64 = heaps.iter().filter(|h| !local(h)).map(|h| h.size).sum();
            if props.device_type == vk::PhysicalDeviceType::INTEGRATED_GPU {
                // (an integrated card's memory is the system's: DXGI says so)
                shared_bytes += local_bytes;
                local_bytes = 0;
            }
            let (uuid, luid) = ids(&instance, pd);
            out.push(Adapter {
                name: props
                    .device_name_as_c_str()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                vendor_id: props.vendor_id,
                device_id: props.device_id,
                uuid,
                luid,
                kind: props.device_type,
                local_bytes,
                shared_bytes,
                driver_version: props.driver_version,
            });
        }
        let rank = |t: vk::PhysicalDeviceType| match t {
            vk::PhysicalDeviceType::DISCRETE_GPU => 0,
            vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 2,
            _ => 3,
        };
        out.sort_by_key(|a| rank(a.kind));
        Ok(out)
    })();
    unsafe { instance.destroy_instance(None) };
    listed
}

impl crate::Device {
    /// The card the device was made on.
    pub fn adapter_ids(&self) -> ([u8; 16], Option<[u8; 8]>) {
        ids(&self.instance, self.physical)
    }
}
