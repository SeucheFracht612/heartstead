use glam::Vec3;
use hs_core::pos::{SpaceId, VoxelPos};

use crate::{MeshAt, Overlay};

/// A point in the world: a voxel, and the distance in metres from that voxel's lowest corner.
///
/// The two parts stay separate until the camera's position has been subtracted. A single `f32`
/// moves in steps of 32 metres at the edge of the world.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub voxel: VoxelPos,
    pub offset: Vec3,
}

/// Where the picture is taken from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub space: SpaceId,
    /// The offset must be between 0 and 1.
    pub at: Point,
    /// Direction in radians: 0 looks along -z, and a quarter turn to the right along +x.
    pub yaw: f32,
    /// Radians above the horizon, at most a quarter turn either way.
    pub pitch: f32,
    /// The vertical field of view in radians.
    pub fov: f32,
}

impl Camera {
    /// The direction in which the camera looks, with length 1.
    pub fn direction(&self) -> Vec3 {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        Vec3::new(sin_yaw * cos_pitch, sin_pitch, -cos_yaw * cos_pitch)
    }
}

/// An opaque sRGB colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

/// A solid box. Its sides differ slightly in brightness, so that its shape can be seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Box3 {
    /// The lowest corner.
    pub at: Point,
    /// Edge lengths in metres.
    pub size: Vec3,
    pub color: Color,
}

/// A line that is one pixel wide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub from: Point,
    pub to: Point,
    pub color: Color,
}

/// Everything in one picture. All positions are in the camera's space.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub camera: Camera,
    pub background: Color,
    pub meshes: Vec<MeshAt>,
    pub boxes: Vec<Box3>,
    pub lines: Vec<Line>,
    pub overlay: Overlay,
}
