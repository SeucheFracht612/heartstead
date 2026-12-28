//! What to draw, as plain data. Nothing in here knows about a GPU.
//!
//! A client describes each picture as a [`Frame`]. A backend draws it: `hs_render_vk` with
//! Vulkan, or `hs_render_headless` without any GPU, for tests. Both send every frame through the
//! same [`Checker`], so they refuse exactly the same ones.

mod check;
mod frame;
mod mesh;
mod overlay;

pub use check::{BoxData, Checker, LineData, PartData, Prepared, Refused, limits};
pub use frame::{Box3, Camera, Color, Frame, Line, Point};
pub use mesh::{Around, Detail, Mesh, Mesher, Quad};
pub use overlay::{ImageChange, ImageChanges, ImageId, Overlay, OverlayPart, OverlayVertex};

/// Draws frames.
pub trait Renderer {
    /// Sends, replaces, and removes the images that overlays use. Either all changes happen, or
    /// none if one of them is refused.
    fn change_images(&mut self, changes: &ImageChanges) -> Result<(), RenderError>;

    fn draw(&mut self, frame: &Frame) -> Result<Drawn, RenderError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawn {
    Shown,
    /// There was nothing to draw to, because the window is minimized or was just resized.
    Skipped,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// A mistake in the frame itself. The renderer still works.
    #[error("the frame was refused: {0}")]
    Refused(#[from] Refused),
    /// The renderer cannot continue.
    #[error("{0}")]
    Failed(Box<dyn std::error::Error + Send + Sync>),
}
