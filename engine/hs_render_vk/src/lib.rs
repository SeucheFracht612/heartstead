//! Draws frames with Vulkan 1.3.
//!
//! Vulkan does not check what it is told, so a mistake in here can crash the program or the
//! driver. That is why this is the only crate with `unsafe` code, and why none of its public
//! functions need it. Three rules keep the calls correct:
//!
//! - Everything that comes from Vulkan destroys itself when it is dropped, and keeps whatever it
//!   depends on alive until then.
//! - Whatever unfinished work may still use is handed to `Frames::retire` instead of being dropped.
//! - Only frames that passed the checks of `hs_render` reach the graphics card.
//!
//! The tests run with Vulkan's validation layers, which report most other mistakes.

mod choose;
mod error;
mod frames;
mod gpu;
mod memory;
mod meshes;
mod offscreen;
mod painter;
mod pipeline;
mod shader;
mod window;

pub use error::VulkanError;
pub use gpu::Problems;
pub use offscreen::Offscreen;
pub use painter::Stats;
pub use shader::ShaderError;
pub use window::WindowRenderer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Lets Vulkan's validation layers look for mistakes in this crate. Slow, and needs the
    /// Vulkan SDK.
    pub validation: bool,
    /// Show new pictures only when the screen is ready for them, which prevents torn pictures.
    pub vsync: bool,
    /// Part of the name of the graphics card to use. Otherwise, the best one is chosen.
    pub gpu: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            validation: false,
            vsync: true,
            gpu: None,
        }
    }
}
