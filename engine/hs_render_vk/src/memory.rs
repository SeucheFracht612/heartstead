//! Buffers and images with their memory. Both free themselves when dropped.

use std::sync::Arc;

use ash::vk;
use gpu_allocator::{MemoryLocation, vulkan::Allocation};

use crate::{VulkanError, error::Attempt, gpu::Gpu};

pub(crate) struct Buffer {
    gpu: Arc<Gpu>,
    pub raw: vk::Buffer,
    memory: Option<Allocation>,
}

impl Buffer {
    /// A buffer that the processor writes and the graphics card reads.
    pub fn upload(
        gpu: &Arc<Gpu>,
        name: &str,
        size: usize,
        usage: vk::BufferUsageFlags,
    ) -> Result<Self, VulkanError> {
        Self::new(gpu, name, size, usage, MemoryLocation::CpuToGpu)
    }

    /// A buffer that only the graphics card uses.
    pub fn keep(
        gpu: &Arc<Gpu>,
        name: &str,
        size: usize,
        usage: vk::BufferUsageFlags,
    ) -> Result<Self, VulkanError> {
        Self::new(gpu, name, size, usage, MemoryLocation::GpuOnly)
    }

    /// A buffer that receives a copy from the graphics card, for the processor to read.
    pub fn download(gpu: &Arc<Gpu>, name: &str, size: usize) -> Result<Self, VulkanError> {
        let usage = vk::BufferUsageFlags::TRANSFER_DST;
        Self::new(gpu, name, size, usage, MemoryLocation::GpuToCpu)
    }

    fn new(
        gpu: &Arc<Gpu>,
        name: &str,
        size: usize,
        usage: vk::BufferUsageFlags,
        location: MemoryLocation,
    ) -> Result<Self, VulkanError> {
        let info = vk::BufferCreateInfo::default()
            .size(size as u64)
            .usage(usage);
        // SAFETY: `info` is complete. If anything below fails, dropping `buffer` cleans up.
        let raw = unsafe { gpu.device.create_buffer(&info, None) }.attempt("create a buffer")?;
        let mut buffer = Self {
            gpu: gpu.clone(),
            raw,
            memory: None,
        };
        // SAFETY: the buffer is new, so it has no memory yet, and it gets memory that fits.
        unsafe {
            let requirements = gpu.device.get_buffer_memory_requirements(raw);
            let memory = gpu.allocate(name, requirements, location, true)?;
            let memory = buffer.memory.insert(memory);
            (gpu.device
                .bind_buffer_memory(raw, memory.memory(), memory.offset()))
            .attempt("give memory to a buffer")?;
        }
        Ok(buffer)
    }

    pub fn bytes(&self) -> &[u8] {
        let memory = self.memory.as_ref().and_then(Allocation::mapped_slice);
        memory.unwrap_or_default()
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        let memory = self.memory.as_mut().and_then(Allocation::mapped_slice_mut);
        memory.unwrap_or_default()
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: whoever drops it makes sure that the graphics card no longer uses it.
        unsafe { self.gpu.device.destroy_buffer(self.raw, None) };
        if let Some(memory) = self.memory.take() {
            self.gpu.free(memory);
        }
    }
}

/// A picture on the graphics card.
pub(crate) struct Image {
    gpu: Arc<Gpu>,
    pub raw: vk::Image,
    pub view: vk::ImageView,
    memory: Option<Allocation>,
}

impl Image {
    pub fn new(
        gpu: &Arc<Gpu>,
        name: &str,
        size: [u32; 2],
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> Result<Self, VulkanError> {
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(extent(size).into())
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .usage(usage);
        // SAFETY: `info` is complete. If anything below fails, dropping `image` cleans up.
        let raw = unsafe { gpu.device.create_image(&info, None) }.attempt("create an image")?;
        let mut image = Self {
            gpu: gpu.clone(),
            raw,
            view: vk::ImageView::null(),
            memory: None,
        };
        // SAFETY: the image is new, so it has no memory yet, and it gets memory that fits.
        unsafe {
            let requirements = gpu.device.get_image_memory_requirements(raw);
            let memory = gpu.allocate(name, requirements, MemoryLocation::GpuOnly, false)?;
            let memory = image.memory.insert(memory);
            (gpu.device
                .bind_image_memory(raw, memory.memory(), memory.offset()))
            .attempt("give memory to an image")?;
        }
        image.view = view(gpu, raw, format)?;
        Ok(image)
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: whoever drops it makes sure that the graphics card no longer uses it.
        unsafe {
            self.gpu.device.destroy_image_view(self.view, None);
            self.gpu.device.destroy_image(self.raw, None);
        }
        if let Some(memory) = self.memory.take() {
            self.gpu.free(memory);
        }
    }
}

/// Lets the graphics card use a whole image. Whoever calls this has to destroy the result.
pub(crate) fn view(
    gpu: &Gpu,
    image: vk::Image,
    format: vk::Format,
) -> Result<vk::ImageView, VulkanError> {
    let info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::TYPE_2D)
        .format(format)
        .subresource_range(whole(format));
    // SAFETY: the image exists and has this format.
    unsafe { gpu.device.create_image_view(&info, None) }.attempt("use an image")
}

pub(crate) const DEPTH: vk::Format = vk::Format::D32_SFLOAT;

/// All of an image. None of ours has layers or smaller copies of itself.
pub(crate) fn whole(format: vk::Format) -> vk::ImageSubresourceRange {
    let aspect = match format {
        DEPTH => vk::ImageAspectFlags::DEPTH,
        _ => vk::ImageAspectFlags::COLOR,
    };
    vk::ImageSubresourceRange::default()
        .aspect_mask(aspect)
        .level_count(1)
        .layer_count(1)
}

pub(crate) fn extent([width, height]: [u32; 2]) -> vk::Extent2D {
    vk::Extent2D { width, height }
}
