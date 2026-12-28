//! What all tests of the renderer need.

// Each test program uses a different part of it.
#![allow(dead_code)]

use std::{
    io::Write,
    ops::{Deref, DerefMut},
};

use glam::Vec3;
use hs_core::pos::{SpaceId, VoxelPos};
use hs_render::{Box3, Camera, Color, Drawn, Frame, Overlay, Point, Renderer};
use hs_render_vk::{Offscreen, Problems, Settings, VulkanError};

pub const SIZE: [u32; 2] = [320, 200];
pub const BACKGROUND: Color = Color([20, 40, 60]);

/// A renderer that fails the test on any message from the validation layers, also from cleaning
/// up.
pub struct Checked {
    renderer: Option<Offscreen>,
    problems: Problems,
}

impl Deref for Checked {
    type Target = Offscreen;

    fn deref(&self) -> &Offscreen {
        self.renderer.as_ref().unwrap()
    }
}

impl DerefMut for Checked {
    fn deref_mut(&mut self) -> &mut Offscreen {
        self.renderer.as_mut().unwrap()
    }
}

impl Drop for Checked {
    fn drop(&mut self) {
        self.renderer = None;
        if !std::thread::panicking() {
            assert_eq!(self.problems.list(), Vec::<String>::new());
        }
    }
}

/// `None` if this machine cannot draw. That is an error where `HEARTSTEAD_NEEDS_GPU` is set, so
/// that CI cannot silently skip these tests.
pub fn renderer(size: [u32; 2]) -> Option<Checked> {
    let settings = Settings {
        validation: true,
        ..Settings::default()
    };
    match Offscreen::new(size, &settings) {
        Ok(renderer) => Some(Checked {
            problems: renderer.problems(),
            renderer: Some(renderer),
        }),
        Err(
            error @ (VulkanError::NotInstalled(_)
            | VulkanError::NoValidation
            | VulkanError::NoUsableGpu { .. }),
        ) if std::env::var_os("HEARTSTEAD_NEEDS_GPU").is_none() => {
            // Unlike `eprintln`, this also shows up when the test passes.
            let name = std::thread::current().name().unwrap_or("?").to_owned();
            let _ = writeln!(std::io::stderr(), "SKIPPED {name}: {error}");
            None
        }
        Err(error) => panic!("{error}"),
    }
}

pub fn point(x: i64, y: i64, z: i64) -> Point {
    Point {
        voxel: VoxelPos::new(x, y, z).unwrap(),
        offset: Vec3::ZERO,
    }
}

/// Looks along -z from the middle of a voxel.
pub fn empty(at: Point) -> Frame {
    Frame {
        camera: Camera {
            space: SpaceId::DEFAULT,
            at: Point {
                offset: Vec3::splat(0.5),
                ..at
            },
            yaw: 0.0,
            pitch: 0.0,
            fov: 1.2,
        },
        background: BACKGROUND,
        meshes: vec![],
        boxes: vec![],
        lines: vec![],
        overlay: Overlay::default(),
    }
}

pub fn cube(x: i64, y: i64, z: i64, color: [u8; 3]) -> Box3 {
    Box3 {
        at: point(x, y, z),
        size: Vec3::ONE,
        color: Color(color),
    }
}

impl Checked {
    pub fn picture(&mut self, frame: &Frame) -> Vec<[u8; 4]> {
        assert_eq!(self.draw(frame).unwrap(), Drawn::Shown);
        self.pixels().unwrap()
    }
}

pub fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 3] {
    let [r, g, b, a] = pixels[(y * SIZE[0] + x) as usize];
    assert_eq!(a, 255);
    [r, g, b]
}

pub fn centre(pixels: &[[u8; 4]]) -> [u8; 3] {
    at(pixels, SIZE[0] / 2, SIZE[1] / 2)
}

/// Colours pass through floating point, so the last bit may differ between graphics cards.
#[track_caller]
pub fn assert_close(found: [u8; 3], expected: [u8; 3]) {
    let close = (0..3).all(|i| found[i].abs_diff(expected[i]) <= 1);
    assert!(close, "{found:?} instead of {expected:?}");
}
