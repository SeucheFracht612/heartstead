//! Turns a frame into numbers for the GPU, or refuses it.

use std::{collections::BTreeMap, f32::consts::FRAC_PI_2, ops::Range};

use glam::{Mat4, Vec3, camera::rh::proj::directx::perspective_infinite_reverse};

use crate::{
    Camera, Color, Frame, ImageChanges, ImageId, MeshChanges, MeshDraw, MeshId, Overlay, Place,
    Point, meshes::Meshes,
};

/// How much one frame may contain. Backends reserve their memory for this once.
pub mod limits {
    pub const BOXES: usize = 65_536;
    pub const LINES: usize = 65_536;
    pub const OVERLAY_VERTICES: usize = 131_072;
    pub const OVERLAY_INDICES: usize = 393_216;
    pub const OVERLAY_PARTS: usize = 1_024;
    pub const IMAGES: usize = 64;
    /// Pixels along one edge of an image. Every GPU with Vulkan supports this much.
    pub const IMAGE_EDGE: u32 = 4_096;
    /// Pixels in all images together. This many take 128 MiB.
    pub const IMAGE_PIXELS: u64 = 32 * 1024 * 1024;
    /// One for each possible number.
    pub const MATERIALS: usize = 65_536;
    /// Rectangles in the mesh of one chunk. This many take 8 MiB.
    pub const MESH_QUADS: usize = 1 << 20;
    /// All meshes together get this many blocks of graphics memory.
    pub const MESH_BLOCKS: usize = 8;
    /// Rectangles in one block. This many take 64 MiB.
    pub const MESH_BLOCK_QUADS: usize = 1 << 23;
    /// Rectangles in one draw. Larger sides are split.
    pub const DRAW_QUADS: usize = 1 << 14;
    /// Draws for all meshes that a frame lists, even if they are not in the picture.
    pub const MESH_DRAWS: usize = 131_072;
    /// How far a point may be from its voxel, and how long a box may be, in metres.
    pub const OFFSET: f32 = 4_096.0;
}

/// Why a frame, or a change to the images or meshes, was refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Refused {
    #[error("{count} {what} are more than the {limit} allowed")]
    TooMany {
        what: &'static str,
        count: u64,
        limit: u64,
    },
    /// Too large, too small, or not a number.
    #[error("the {part} of {what} number {index} is out of range")]
    OutOfRange {
        what: &'static str,
        part: &'static str,
        index: usize,
    },
    #[error("image {} does not exist", .0.0)]
    UnknownImage(ImageId),
    #[error("image {} cannot be {}x{} pixels", .image.0, .size[0], .size[1])]
    ImageSize { image: ImageId, size: [u32; 2] },
    #[error("a change of image {} does not have one colour per pixel", .0.0)]
    PixelCount(ImageId),
    #[error("a change of image {} reaches outside of it", .0.0)]
    OutsideImage(ImageId),
    #[error("mesh {} does not exist", .0.0)]
    UnknownMesh(MeshId),
    #[error("mesh {} already exists", .0.0)]
    MeshExists(MeshId),
    #[error("there is no room left for mesh {}", .0.0)]
    NoRoom(MeshId),
}

/// A box as the GPU gets it, relative to the camera.
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct BoxData {
    pub low: [f32; 3],
    pub color: [u8; 4],
    pub size: [f32; 3],
    pub unused: u32,
}

/// A line as the GPU gets it, relative to the camera.
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct LineData {
    pub from: [f32; 3],
    pub color: [u8; 4],
    pub to: [f32; 3],
    pub unused: u32,
}

/// A part of the overlay that lies at least partly inside the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct PartData {
    /// Left, top, width, and height of the visible area in whole pixels.
    pub clip: [u32; 4],
    pub image: ImageId,
    pub indices: Range<u32>,
}

/// A checked frame. Only a [`Checker`] can fill it, so a backend can rely on every number.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prepared {
    matrix: Mat4,
    boxes: Vec<BoxData>,
    lines: Vec<LineData>,
    parts: Vec<PartData>,
    pub(crate) draws: Vec<MeshDraw>,
    /// The meshes in the picture: their block, their distance, and where they are in the list.
    pub(crate) near: Vec<(u32, i64, u32)>,
}

impl Prepared {
    /// Turns positions relative to the camera into positions in the picture. Depth is 1 at the
    /// near plane, 5 cm away, and falls towards 0 without ever reaching a far plane.
    pub fn matrix(&self) -> Mat4 {
        self.matrix
    }

    /// The visible parts of all meshes. Those in the same block follow each other, from near to far.
    pub fn draws(&self) -> &[MeshDraw] {
        &self.draws
    }

    pub fn boxes(&self) -> &[BoxData] {
        &self.boxes
    }

    pub fn lines(&self) -> &[LineData] {
        &self.lines
    }

    pub fn parts(&self) -> &[PartData] {
        &self.parts
    }
}

/// Checks frames, and keeps track of the images and meshes that they can use.
#[derive(Debug, Clone, Default)]
pub struct Checker {
    images: BTreeMap<ImageId, [u32; 2]>,
    meshes: Meshes,
}

impl Checker {
    /// Checks changes to the images, and remembers them if they are fine.
    pub fn images(&mut self, changes: &ImageChanges) -> Result<(), Refused> {
        let mut images = self.images.clone();
        for change in &changes.set {
            let (image, size) = (change.image, change.size);
            if !size.iter().all(|&n| (1..=limits::IMAGE_EDGE).contains(&n)) {
                return Err(Refused::ImageSize { image, size });
            }
            if change.pixels.len() as u64 != area(size) {
                return Err(Refused::PixelCount(image));
            }
            if let Some(at) = change.at {
                let whole = images.get(&image).ok_or(Refused::UnknownImage(image))?;
                if (0..2).any(|i| u64::from(at[i]) + u64::from(size[i]) > u64::from(whole[i])) {
                    return Err(Refused::OutsideImage(image));
                }
            } else {
                images.insert(image, size);
            }
        }
        at_most("images", images.len() as u64, limits::IMAGES as u64)?;
        let pixels = images.values().copied().map(area).sum();
        at_most("pixels in images", pixels, limits::IMAGE_PIXELS)?;
        for &image in &changes.remove {
            images.remove(&image).ok_or(Refused::UnknownImage(image))?;
        }
        self.images = images;
        Ok(())
    }

    /// Checks changes to the meshes, and remembers them if they are fine.
    pub fn meshes(&mut self, changes: &MeshChanges) -> Result<(), Refused> {
        self.meshes.change(changes)
    }

    /// Checks the colours of the materials.
    pub fn materials(&self, colors: &[Color]) -> Result<(), Refused> {
        at_most("materials", colors.len() as u64, limits::MATERIALS as u64)
    }

    /// Where a mesh is in graphics memory.
    pub fn place(&self, mesh: MeshId) -> Option<Place> {
        self.meshes.place(mesh)
    }

    /// Checks a frame for a picture of the given size, and fills `out` if it is fine.
    pub fn frame(&self, frame: &Frame, size: [u32; 2], out: &mut Prepared) -> Result<(), Refused> {
        let overlay = &frame.overlay;
        for (what, count, limit) in [
            ("boxes", frame.boxes.len(), limits::BOXES),
            ("lines", frame.lines.len(), limits::LINES),
            (
                "overlay vertices",
                overlay.vertices.len(),
                limits::OVERLAY_VERTICES,
            ),
            (
                "overlay indices",
                overlay.indices.len(),
                limits::OVERLAY_INDICES,
            ),
            ("overlay parts", overlay.parts.len(), limits::OVERLAY_PARTS),
        ] {
            at_most(what, count as u64, limit as u64)?;
        }

        out.matrix = matrix(&frame.camera, size)?;
        let matrix = out.matrix;
        self.meshes
            .draws(&frame.meshes, &frame.camera, &matrix, out)?;
        let camera = &frame.camera.at;
        out.boxes.clear();
        for (index, shape) in frame.boxes.iter().enumerate() {
            let require = |fine, part| in_range(fine, "box", part, index);
            require(offset_is_fine(shape.at.offset), "position")?;
            let edge = 0.0..=limits::OFFSET;
            let size = shape.size.to_array();
            require(size.iter().all(|n| edge.contains(n)), "size")?;
            out.boxes.push(BoxData {
                low: relative(&shape.at, camera),
                color: opaque(shape.color),
                size,
                unused: 0,
            });
        }
        out.lines.clear();
        for (index, line) in frame.lines.iter().enumerate() {
            let require = |fine, part| in_range(fine, "line", part, index);
            require(offset_is_fine(line.from.offset), "start")?;
            require(offset_is_fine(line.to.offset), "end")?;
            out.lines.push(LineData {
                from: relative(&line.from, camera),
                color: opaque(line.color),
                to: relative(&line.to, camera),
                unused: 0,
            });
        }
        self.overlay(overlay, size, &mut out.parts)
    }

    fn overlay(
        &self,
        overlay: &Overlay,
        size: [u32; 2],
        out: &mut Vec<PartData>,
    ) -> Result<(), Refused> {
        for (index, vertex) in overlay.vertices.iter().enumerate() {
            let numbers = [vertex.pos, vertex.uv];
            let fine = numbers.as_flattened().iter().all(|n| n.is_finite());
            in_range(fine, "overlay vertex", "position", index)?;
        }
        let vertices = overlay.vertices.len() as u32;
        if let Some(index) = overlay.indices.iter().position(|&i| i >= vertices) {
            return in_range(false, "overlay index", "vertex", index);
        }
        out.clear();
        for (index, part) in overlay.parts.iter().enumerate() {
            let require = |fine, name| in_range(fine, "overlay part", name, index);
            let Range { start, end } = part.indices;
            let whole_triangles = start <= end && (end - start).is_multiple_of(3);
            let exists = end as usize <= overlay.indices.len();
            require(whole_triangles && exists, "indices")?;
            require(part.clip.iter().all(|n| n.is_finite()), "visible area")?;
            if !self.images.contains_key(&part.image) {
                return Err(Refused::UnknownImage(part.image));
            }
            if let Some(clip) = visible(part.clip, size) {
                out.push(PartData {
                    clip,
                    image: part.image,
                    indices: start..end,
                });
            }
        }
        Ok(())
    }
}

fn area(size: [u32; 2]) -> u64 {
    u64::from(size[0]) * u64::from(size[1])
}

pub(crate) fn at_most(what: &'static str, count: u64, limit: u64) -> Result<(), Refused> {
    if count > limit {
        return Err(Refused::TooMany { what, count, limit });
    }
    Ok(())
}

fn in_range(
    fine: bool,
    what: &'static str,
    part: &'static str,
    index: usize,
) -> Result<(), Refused> {
    if !fine {
        return Err(Refused::OutOfRange { what, part, index });
    }
    Ok(())
}

/// Not a number is in no range, so this refuses it as well.
fn offset_is_fine(offset: Vec3) -> bool {
    let range = -limits::OFFSET..=limits::OFFSET;
    offset.to_array().iter().all(|n| range.contains(n))
}

fn opaque(Color([r, g, b]): Color) -> [u8; 4] {
    [r, g, b, 255]
}

/// Whole voxels are subtracted first. That is exact, and what is left is small near the camera.
fn relative(point: &Point, camera: &Point) -> [f32; 3] {
    let axis = |voxel: i64, camera_voxel: i64, offset: f32, camera_offset: f32| {
        ((voxel - camera_voxel) as f64 + f64::from(offset) - f64::from(camera_offset)) as f32
    };
    let (p, c) = (point, camera);
    [
        axis(p.voxel.x(), c.voxel.x(), p.offset.x, c.offset.x),
        axis(p.voxel.y(), c.voxel.y(), p.offset.y, c.offset.y),
        axis(p.voxel.z(), c.voxel.z(), p.offset.z, c.offset.z),
    ]
}

/// Metres from the camera to the near plane.
const NEAR: f32 = 0.05;
/// Far beyond this, `f32` could no longer tell neighbouring directions apart.
const MAX_YAW: f32 = 1_000.0;

fn matrix(camera: &Camera, size: [u32; 2]) -> Result<Mat4, Refused> {
    let require = |fine, part| in_range(fine, "camera", part, 0);
    let offset = camera.at.offset.to_array();
    require(offset.iter().all(|n| (0.0..=1.0).contains(n)), "offset")?;
    require((-MAX_YAW..=MAX_YAW).contains(&camera.yaw), "yaw")?;
    require((-FRAC_PI_2..=FRAC_PI_2).contains(&camera.pitch), "pitch")?;
    require((0.01..=3.1).contains(&camera.fov), "field of view")?;

    let aspect = size[0].max(1) as f32 / size[1].max(1) as f32;
    let turn = Mat4::from_rotation_x(-camera.pitch) * Mat4::from_rotation_y(camera.yaw);
    Ok(perspective_infinite_reverse(camera.fov, aspect, NEAR) * turn)
}

/// Clips an area to the picture, in whole pixels. `None` if nothing of it can be seen.
fn visible(clip: [f32; 4], size: [u32; 2]) -> Option<[u32; 4]> {
    let [left, top, right, bottom] = clip;
    // The conversion to `u32` turns everything below 0 into 0.
    let (left, top) = (left.floor() as u32, top.floor() as u32);
    let right = (right.ceil() as u32).min(size[0]);
    let bottom = (bottom.ceil() as u32).min(size[1]);
    (left < right && top < bottom).then(|| [left, top, right - left, bottom - top])
}
