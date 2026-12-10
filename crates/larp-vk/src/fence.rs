//! D3D12 fences as timeline semaphores.
//!
//! One difference: a D3D12 fence may be set to a value below its current one (`Signal` takes
//! any value), a timeline semaphore only rises. Signals at or below the current value are left
//! out here ([`Fence::signal`]); a caller that lowers a fence to start again from 0 must make a
//! new one.

use std::sync::Arc;
use std::time::Duration;

use ash::vk;

use crate::device::{Device, Queue};
use crate::error::{Result, vk_err};

pub struct Fence {
    device: Arc<Device>,
    pub raw: vk::Semaphore,
}

impl Fence {
    pub fn new(device: &Arc<Device>, initial: u64) -> Result<Self> {
        let mut timeline = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(initial);
        let info = vk::SemaphoreCreateInfo::default().push_next(&mut timeline);
        let raw = unsafe { device.raw.create_semaphore(&info, None) }
            .map_err(vk_err("vkCreateSemaphore"))?;
        Ok(Self {
            device: device.clone(),
            raw,
        })
    }

    /// `GetCompletedValue`.
    pub fn completed(&self) -> Result<u64> {
        unsafe { self.device.raw.get_semaphore_counter_value(self.raw) }
            .map_err(vk_err("vkGetSemaphoreCounterValue"))
    }

    /// `ID3D12Fence::Signal` from the CPU: a value at or below the current one is left out.
    pub fn signal(&self, value: u64) -> Result<()> {
        if value <= self.completed()? {
            return Ok(());
        }
        let info = vk::SemaphoreSignalInfo::default()
            .semaphore(self.raw)
            .value(value);
        unsafe { self.device.raw.signal_semaphore(&info) }.map_err(vk_err("vkSignalSemaphore"))
    }

    /// Waits until the fence reaches `value`: whether it did within `timeout` (`None`: no limit).
    pub fn wait(&self, value: u64, timeout: Option<Duration>) -> Result<bool> {
        let semaphores = [self.raw];
        let values = [value];
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        let ns = timeout.map_or(u64::MAX, |t| t.as_nanos().min(u128::from(u64::MAX)) as u64);
        match unsafe { self.device.raw.wait_semaphores(&info, ns) } {
            Ok(()) => Ok(true),
            Err(vk::Result::TIMEOUT) => Ok(false),
            Err(e) => Err(vk_err("vkWaitSemaphores")(e)),
        }
    }
}

impl Drop for Fence {
    fn drop(&mut self) {
        unsafe { self.device.raw.destroy_semaphore(self.raw, None) };
    }
}

impl Queue {
    /// `ExecuteCommandLists` with the queue's `Wait`s before and `Signal`s after: the lists run
    /// once every `(fence, value)` of `waits` is reached, and set each of `signals` when done.
    pub fn submit(
        &self,
        device: &Device,
        lists: &[vk::CommandBuffer],
        waits: &[(&Fence, u64)],
        signals: &[(&Fence, u64)],
    ) -> Result<()> {
        let wait_infos: Vec<_> = waits
            .iter()
            .map(|(f, v)| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(f.raw)
                    .value(*v)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        let signal_infos: Vec<_> = signals
            .iter()
            .map(|(f, v)| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(f.raw)
                    .value(*v)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        let list_infos: Vec<_> = lists
            .iter()
            .map(|&c| vk::CommandBufferSubmitInfo::default().command_buffer(c))
            .collect();
        let submit = vk::SubmitInfo2::default()
            .wait_semaphore_infos(&wait_infos)
            .command_buffer_infos(&list_infos)
            .signal_semaphore_infos(&signal_infos);
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            device
                .raw
                .queue_submit2(self.raw, &[submit], vk::Fence::null())
        }
        .map_err(vk_err("vkQueueSubmit2"))
    }
}
