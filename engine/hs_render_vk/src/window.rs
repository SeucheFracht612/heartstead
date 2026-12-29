use std::{sync::Arc, time::Instant};

use ash::{khr, vk};
use hs_render::{Color, Drawn, Frame, ImageChanges, MeshChanges, RenderError, Renderer};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use crate::{
    Problems, Settings, Stats, VulkanError,
    error::Attempt,
    frames::IN_PROGRESS,
    gpu::{Gpu, Instance, Owned, lock_loader},
    memory,
    painter::{HANDED_OVER, Painter, SHOWN, Target},
};

/// How long to wait for the window system before giving up on a frame. Some systems hand out no
/// pictures at all while a window is hidden.
const PATIENCE_NS: u64 = 100_000_000;

/// A window that can be drawn to.
trait Window: HasWindowHandle + HasDisplayHandle + Send + Sync {}
impl<W: HasWindowHandle + HasDisplayHandle + Send + Sync> Window for W {}

pub(crate) struct Surface {
    functions: khr::surface::Instance,
    raw: vk::SurfaceKHR,
    _instance: Arc<Instance>,
    /// Must exist for as long as the surface.
    _window: Arc<dyn Window>,
}

impl Surface {
    fn new<W>(instance: &Arc<Instance>, window: Arc<W>) -> Result<Self, VulkanError>
    where
        W: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static,
    {
        let closed = |error: raw_window_handle::HandleError| VulkanError::Window(error.to_string());
        let display = window.display_handle().map_err(closed)?.as_raw();
        let handle = window.window_handle().map_err(closed)?.as_raw();
        // SAFETY: both handles belong to a window that `_window` keeps alive, and the instance was
        // created for this display.
        let raw = unsafe {
            ash_window::create_surface(&instance.entry, &instance.raw, display, handle, None)
        };
        Ok(Self {
            functions: khr::surface::Instance::new(&instance.entry, &instance.raw),
            raw: raw.attempt("draw to the window")?,
            _instance: instance.clone(),
            _window: window,
        })
    }

    /// Whether a graphics card can show its results here.
    pub fn shows(&self, card: vk::PhysicalDevice, family: u32) -> Result<bool, VulkanError> {
        // SAFETY: the card belongs to the same instance.
        let result =
            unsafe { (self.functions).get_physical_device_surface_support(card, family, self.raw) };
        result.attempt("look at the window")
    }

    fn abilities(&self, gpu: &Gpu) -> Result<vk::SurfaceCapabilitiesKHR, VulkanError> {
        // SAFETY: as above.
        let result = unsafe {
            (self.functions).get_physical_device_surface_capabilities(gpu.physical, self.raw)
        };
        result.attempt("look at the window")
    }

    /// One of the two common formats, whichever comes first.
    fn format(&self, gpu: &Gpu) -> Result<vk::Format, VulkanError> {
        // SAFETY: as above.
        let formats =
            unsafe { (self.functions).get_physical_device_surface_formats(gpu.physical, self.raw) }
                .attempt("look at the window")?;
        let known = [vk::Format::B8G8R8A8_SRGB, vk::Format::R8G8B8A8_SRGB];
        (formats.iter())
            .filter(|f| f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR)
            .map(|f| f.format)
            .find(|format| known.contains(format))
            .ok_or_else(|| VulkanError::Window("it does not support sRGB colours".to_owned()))
    }

    /// Without vsync, pictures appear as soon as they are ready, if the system allows it.
    fn mode(&self, gpu: &Gpu, vsync: bool) -> Result<vk::PresentModeKHR, VulkanError> {
        if vsync {
            return Ok(vk::PresentModeKHR::FIFO);
        }
        // SAFETY: as above.
        let modes = unsafe {
            (self.functions).get_physical_device_surface_present_modes(gpu.physical, self.raw)
        }
        .attempt("look at the window")?;
        let wanted = [vk::PresentModeKHR::MAILBOX, vk::PresentModeKHR::IMMEDIATE];
        let found = wanted.into_iter().find(|mode| modes.contains(mode));
        Ok(found.unwrap_or(vk::PresentModeKHR::FIFO))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: everything that uses the surface is dropped before it.
        unsafe { self.functions.destroy_surface(self.raw, None) };
    }
}

/// One of the pictures that the window system shows in turn.
struct Picture {
    image: vk::Image,
    view: Owned<vk::ImageView>,
    /// Tells the window system that the picture is finished.
    finished: Owned<vk::Semaphore>,
}

/// The pictures behind the window. They have a fixed size, so resizing the window replaces them.
struct Chain {
    pictures: Vec<Picture>,
    raw: Owned<vk::SwapchainKHR>,
    size: [u32; 2],
}

/// Draws into a window.
pub struct WindowRenderer {
    chain: Option<Chain>,
    /// Whether the pictures no longer fit the window.
    outdated: bool,
    /// One per slot: tells the graphics card that it may draw to the next picture.
    available: Vec<Owned<vk::Semaphore>>,
    painter: Painter,
    functions: khr::swapchain::Device,
    format: vk::Format,
    surface: Surface,
    size: [u32; 2],
    vsync: bool,
}

impl WindowRenderer {
    /// Keeps the window for as long as it draws to it. `size` is the window's current size in
    /// pixels.
    pub fn new<W>(window: Arc<W>, size: [u32; 2], settings: &Settings) -> Result<Self, VulkanError>
    where
        W: HasWindowHandle + HasDisplayHandle + Send + Sync + 'static,
    {
        let display = window.display_handle();
        let display = display.map_err(|error| VulkanError::Window(error.to_string()))?;
        let instance = Instance::new(Some(display.as_raw()), settings.validation)?;
        let surface = Surface::new(&instance, window.clone())?;
        let gpu = Gpu::new(instance, Some(&surface), settings.gpu.as_deref())?;
        let format = surface.format(&gpu)?;
        Ok(Self {
            chain: None,
            outdated: true,
            available: (0..IN_PROGRESS)
                .map(|_| semaphore(&gpu))
                .collect::<Result<_, _>>()?,
            painter: Painter::new(&gpu, format)?,
            functions: {
                let _guard = lock_loader();
                khr::swapchain::Device::new(&gpu.instance.raw, &gpu.device)
            },
            format,
            surface,
            size,
            vsync: settings.vsync,
        })
    }

    /// Call this whenever the size of the window changes. With a width or height of 0, nothing is
    /// drawn.
    pub fn resize(&mut self, size: [u32; 2]) {
        self.outdated |= self.size != size;
        self.size = size;
    }

    pub fn set_vsync(&mut self, vsync: bool) {
        self.outdated |= self.vsync != vsync;
        self.vsync = vsync;
    }

    pub fn stats(&self) -> Stats {
        self.painter.stats()
    }

    pub fn problems(&self) -> Problems {
        (*self.painter.gpu.instance.problems).clone()
    }

    /// Creates pictures that fit the window. `false` if the window currently has no size.
    fn renew(&mut self) -> Result<bool, VulkanError> {
        let gpu = self.painter.gpu.clone();
        let abilities = self.surface.abilities(&gpu)?;
        let size = picture_size(&abilities, self.size);
        if size.contains(&0) {
            return Ok(false);
        }
        // The window system also shows one of them, so with fewer the renderer would have to wait.
        let mut count = abilities.min_image_count + 1;
        if abilities.max_image_count > 0 {
            count = count.min(abilities.max_image_count);
        }
        let opaque = vk::CompositeAlphaFlagsKHR::OPAQUE;
        let alpha = if abilities.supported_composite_alpha.contains(opaque) {
            opaque
        } else {
            vk::CompositeAlphaFlagsKHR::INHERIT
        };
        let old = self.chain.as_ref();
        let info = vk::SwapchainCreateInfoKHR::default()
            .surface(self.surface.raw)
            .min_image_count(count)
            .image_format(self.format)
            .image_color_space(vk::ColorSpaceKHR::SRGB_NONLINEAR)
            .image_extent(memory::extent(size))
            .image_array_layers(1)
            .image_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .pre_transform(abilities.current_transform)
            .composite_alpha(alpha)
            .present_mode(self.surface.mode(&gpu, self.vsync)?)
            .clipped(true)
            .old_swapchain(old.map_or(vk::SwapchainKHR::null(), |old| old.raw.raw));
        // The old pictures must not be in use when they go.
        gpu.wait_until_idle();
        // SAFETY: `info` follows the abilities of the surface, and `Owned` destroys what is
        // created. The pictures belong to the chain.
        let (raw, images) = unsafe {
            let raw = (self.functions.create_swapchain(&info, None))
                .attempt("create pictures for the window")?;
            let raw = Owned::new(&gpu, raw, {
                let functions = self.functions.clone();
                move |_, raw| functions.destroy_swapchain(raw, None)
            });
            self.chain = None;
            let images = (self.functions.get_swapchain_images(raw.raw))
                .attempt("create pictures for the window")?;
            (raw, images)
        };
        let pictures = images.into_iter().map(|image| {
            let view = memory::view(&gpu, image, self.format)?;
            Ok(Picture {
                image,
                view: Owned::new(&gpu, view, |d, view| unsafe {
                    d.destroy_image_view(view, None);
                }),
                finished: semaphore(&gpu)?,
            })
        });
        self.chain = Some(Chain {
            pictures: pictures.collect::<Result<_, VulkanError>>()?,
            raw,
            size,
        });
        self.outdated = false;
        Ok(true)
    }

    fn show(&mut self, frame: &Frame) -> Result<Drawn, RenderError> {
        if self.outdated && !self.renew()? {
            return Ok(Drawn::Skipped);
        }
        let Some(chain) = &self.chain else {
            return Ok(Drawn::Skipped);
        };
        // The window may have changed since, but this is what will be drawn.
        self.painter.check(frame, chain.size)?;
        let work = self.painter.frames.begin()?;
        let available = self.available[work.slot].raw;
        let start = Instant::now();
        // SAFETY: the semaphore is free, because the last work in this slot is finished.
        let next = unsafe {
            let none = vk::Fence::null();
            (self.functions).acquire_next_image(chain.raw.raw, PATIENCE_NS, available, none)
        };
        self.painter.frames.waited += start.elapsed();
        let picture = match next {
            // Even if the picture no longer fits perfectly, it has to be used now.
            Ok((picture, _)) => picture,
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                self.outdated = true;
                return Ok(Drawn::Skipped);
            }
            Err(vk::Result::TIMEOUT | vk::Result::NOT_READY) => return Ok(Drawn::Skipped),
            Err(code) => return Err(VulkanError::call("get a picture to draw to", code).into()),
        };
        let index = [picture];
        let picture = &chain.pictures[picture as usize];
        let target = Target {
            image: picture.image,
            view: picture.view.raw,
            format: self.format,
            size: chain.size,
            before: HANDED_OVER,
            then: SHOWN,
        };
        self.painter.paint(work, frame, target)?;
        let finished = picture.finished.raw;
        (self.painter.frames).submit(work, Some(available), Some(finished))?;

        let (chains, wait) = ([chain.raw.raw], [finished]);
        let info = vk::PresentInfoKHR::default()
            .wait_semaphores(&wait)
            .swapchains(&chains)
            .image_indices(&index);
        // Depending on the driver, this is where it waits for the screen.
        let start = Instant::now();
        // SAFETY: the picture was acquired from this chain, and drawing signals the semaphore.
        let shown = unsafe { (self.functions).queue_present(self.painter.gpu.queue, &info) };
        self.painter.frames.waited += start.elapsed();
        match shown {
            Ok(false) => {}
            // It still works, but would work better with new pictures. Some systems always say so,
            // which is why this only counts if the size is wrong.
            Ok(true) => {
                let abilities = self.surface.abilities(&self.painter.gpu)?;
                self.outdated |= picture_size(&abilities, self.size) != chain.size;
            }
            Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => self.outdated = true,
            Err(code) => return Err(VulkanError::call("show a picture", code).into()),
        }
        Ok(Drawn::Shown)
    }
}

impl Renderer for WindowRenderer {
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
        if self.size.contains(&0) {
            self.painter.check(frame, self.size)?;
            return Ok(Drawn::Skipped);
        }
        self.show(frame)
    }
}

impl Drop for WindowRenderer {
    fn drop(&mut self) {
        // Everything else frees itself, but not while it is in use.
        self.painter.gpu.wait_until_idle();
    }
}

fn semaphore(gpu: &Arc<Gpu>) -> Result<Owned<vk::Semaphore>, VulkanError> {
    let info = vk::SemaphoreCreateInfo::default();
    // SAFETY: `info` is complete, and `Owned` destroys what is created.
    let semaphore = unsafe { gpu.device.create_semaphore(&info, None) }
        .attempt("take turns with the window")?;
    Ok(Owned::new(gpu, semaphore, |d, semaphore| unsafe {
        d.destroy_semaphore(semaphore, None);
    }))
}

/// The size that new pictures must have. Most systems dictate it, the others leave the choice.
fn picture_size(abilities: &vk::SurfaceCapabilitiesKHR, window: [u32; 2]) -> [u32; 2] {
    let vk::Extent2D { width, height } = abilities.current_extent;
    if width != u32::MAX {
        return [width, height];
    }
    let (min, max) = (abilities.min_image_extent, abilities.max_image_extent);
    [
        window[0].clamp(min.width, max.width),
        window[1].clamp(min.height, max.height),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_system_has_the_last_word_on_the_size() {
        let mut abilities = vk::SurfaceCapabilitiesKHR::default()
            .current_extent(memory::extent([800, 600]))
            .min_image_extent(memory::extent([1, 1]))
            .max_image_extent(memory::extent([4096, 2160]));
        assert_eq!(picture_size(&abilities, [640, 480]), [800, 600]);
        abilities.current_extent = memory::extent([0, 0]);
        assert_eq!(picture_size(&abilities, [640, 480]), [0, 0]);
        // Wayland has no opinion.
        abilities.current_extent = memory::extent([u32::MAX, u32::MAX]);
        assert_eq!(picture_size(&abilities, [640, 480]), [640, 480]);
        assert_eq!(picture_size(&abilities, [5000, 0]), [4096, 1]);
    }
}
