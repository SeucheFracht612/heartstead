//! What to draw, as plain data. Nothing in here knows about a GPU.
//!
//! A client describes each picture as a [`Frame`]. A backend draws it: `hs_render_vk` with
//! Vulkan, or `hs_render_headless` without any GPU, for tests. Both send every frame through the
//! same [`Checker`], so they refuse exactly the same ones.

mod check;
mod frame;
mod mesh;
mod meshes;
mod overlay;
mod room;

pub use check::{BoxData, Checker, LineData, PartData, Prepared, Refused, limits};
pub use frame::{Box3, Camera, Color, Frame, Line, Point};
pub use mesh::{Around, Detail, Mesh, Mesher, Quad};
pub use meshes::{MeshAt, MeshChanges, MeshDraw, MeshId};
pub use overlay::{ImageChange, ImageChanges, ImageId, Overlay, OverlayPart, OverlayVertex};
pub use room::Place;

/// The colour of a material that has none. It is meant to be noticed.
pub const MISSING: Color = Color([255, 0, 255]);

/// Draws frames.
pub trait Renderer {
    /// Sends, replaces, and removes the images that overlays use. Either all changes happen, or
    /// none if one of them is refused.
    fn change_images(&mut self, changes: &ImageChanges) -> Result<(), RenderError>;

    /// Sends and removes meshes. Either all changes happen, or none if one of them is refused.
    fn change_meshes(&mut self, changes: &MeshChanges) -> Result<(), RenderError>;

    /// Sets the colour of each material, starting with number 0. All others are [`MISSING`].
    fn set_materials(&mut self, colors: &[Color]) -> Result<(), RenderError>;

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
