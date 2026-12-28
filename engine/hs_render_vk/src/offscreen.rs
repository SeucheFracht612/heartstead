use ash::vk;
use hs_render::{Color, Drawn, Frame, ImageChanges, MeshChanges, RenderError, Renderer};

use crate::{
    Problems, Settings, Stats, VulkanError,
    gpu::{Gpu, Instance},
    memory::{Buffer, Image, extent},
    painter::{COPIED_FROM, Painter, Target},
};

const FORMAT: vk::Format = vk::Format::R8G8B8A8_SRGB;

/// Draws into an image instead of a window, for tests and screenshots.
pub struct Offscreen {
    painter: Painter,
    picture: Image,
    copy: Buffer,
    size: [u32; 2],
    drawn: bool,
}

impl Offscreen {
    pub fn new(size: [u32; 2], settings: &Settings) -> Result<Self, VulkanError> {
        let instance = Instance::new(None, settings.validation)?;
        let gpu = Gpu::new(instance, None, settings.gpu.as_deref())?;
        if !size.iter().all(|&n| (1..=gpu.max_size).contains(&n)) {
            return Err(VulkanError::PictureSize(size));
        }
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC;
        let bytes = size[0] as usize * size[1] as usize * 4;
        Ok(Self {
            painter: Painter::new(&gpu, FORMAT)?,
            picture: Image::new(&gpu, "picture", size, FORMAT, usage)?,
            copy: Buffer::download(&gpu, "copy of the picture", bytes)?,
            size,
            drawn: false,
        })
    }

    /// The last picture as sRGB with alpha, row by row from the top. Black before the first one.
    /// Waits until it is finished.
    pub fn pixels(&mut self) -> Result<Vec<[u8; 4]>, VulkanError> {
        let count = self.size[0] as usize * self.size[1] as usize;
        if !self.drawn {
            return Ok(vec![[0, 0, 0, 255]; count]);
        }
        let frames = &mut self.painter.frames;
        let work = frames.begin()?;
        let layers = vk::ImageSubresourceLayers::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .layer_count(1);
        let region = vk::BufferImageCopy::default()
            .image_subresource(layers)
            .image_extent(extent(self.size).into());
        // Makes the copy visible to the processor.
        let barrier = [vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COPY)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ)];
        let info = vk::DependencyInfo::default().memory_barriers(&barrier);
        // SAFETY: the commands are being prepared. The picture is ready to be copied from since it
        // was drawn, and the buffer has room for all of it.
        unsafe {
            let device = &self.painter.gpu.device;
            device.cmd_copy_image_to_buffer(
                work.commands,
                self.picture.raw,
                COPIED_FROM.0,
                self.copy.raw,
                &[region],
            );
            device.cmd_pipeline_barrier2(work.commands, &info);
        }
        frames.submit(work, None, None)?;
        frames.finish()?;
        let (pixels, _) = self.copy.bytes().as_chunks::<4>();
        Ok(pixels[..count].to_vec())
    }

    pub fn stats(&self) -> Stats {
        self.painter.stats()
    }

    pub fn problems(&self) -> Problems {
        (*self.painter.gpu.instance.problems).clone()
    }
}

impl Renderer for Offscreen {
    fn change_images(&mut self, changes: &ImageChanges) -> Result<(), RenderError> {
        self.painter.change_images(changes)
    }

    fn change_meshes(&mut self, changes: &MeshChanges) -> Result<(), RenderError> {
        self.painter.change_meshes(changes)
    }

    fn set_materials(&mut self, colors: &[Color]) -> Result<(), RenderError> {
        self.painter.set_materials(colors)
    }

    fn draw(&mut self, frame: &Frame) -> Result<Drawn, RenderError> {
        self.painter.check(frame, self.size)?;
        let work = self.painter.frames.begin()?;
        let target = Target {
            image: self.picture.raw,
            view: self.picture.view,
            format: FORMAT,
            size: self.size,
            before: COPIED_FROM,
            then: COPIED_FROM,
        };
        self.painter.paint(work, frame, target)?;
        self.painter.frames.submit(work, None, None)?;
        self.drawn = true;
        Ok(Drawn::Shown)
    }
}
