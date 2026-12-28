//! Connects `egui`, which lays out the debug tools, with the renderer.

use egui::{ClippedPrimitive, Event, ImageData, RawInput, Rect, TextureId, epaint::Primitive};
use hs_render::{ImageChange, ImageChanges, ImageId, Overlay, OverlayPart, OverlayVertex, limits};

/// The result of laying out one frame.
pub struct Layout {
    /// Changes to make before drawing the overlay.
    pub before: ImageChanges,
    pub overlay: Overlay,
    /// Changes to make after drawing the overlay.
    pub after: ImageChanges,
}

#[derive(Default)]
pub struct Ui {
    context: egui::Context,
    events: Vec<Event>,
    seconds: f64,
}

impl Ui {
    pub fn event(&mut self, event: Event) {
        self.events.push(event);
    }

    /// Whether the mouse is over a debug tool or dragging one.
    pub fn uses_mouse(&self) -> bool {
        self.context.egui_wants_pointer_input()
    }

    /// Lays out the tools that `add` creates. `scale` is the number of pixels per unit of length,
    /// and `seconds` the time since the last frame.
    pub fn layout(
        &mut self,
        size: [u32; 2],
        scale: f32,
        seconds: f64,
        add: impl FnMut(&mut egui::Ui),
    ) -> Layout {
        self.seconds += seconds;
        self.context.set_pixels_per_point(scale);
        let area = egui::Vec2::from(size.map(|n| n as f32)) / scale;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, area)),
            max_texture_side: Some(limits::IMAGE_EDGE as usize),
            time: Some(self.seconds),
            events: std::mem::take(&mut self.events),
            ..RawInput::default()
        };
        let output = self.context.run_ui(input, add);
        let scale = output.pixels_per_point;
        let parts = self.context.tessellate(output.shapes, scale);
        let mut changes = output.textures_delta;
        Layout {
            before: ImageChanges {
                set: (changes.set.drain())
                    .flat_map(|(id, deltas)| deltas.into_iter().map(move |delta| (id, delta)))
                    .map(|(id, delta)| {
                        let ImageData::Color(image) = delta.image;
                        ImageChange {
                            image: image_id(id),
                            at: delta.pos.map(|at| at.map(|n| n as u32)),
                            size: image.resolution().map(|n| n as u32),
                            pixels: image.pixels().iter().map(egui::Color32::to_array).collect(),
                        }
                    })
                    .collect(),
                remove: vec![],
            },
            overlay: overlay(parts, scale),
            after: ImageChanges {
                set: vec![],
                remove: changes.free.drain().map(image_id).collect(),
            },
        }
    }
}

fn image_id(id: TextureId) -> ImageId {
    match id {
        TextureId::Managed(number) => ImageId(number * 2),
        TextureId::User(number) => ImageId(number * 2 + 1),
    }
}

fn overlay(parts: Vec<ClippedPrimitive>, scale: f32) -> Overlay {
    let mut out = Overlay::default();
    for part in parts {
        // We never add anything but shapes.
        let Primitive::Mesh(mesh) = part.primitive else {
            continue;
        };
        let (vertex, index) = (out.vertices.len() as u32, out.indices.len() as u32);
        (out.vertices).extend(mesh.vertices.iter().map(|corner| OverlayVertex {
            pos: [corner.pos.x * scale, corner.pos.y * scale],
            uv: corner.uv.into(),
            color: corner.color.to_array(),
        }));
        out.indices.extend(mesh.indices.iter().map(|i| vertex + i));
        let Rect { min, max } = part.clip_rect;
        out.parts.push(OverlayPart {
            clip: [min.x, min.y, max.x, max.y].map(|n| n * scale),
            image: image_id(mesh.texture_id),
            indices: index..out.indices.len() as u32,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use egui::{Color32, ColorImage, Mesh, pos2};

    use super::*;

    const SIZE: [u32; 2] = [640, 480];

    fn part(left: f32, image: u64) -> ClippedPrimitive {
        let area = Rect::from_min_max(pos2(left, 1.0), pos2(left + 2.0, 4.0));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let mut mesh = Mesh::with_texture(TextureId::Managed(image));
        mesh.add_rect_with_uv(area, uv, Color32::RED);
        ClippedPrimitive {
            clip_rect: area.expand(0.5),
            primitive: Primitive::Mesh(mesh),
        }
    }

    #[test]
    fn every_part_keeps_its_own_triangles_and_turns_into_pixels() {
        let all = overlay(vec![part(10.0, 1), part(20.0, 2)], 2.0);
        // The same as each one alone, except for the numbers of its vertices.
        let (first, second) = (
            overlay(vec![part(10.0, 1)], 2.0),
            overlay(vec![part(20.0, 2)], 2.0),
        );
        assert_eq!(all.vertices, [first.vertices, second.vertices].concat());
        assert_eq!(all.indices[..6], first.indices);
        let shifted: Vec<u32> = second.indices.iter().map(|i| i + 4).collect();
        assert_eq!(all.indices[6..], shifted);
        assert_eq!(
            [&all.parts[0].indices, &all.parts[1].indices],
            [&(0..6), &(6..12)]
        );
        assert_ne!(all.parts[0].image, all.parts[1].image);

        let pos: Vec<_> = all.vertices.iter().map(|vertex| vertex.pos).collect();
        for corner in [[20.0, 2.0], [24.0, 8.0], [40.0, 2.0], [44.0, 8.0]] {
            assert!(pos.contains(&corner), "{pos:?}");
        }
        assert_eq!(all.parts[1].clip, [39.0, 1.0, 45.0, 9.0]);
    }

    #[test]
    fn images_exist_before_they_are_needed_and_go_away_afterwards() {
        let mut ui = Ui::default();
        let mut texture = None;
        let layout = ui.layout(SIZE, 1.0, 0.1, |ui| {
            texture.get_or_insert_with(|| {
                let image = ColorImage::filled([3, 2], Color32::RED);
                ui.ctx().load_texture("test", image, Default::default())
            });
        });
        let made = layout
            .before
            .set
            .iter()
            .find(|change| change.size == [3, 2]);
        let made = made.unwrap();
        assert_eq!((made.at, made.pixels.len()), (None, 6));
        assert_eq!(made.pixels[0], [255, 0, 0, 255]);
        assert_eq!(
            (&layout.before.remove, &layout.after.remove),
            (&vec![], &vec![])
        );

        let image = made.image;
        drop(texture);
        let layout = ui.layout(SIZE, 1.0, 0.1, |_| {});
        assert_eq!(layout.after.remove, [image]);
        assert_eq!(layout.after.set, []);
    }

    #[test]
    fn time_passes_as_fast_as_outside() {
        let mut ui = Ui::default();
        for _ in 0..10 {
            ui.layout(SIZE, 1.0, 0.25, |_| {});
        }
        assert_eq!(ui.context.input(|input| input.time), 2.5);
    }
}
