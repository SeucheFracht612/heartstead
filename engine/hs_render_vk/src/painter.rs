//! Draws checked frames into a picture, whether that picture is shown in a window or not.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use ash::vk;
use glam::Mat4;
use hs_render::{
    BoxData, Checker, Color, Frame, ImageChange, ImageChanges, ImageId, LineData, MeshChanges,
    OverlayVertex, Prepared, Refused, RenderError, limits,
};

use crate::{
    VulkanError,
    error::Attempt,
    frames::{Frames, IN_PROGRESS, Work},
    gpu::{Gpu, Owned},
    memory::{Buffer, DEPTH, Image, extent, whole},
    meshes::Meshes,
    pipeline::{MATRIX_SIZE, Pipelines},
};

// Where each kind of data starts in the buffer that every frame fills. There is room for as much
// as a checked frame can contain.
const BOXES_AT: usize = 0;
const LINES_AT: usize = BOXES_AT + limits::BOXES * size_of::<BoxData>();
const VERTICES_AT: usize = LINES_AT + limits::LINES * size_of::<LineData>();
const INDICES_AT: usize = VERTICES_AT + limits::OVERLAY_VERTICES * size_of::<OverlayVertex>();
const DATA_SIZE: usize = INDICES_AT + limits::OVERLAY_INDICES * size_of::<u32>();

/// Not sRGB, because the overlay multiplies its colours before they are converted.
const OVERLAY_IMAGE: vk::Format = vk::Format::R8G8B8A8_UNORM;

/// What the graphics card currently uses an image for: its arrangement in memory, and which steps
/// read or write it.
#[derive(Clone, Copy)]
pub(crate) struct Use(
    pub vk::ImageLayout,
    pub vk::PipelineStageFlags2,
    pub vk::AccessFlags2,
);

impl Use {
    /// The content no longer matters, but whatever wrote it has to be done.
    fn forget(self) -> Self {
        Self(vk::ImageLayout::UNDEFINED, self.1, self.2)
    }
}

const NOTHING: Use = Use(
    vk::ImageLayout::UNDEFINED,
    vk::PipelineStageFlags2::NONE,
    vk::AccessFlags2::NONE,
);
const DRAWN_TO: Use = Use(
    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
    vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
    // Also reads, for transparency.
    vk::AccessFlags2::from_raw(
        vk::AccessFlags2::COLOR_ATTACHMENT_WRITE.as_raw()
            | vk::AccessFlags2::COLOR_ATTACHMENT_READ.as_raw(),
    ),
);
const DEPTH_TEST: Use = Use(
    vk::ImageLayout::DEPTH_ATTACHMENT_OPTIMAL,
    vk::PipelineStageFlags2::from_raw(
        vk::PipelineStageFlags2::EARLY_FRAGMENT_TESTS.as_raw()
            | vk::PipelineStageFlags2::LATE_FRAGMENT_TESTS.as_raw(),
    ),
    vk::AccessFlags2::from_raw(
        vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE.as_raw()
            | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_READ.as_raw(),
    ),
);
const COPIED_TO: Use = Use(
    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
    vk::PipelineStageFlags2::COPY,
    vk::AccessFlags2::TRANSFER_WRITE,
);
pub(crate) const COPIED_FROM: Use = Use(
    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
    vk::PipelineStageFlags2::COPY,
    vk::AccessFlags2::TRANSFER_READ,
);
const READ_BY_SHADERS: Use = Use(
    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
    vk::PipelineStageFlags2::FRAGMENT_SHADER,
    vk::AccessFlags2::SHADER_SAMPLED_READ,
);
/// The semaphore for a window's picture is awaited in the step that draws, so the first change of
/// use has to come after that step.
pub(crate) const HANDED_OVER: Use = Use(
    vk::ImageLayout::UNDEFINED,
    vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT,
    vk::AccessFlags2::NONE,
);
/// Showing it on the screen waits for a semaphore, which covers everything before it.
pub(crate) const SHOWN: Use = Use(
    vk::ImageLayout::PRESENT_SRC_KHR,
    vk::PipelineStageFlags2::NONE,
    vk::AccessFlags2::NONE,
);

/// A picture to draw into, whose old content does not matter.
#[derive(Clone, Copy)]
pub(crate) struct Target {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub size: [u32; 2],
    /// What used the picture before.
    pub before: Use,
    /// What needs it after drawing.
    pub then: Use,
}

/// An image that overlays can use.
struct OverlayImage {
    image: Image,
    set: vk::DescriptorSet,
    _pool: Owned<vk::DescriptorPool>,
}

/// The data of one frame.
struct Data {
    buffer: Buffer,
    set: vk::DescriptorSet,
}

/// How the renderer is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stats {
    pub gpu_name: String,
    /// How long the graphics card took to draw the last measured frame, if it can tell.
    pub gpu_time: Option<Duration>,
    /// How much of the last call to `draw` was spent waiting for the graphics card or the screen.
    pub waited: Duration,
    /// Bytes of graphics memory in use.
    pub memory_used: u64,
    /// Bytes of graphics memory taken from the system, including what is kept for later.
    pub memory_reserved: u64,
}

pub(crate) struct Painter {
    pub gpu: Arc<Gpu>,
    pub frames: Frames,
    checker: Checker,
    prepared: Prepared,
    pipelines: Pipelines,
    data: Vec<Data>,
    _data_pool: Owned<vk::DescriptorPool>,
    images: BTreeMap<ImageId, OverlayImage>,
    meshes: Meshes,
    depth: Option<([u32; 2], Image)>,
}

impl Painter {
    /// `format` is the format of all pictures that it will draw.
    pub fn new(gpu: &Arc<Gpu>, format: vk::Format) -> Result<Self, VulkanError> {
        let pipelines = Pipelines::new(gpu, format)?;
        let kind = vk::DescriptorType::STORAGE_BUFFER;
        let pool = pool(gpu, IN_PROGRESS as u32, &[(kind, 3 * IN_PROGRESS as u32)])?;
        let data = (0..IN_PROGRESS)
            .map(|_| {
                let usage =
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::INDEX_BUFFER;
                let buffer = Buffer::upload(gpu, "frame data", DATA_SIZE, usage)?;
                let set = set(gpu, pool.raw, pipelines.data.raw)?;
                let part = |from: usize, to: usize| {
                    [vk::DescriptorBufferInfo::default()
                        .buffer(buffer.raw)
                        .offset(from as u64)
                        .range((to - from) as u64)]
                };
                let parts = [
                    part(BOXES_AT, LINES_AT),
                    part(LINES_AT, VERTICES_AT),
                    part(VERTICES_AT, INDICES_AT),
                ];
                let writes = [0, 1, 2].map(|i| {
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(i as u32)
                        .descriptor_type(kind)
                        .buffer_info(&parts[i])
                });
                // SAFETY: the set is new, so nothing uses it yet, and the buffer lives as long.
                unsafe { gpu.device.update_descriptor_sets(&writes, &[]) };
                Ok(Data { buffer, set })
            })
            .collect::<Result<_, VulkanError>>()?;
        Ok(Self {
            gpu: gpu.clone(),
            frames: Frames::new(gpu)?,
            checker: Checker::default(),
            prepared: Prepared::default(),
            meshes: Meshes::new(gpu, &pipelines)?,
            pipelines,
            data,
            _data_pool: pool,
            images: BTreeMap::new(),
            depth: None,
        })
    }

    pub fn stats(&self) -> Stats {
        let (memory_used, memory_reserved) = self.gpu.memory();
        Stats {
            gpu_name: self.gpu.name.clone(),
            gpu_time: self.frames.gpu_time,
            waited: self.frames.waited,
            memory_used,
            memory_reserved,
        }
    }

    pub fn change_images(&mut self, changes: &ImageChanges) -> Result<(), RenderError> {
        self.checker.images(changes)?;
        if changes.is_empty() {
            return Ok(());
        }
        let work = self.frames.begin()?;
        for change in &changes.set {
            self.change_image(work, change)?;
        }
        for image in &changes.remove {
            if let Some(image) = self.images.remove(image) {
                self.frames.retire(image);
            }
        }
        Ok(self.frames.submit(work, None, None)?)
    }

    pub fn change_meshes(&mut self, changes: &MeshChanges) -> Result<(), RenderError> {
        self.checker.meshes(changes)?;
        for (id, mesh) in &changes.add {
            // Those that are removed again at once have no place any more.
            if let Some(place) = self.checker.place(*id) {
                self.meshes.add(*id, place, mesh);
            }
        }
        for id in &changes.remove {
            self.meshes.remove(*id);
        }
        while self.meshes.has_too_much_waiting() {
            let work = self.frames.begin()?;
            (self.meshes).copy(&self.gpu, &self.pipelines, &mut self.frames, work)?;
            self.frames.submit(work, None, None)?;
        }
        Ok(())
    }

    pub fn set_materials(&mut self, colors: &[Color]) -> Result<(), RenderError> {
        self.checker.materials(colors)?;
        self.meshes.set_colors(colors);
        Ok(())
    }

    fn change_image(&mut self, work: Work, change: &ImageChange) -> Result<(), VulkanError> {
        let (gpu, device) = (&self.gpu, &self.gpu.device);
        let pixels = change.pixels.as_flattened();
        let usage = vk::BufferUsageFlags::TRANSFER_SRC;
        let mut upload = Buffer::upload(gpu, "image upload", pixels.len(), usage)?;
        upload.bytes_mut()[..pixels.len()].copy_from_slice(pixels);

        let mut before = READ_BY_SHADERS;
        if change.at.is_none() {
            let image = overlay_image(gpu, &self.pipelines, change.size)?;
            if let Some(old) = self.images.insert(change.image, image) {
                self.frames.retire(old);
            }
            before = NOTHING;
        }
        // The checker knows the same images, so this one exists.
        let Some(image) = self.images.get(&change.image) else {
            return Ok(());
        };
        let [x, y] = change.at.unwrap_or_default().map(u32::cast_signed);
        let layers = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(1);
        let region = vk::BufferImageCopy::default()
            .image_subresource(layers)
            .image_offset(vk::Offset3D { x, y, z: 0 })
            .image_extent(extent(change.size).into());
        // SAFETY: the commands are being prepared. The checker made sure that the region lies
        // inside the image, and both the buffer and the image are kept until the copy is done.
        unsafe {
            change_use(gpu, work, image.image.raw, OVERLAY_IMAGE, before, COPIED_TO);
            device.cmd_copy_buffer_to_image(
                work.commands,
                upload.raw,
                image.image.raw,
                COPIED_TO.0,
                &[region],
            );
            change_use(
                gpu,
                work,
                image.image.raw,
                OVERLAY_IMAGE,
                COPIED_TO,
                READ_BY_SHADERS,
            );
        }
        self.frames.retire(upload);
        Ok(())
    }

    /// Checks a frame for a picture of the given size, and remembers the result for `paint`.
    pub fn check(&mut self, frame: &Frame, size: [u32; 2]) -> Result<(), Refused> {
        self.checker.frame(frame, size, &mut self.prepared)
    }

    /// Draws the frame that was checked last. `target` must have the size that it was checked for.
    pub fn paint(&mut self, work: Work, frame: &Frame, target: Target) -> Result<(), VulkanError> {
        self.fill(work, frame);
        let depth = self.depth(target.size)?;
        self.frames.note_time(work, 0);
        (self.meshes).copy(&self.gpu, &self.pipelines, &mut self.frames, work)?;
        let (gpu, device, commands) = (&self.gpu, &self.gpu.device, work.commands);

        let color = [vk::RenderingAttachmentInfo::default()
            .image_view(target.view)
            .image_layout(DRAWN_TO.0)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: linear(frame.background),
                },
            })];
        // Nothing is ever infinitely far away, so 0 is behind everything.
        let depth_info = vk::RenderingAttachmentInfo::default()
            .image_view(depth.1)
            .image_layout(DEPTH_TEST.0)
            .load_op(vk::AttachmentLoadOp::CLEAR)
            .store_op(vk::AttachmentStoreOp::DONT_CARE)
            .clear_value(vk::ClearValue::default());
        let area = vk::Rect2D::default().extent(extent(target.size));
        let info = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&color)
            .depth_attachment(&depth_info);
        let [width, height] = target.size.map(|n| n as f32);
        // The negative height makes up point up, as in the rest of the engine.
        let viewport = vk::Viewport {
            x: 0.0,
            y: height,
            width,
            height: -height,
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let layout = self.pipelines.layout.raw;
        let graphics = vk::PipelineBindPoint::GRAPHICS;
        let data = &self.data[work.slot];
        let push = |matrix: Mat4| {
            let bytes = matrix.to_cols_array();
            let bytes: &[u8] = bytemuck::cast_slice(&bytes);
            debug_assert_eq!(bytes.len(), MATRIX_SIZE as usize);
            // SAFETY: the layout has room for exactly one matrix.
            unsafe {
                let stage = vk::ShaderStageFlags::VERTEX;
                device.cmd_push_constants(commands, layout, stage, 0, bytes);
            }
        };

        // SAFETY: the commands are being prepared, and everything they use belongs to this
        // renderer, which keeps it until they are done. The checker made sure that no draw reaches
        // beyond the data of this frame.
        unsafe {
            // The last frame may still be drawing with the same depth.
            change_use(
                gpu,
                work,
                target.image,
                target.format,
                target.before.forget(),
                DRAWN_TO,
            );
            change_use(gpu, work, depth.0, DEPTH, DEPTH_TEST.forget(), DEPTH_TEST);
            device.cmd_begin_rendering(commands, &info);
            device.cmd_set_viewport(commands, 0, &[viewport]);
            device.cmd_set_scissor(commands, 0, &[area]);
            let meshes = (self.prepared.draws(), target.size[1]);
            let matrix = self.prepared.matrix();
            (self.meshes).draw(gpu, &self.pipelines, work, frame, matrix, meshes);

            device.cmd_bind_descriptor_sets(commands, graphics, layout, 0, &[data.set], &[]);
            push(self.prepared.matrix());
            for (pipeline, vertices, count) in [
                (&self.pipelines.boxes, 36, self.prepared.boxes().len()),
                (&self.pipelines.lines, 2, self.prepared.lines().len()),
            ] {
                if count > 0 {
                    device.cmd_bind_pipeline(commands, graphics, pipeline.raw);
                    device.cmd_draw(commands, vertices, count as u32, 0, 0);
                }
            }

            if !self.prepared.parts().is_empty() {
                push(pixels_to_picture(target.size));
                let at = INDICES_AT as u64;
                let kind = vk::IndexType::UINT32;
                device.cmd_bind_index_buffer(commands, data.buffer.raw, at, kind);
                device.cmd_bind_pipeline(commands, graphics, self.pipelines.overlay.raw);
            }
            for part in self.prepared.parts() {
                // The checker knows the same images, so this one exists.
                let Some(image) = self.images.get(&part.image) else {
                    continue;
                };
                let [left, top, width, height] = part.clip;
                let scissor = vk::Rect2D {
                    offset: vk::Offset2D {
                        x: left.cast_signed(),
                        y: top.cast_signed(),
                    },
                    extent: extent([width, height]),
                };
                let (start, count) = (part.indices.start, part.indices.len() as u32);
                device.cmd_set_scissor(commands, 0, &[scissor]);
                device.cmd_bind_descriptor_sets(commands, graphics, layout, 1, &[image.set], &[]);
                device.cmd_draw_indexed(commands, count, 1, start, 0, 0);
            }
            device.cmd_end_rendering(commands);
            change_use(
                gpu,
                work,
                target.image,
                target.format,
                DRAWN_TO,
                target.then,
            );
        }
        self.frames.note_time(work, 1);
        Ok(())
    }

    /// Copies a checked frame into the buffer of its slot, which no unfinished work uses.
    fn fill(&mut self, work: Work, frame: &Frame) {
        let bytes = self.data[work.slot].buffer.bytes_mut();
        let mut write = |at: usize, data: &[u8]| {
            bytes[at..at + data.len()].copy_from_slice(data);
        };
        write(BOXES_AT, bytemuck::cast_slice(self.prepared.boxes()));
        write(LINES_AT, bytemuck::cast_slice(self.prepared.lines()));
        write(VERTICES_AT, bytemuck::cast_slice(&frame.overlay.vertices));
        write(INDICES_AT, bytemuck::cast_slice(&frame.overlay.indices));
        self.meshes.fill(work, self.prepared.draws());
    }

    /// The depth image and its view. All frames share it, one after the other.
    fn depth(&mut self, size: [u32; 2]) -> Result<(vk::Image, vk::ImageView), VulkanError> {
        if self.depth.as_ref().is_none_or(|(old, _)| *old != size) {
            let usage = vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
            let new = Image::new(&self.gpu, "depth", size, DEPTH, usage)?;
            if let Some(old) = self.depth.take() {
                self.frames.retire(old);
            }
            self.depth = Some((size, new));
        }
        let (_, depth) = self.depth.as_ref().ok_or(VulkanError::OutOfMemory)?;
        Ok((depth.raw, depth.view))
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        // Everything else frees itself, but not while it is in use.
        self.gpu.wait_until_idle();
    }
}

/// Waits until one use of an image is over, and prepares it for the next.
///
/// # Safety
/// The commands must be in preparation, outside of drawing, and the image must exist until they
/// are done.
pub(crate) unsafe fn change_use(
    gpu: &Gpu,
    work: Work,
    image: vk::Image,
    format: vk::Format,
    from: Use,
    to: Use,
) {
    let barrier = [vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(whole(format))
        .old_layout(from.0)
        .src_stage_mask(from.1)
        .src_access_mask(from.2)
        .new_layout(to.0)
        .dst_stage_mask(to.1)
        .dst_access_mask(to.2)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)];
    let info = vk::DependencyInfo::default().image_memory_barriers(&barrier);
    // SAFETY: promised by the caller.
    unsafe { gpu.device.cmd_pipeline_barrier2(work.commands, &info) };
}

fn overlay_image(
    gpu: &Arc<Gpu>,
    pipelines: &Pipelines,
    size: [u32; 2],
) -> Result<OverlayImage, VulkanError> {
    let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
    let image = Image::new(gpu, "overlay image", size, OVERLAY_IMAGE, usage)?;
    let kind = vk::DescriptorType::SAMPLED_IMAGE;
    let pool = pool(gpu, 1, &[(kind, 1), (vk::DescriptorType::SAMPLER, 1)])?;
    let set = set(gpu, pool.raw, pipelines.image.raw)?;
    let info = [vk::DescriptorImageInfo::default()
        .image_view(image.view)
        .image_layout(READ_BY_SHADERS.0)];
    let write = vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(0)
        .descriptor_type(kind)
        .image_info(&info);
    // SAFETY: the set is new, so nothing uses it yet, and the image lives as long.
    unsafe { gpu.device.update_descriptor_sets(&[write], &[]) };
    Ok(OverlayImage {
        image,
        set,
        _pool: pool,
    })
}

pub(crate) fn pool(
    gpu: &Arc<Gpu>,
    sets: u32,
    kinds: &[(vk::DescriptorType, u32)],
) -> Result<Owned<vk::DescriptorPool>, VulkanError> {
    let sizes: Vec<_> = (kinds.iter())
        .map(|&(kind, count)| {
            vk::DescriptorPoolSize::default()
                .ty(kind)
                .descriptor_count(count)
        })
        .collect();
    let info = vk::DescriptorPoolCreateInfo::default()
        .max_sets(sets)
        .pool_sizes(&sizes);
    // SAFETY: `info` is complete, and `Owned` destroys what is created.
    let pool =
        unsafe { gpu.device.create_descriptor_pool(&info, None) }.attempt("prepare its shaders")?;
    Ok(Owned::new(gpu, pool, |d, pool| unsafe {
        d.destroy_descriptor_pool(pool, None);
    }))
}

/// A new set, which goes away together with its pool.
pub(crate) fn set(
    gpu: &Gpu,
    pool: vk::DescriptorPool,
    layout: vk::DescriptorSetLayout,
) -> Result<vk::DescriptorSet, VulkanError> {
    let layouts = [layout];
    let info = vk::DescriptorSetAllocateInfo::default()
        .descriptor_pool(pool)
        .set_layouts(&layouts);
    // SAFETY: the pool and the layout exist.
    let sets = unsafe { gpu.device.allocate_descriptor_sets(&info) };
    Ok(sets.attempt("prepare its shaders")?[0])
}

fn linear(Color(color): Color) -> [f32; 4] {
    let [r, g, b] = color.map(|c| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    [r, g, b, 1.0]
}

/// Turns pixels from the top left into positions from -1 to 1, with up being up.
fn pixels_to_picture(size: [u32; 2]) -> Mat4 {
    let [width, height] = size.map(|n| n as f32);
    Mat4::from_cols_array_2d(&[
        [2.0 / width, 0.0, 0.0, 0.0],
        [0.0, -2.0 / height, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [-1.0, 1.0, 0.0, 1.0],
    ])
}

impl From<VulkanError> for RenderError {
    fn from(error: VulkanError) -> Self {
        Self::Failed(Box::new(error))
    }
}
