//! Draws nothing, but accepts and refuses exactly the same frames as the real renderer. Tests use
//! it to look at what a client would have drawn.

use hs_render::{Checker, Drawn, Frame, ImageChanges, Prepared, RenderError, Renderer};

#[derive(Debug, Default)]
pub struct Headless {
    size: [u32; 2],
    checker: Checker,
    prepared: Prepared,
    last: Option<Frame>,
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
}

impl Renderer for Headless {
    fn change_images(&mut self, changes: &ImageChanges) -> Result<(), RenderError> {
        Ok(self.checker.images(changes)?)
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
    use hs_core::pos::{SpaceId, VoxelPos};
    use hs_render::{Camera, Color, ImageChange, ImageId, Overlay, OverlayPart, Point, Refused};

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
}
