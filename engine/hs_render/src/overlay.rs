//! Flat triangles on top of the picture, for debug tools.

use std::ops::Range;

/// Names an image that overlays can use. The client chooses the number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ImageId(pub u64);

/// One corner of an overlay triangle.
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct OverlayVertex {
    /// Pixels from the top left corner of the picture.
    pub pos: [f32; 2],
    /// Position in the image, where (0, 0) is its top left corner and (1, 1) its bottom right.
    pub uv: [f32; 2],
    /// sRGB with premultiplied alpha. The image is multiplied with it.
    pub color: [u8; 4],
}

/// Triangles that share an image and a visible area.
#[derive(Debug, Clone, PartialEq)]
pub struct OverlayPart {
    /// The visible area in pixels: left, top, right, bottom.
    pub clip: [f32; 4],
    pub image: ImageId,
    /// Which of the overlay's indices belong to this part.
    pub indices: Range<u32>,
}

/// Parts are drawn in order, later ones on top.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Overlay {
    pub vertices: Vec<OverlayVertex>,
    /// Three per triangle, each the number of a vertex.
    pub indices: Vec<u32>,
    pub parts: Vec<OverlayPart>,
}

/// New content for an image, or for a part of it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageChange {
    pub image: ImageId,
    /// `None` creates the image or replaces it completely. Otherwise, the top left corner of the
    /// part that changes.
    pub at: Option<[u32; 2]>,
    /// Width and height of the change in pixels.
    pub size: [u32; 2],
    /// sRGB with premultiplied alpha, row by row.
    pub pixels: Vec<[u8; 4]>,
}

/// Removals happen after all other changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageChanges {
    pub set: Vec<ImageChange>,
    pub remove: Vec<ImageId>,
}

impl ImageChanges {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.remove.is_empty()
    }
}
