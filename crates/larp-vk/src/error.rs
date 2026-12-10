use ash::vk;

/// What went wrong on the host.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Vulkan could not be loaded: {0}")]
    Load(String),
    /// No device has what the port needs: each device and what it lacks.
    #[error("no Vulkan device can run the title:{}", .0.iter().map(|(d, why)| format!("\n  {d}: lacks {}", why.join(", "))).collect::<String>())]
    NoDevice(Vec<(String, Vec<String>)>),
    #[error("{what}: {result}")]
    Vk {
        what: &'static str,
        result: vk::Result,
    },
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Names a failed Vulkan call: `call.map_err(vk_err("vkCreateBuffer"))`.
pub(crate) fn vk_err(what: &'static str) -> impl Fn(vk::Result) -> Error {
    move |result| Error::Vk { what, result }
}
