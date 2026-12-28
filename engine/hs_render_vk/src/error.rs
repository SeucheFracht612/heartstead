use ash::vk;

use crate::shader::ShaderError;

/// Why the renderer could not start or continue. Every message is meant for the player.
#[derive(Debug, thiserror::Error)]
pub enum VulkanError {
    #[error(
        "Vulkan was not found. It comes with the driver of the graphics card, so installing a \
         current driver should help. ({0})"
    )]
    NotInstalled(String),
    #[error("The Vulkan validation layers were not found. They are part of the Vulkan SDK.")]
    NoValidation,
    #[error(
        "No graphics card with a driver for Vulkan 1.3 was found. Installing a current driver may \
         help. {}", list(.found)
    )]
    NoUsableGpu { found: Vec<String> },
    #[error("There is no usable graphics card called \"{wanted}\". {}", list(.found))]
    UnknownGpu { wanted: String, found: Vec<String> },
    #[error("The window cannot be drawn to: {0}")]
    Window(String),
    #[error("A picture cannot have {}x{} pixels on this graphics card.", .0[0], .0[1])]
    PictureSize([u32; 2]),
    #[error(transparent)]
    Shader(#[from] ShaderError),
    #[error("The graphics driver stopped working. Restarting the game should help.")]
    DeviceLost,
    #[error("There is not enough graphics memory.")]
    OutOfMemory,
    #[error("The graphics driver could not {what}: {code}")]
    Call { what: &'static str, code: String },
}

fn list(found: &[String]) -> String {
    if found.is_empty() {
        "There is none at all.".to_owned()
    } else {
        format!("Found: {}.", found.join(", "))
    }
}

impl VulkanError {
    pub(crate) fn call(what: &'static str, code: vk::Result) -> Self {
        match code {
            vk::Result::ERROR_DEVICE_LOST => Self::DeviceLost,
            vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | vk::Result::ERROR_OUT_OF_HOST_MEMORY => {
                Self::OutOfMemory
            }
            _ => Self::Call {
                what,
                code: format!("{code:?}"),
            },
        }
    }
}

/// Says what was being attempted when a call to Vulkan failed.
pub(crate) trait Attempt<T> {
    fn attempt(self, what: &'static str) -> Result<T, VulkanError>;
}

impl<T> Attempt<T> for Result<T, vk::Result> {
    fn attempt(self, what: &'static str) -> Result<T, VulkanError> {
        self.map_err(|code| VulkanError::call(what, code))
    }
}
