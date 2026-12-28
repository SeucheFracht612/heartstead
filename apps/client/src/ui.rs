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
