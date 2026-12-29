//! Draws nothing, but accepts and refuses exactly the same frames as the real renderer. Tests use
//! it to look at what a client would have drawn.

use std::{collections::HashMap, sync::Arc};

use hs_render::{
    Checker, Color, Drawn, Frame, ImageChanges, Mesh, MeshChanges, MeshId, Prepared, RenderError,
    Renderer,
};

#[derive(Debug, Default)]
pub struct Headless {
    size: [u32; 2],
    checker: Checker,
    prepared: Prepared,
    last: Option<Frame>,
    meshes: HashMap<MeshId, Arc<Mesh>>,
    materials: Vec<Color>,
}

impl Headless {
    /// A picture of the given width and height. With a size of 0, it acts like a minimized window.
    pub fn new(size: [u32; 2]) -> Self {
        Self {
            size,
            ..Self::default()
        }
    }

    pub fn resize(&mut self, size: [u32; 2]) {
        self.size = size;
    }

    /// The last frame that was shown.
    pub fn last(&self) -> Option<&Frame> {
        self.last.as_ref()
    }

    /// A mesh that was added and not removed yet.
    pub fn mesh(&self, mesh: MeshId) -> Option<&Arc<Mesh>> {
        self.meshes.get(&mesh)
    }

    /// The colours of the materials.
    pub fn materials(&self) -> &[Color] {
        &self.materials
    }

    /// How many meshes there are.
    pub fn meshes(&self) -> usize {
        self.meshes.len()
    }
}

impl Renderer for Headless {
    fn change_images(&mut self, changes: &ImageChanges) -> Result<(), RenderError> {
        Ok(self.checker.images(changes)?)
    }

    fn change_meshes(&mut self, changes: &MeshChanges) -> Result<(), RenderError> {
        self.checker.meshes(changes)?;
        self.meshes.extend(changes.add.iter().cloned());
        for mesh in &changes.remove {
            self.meshes.remove(mesh);
        }
        Ok(())
    }

    fn set_materials(&mut self, colors: &[Color]) -> Result<(), RenderError> {
        self.checker.materials(colors)?;
        self.materials = colors.to_vec();
        Ok(())
    }

    fn draw(&mut self, frame: &Frame) -> Result<Drawn, RenderError> {
        self.checker.frame(frame, self.size, &mut self.prepared)?;
        if self.size.contains(&0) {
            return Ok(Drawn::Skipped);
        }
        self.last = Some(frame.clone());
        Ok(Drawn::Shown)
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;
    use hs_core::pos::{ChunkPos, Face, InSpace, SpaceId, VoxelPos};
    use hs_render::{
        Around, Camera, Detail, ImageChange, ImageId, Mesher, Overlay, OverlayPart, Point, Refused,
    };
    use hs_world::{
        chunk::Chunk,
        grid::{DEFAULT_MAX_REFINED, Grid, Rules},
        material::MaterialId,
    };

    use super::*;

    fn frame(yaw: f32) -> Frame {
        Frame {
            camera: Camera {
                space: SpaceId::DEFAULT,
                at: Point {
                    voxel: VoxelPos::MAX,
                    offset: Vec3::ZERO,
                },
                yaw,
                pitch: 0.0,
                fov: 1.0,
            },
            background: Color([1, 2, 3]),
            meshes: vec![],
            boxes: vec![],
            lines: vec![],
            overlay: Overlay::default(),
        }
    }

    #[test]
    fn keeps_the_last_frame_that_was_shown() {
        let mut renderer = Headless::new([320, 200]);
        assert_eq!(renderer.last(), None);
        assert_eq!(renderer.draw(&frame(1.0)).unwrap(), Drawn::Shown);
        assert_eq!(renderer.draw(&frame(2.0)).unwrap(), Drawn::Shown);
        assert_eq!(renderer.last(), Some(&frame(2.0)));

        for size in [[0, 0], [320, 0], [0, 200]] {
            renderer.resize(size);
            assert_eq!(renderer.draw(&frame(3.0)).unwrap(), Drawn::Skipped);
        }
        assert_eq!(renderer.last(), Some(&frame(2.0)));
    }

    #[test]
    fn refuses_a_broken_frame_even_while_minimized() {
        for size in [[320, 200], [0, 0]] {
            let mut renderer = Headless::new(size);
            let refused = renderer.draw(&frame(f32::NAN)).unwrap_err();
            assert!(matches!(refused, RenderError::Refused(_)));
            assert_eq!(renderer.last(), None);
        }
    }

    #[test]
    fn knows_which_images_exist() {
        let mut renderer = Headless::new([320, 200]);
        let mut frame = frame(0.0);
        frame.overlay.parts = vec![OverlayPart {
            clip: [0.0, 0.0, 9.0, 9.0],
            image: ImageId(1),
            indices: 0..0,
        }];
        assert!(matches!(
            renderer.draw(&frame),
            Err(RenderError::Refused(Refused::UnknownImage(ImageId(1))))
        ));
        let create = ImageChange {
            image: ImageId(1),
            at: None,
            size: [1, 1],
            pixels: vec![[0; 4]],
        };
        renderer
            .change_images(&ImageChanges {
                set: vec![create],
                remove: vec![],
            })
            .unwrap();
        assert_eq!(renderer.draw(&frame).unwrap(), Drawn::Shown);
    }

    #[test]
    fn keeps_meshes_until_they_are_removed() {
        let at = InSpace {
            space: SpaceId::DEFAULT,
            pos: ChunkPos::MAX,
        };
        let mut grid = Grid::new(Rules::all_solid(DEFAULT_MAX_REFINED));
        for [x, y, z] in Face::ALL.map(Face::normal).into_iter().chain([[0; 3]]) {
            if let Some(pos) = at.pos.offset(x, y, z) {
                grid.insert(InSpace { pos, ..at }, Chunk::uniform(MaterialId(0)));
            }
        }
        let around = Around::of(&grid, at).unwrap();
        let mesh = Arc::new(Mesher::new().mesh(&around, Detail::FULL));
        let change = |add: &[u64], remove: &[u64]| MeshChanges {
            add: add.iter().map(|&id| (MeshId(id), mesh.clone())).collect(),
            remove: remove.iter().map(|&id| MeshId(id)).collect(),
        };

        let mut renderer = Headless::new([320, 200]);
        renderer.change_meshes(&change(&[1, 2], &[])).unwrap();
        // Refused, so nothing of it happens.
        renderer.change_meshes(&change(&[3, 1], &[2])).unwrap_err();
        renderer.change_meshes(&change(&[], &[2, 3])).unwrap_err();
        assert_eq!(renderer.meshes(), 2);
        assert!(Arc::ptr_eq(renderer.mesh(MeshId(1)).unwrap(), &mesh));
        renderer.change_meshes(&change(&[4], &[1, 4])).unwrap();
        assert_eq!(renderer.meshes(), 1);
        assert!(renderer.mesh(MeshId(1)).is_none());

        let grey = Color([9; 3]);
        renderer.set_materials(&vec![grey; 65_536]).unwrap();
        let refused = renderer.set_materials(&vec![grey; 65_537]).unwrap_err();
        assert!(matches!(refused, RenderError::Refused(_)));
    }
}
