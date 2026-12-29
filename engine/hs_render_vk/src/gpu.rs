//! The connection to the graphics driver and to one graphics card.

use std::{
    ffi::{CStr, c_char, c_void},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use ash::{ext, khr, vk};
use gpu_allocator::{
    AllocationSizes, MemoryLocation,
    vulkan::{Allocation, AllocationCreateDesc, AllocationScheme, Allocator, AllocatorCreateDesc},
};
use raw_window_handle::RawDisplayHandle;

use crate::{
    VulkanError,
    choose::{Candidate, Kind, choose},
    error::Attempt,
    window::Surface,
};

const VALIDATION: &CStr = c"VK_LAYER_KHRONOS_validation";

static LOADER: Mutex<()> = Mutex::new(());

/// Has to be held while creating or freeing an instance or a device, listing the graphics cards,
/// or looking up functions of a device.
///
/// All of these are allowed at the same time, but before version 1.4.345, the system's Vulkan
/// loader reads its lists for a lookup while another thread changes them, and crashes. Many
/// systems have such a loader.
pub(crate) fn lock_loader() -> MutexGuard<'static, ()> {
    LOADER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the validation layers complained about, up to 100 messages. Any message is a mistake in
/// this crate. Can still be read after the renderer is gone, because it may only complain then.
#[derive(Debug, Clone, Default)]
pub struct Problems(Arc<Mutex<Vec<String>>>);

impl Problems {
    pub fn list(&self) -> Vec<String> {
        (self.0.lock().unwrap_or_else(PoisonError::into_inner)).clone()
    }

    fn add(&self, message: String) {
        let mut list = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if list.len() < 100 {
            list.push(message);
        }
    }
}

/// The connection to the driver.
pub(crate) struct Instance {
    pub entry: ash::Entry,
    pub raw: ash::Instance,
    reports: Option<(ext::debug_utils::Instance, vk::DebugUtilsMessengerEXT)>,
    /// The driver holds a pointer to this until the instance is destroyed.
    pub problems: Box<Problems>,
}

impl Instance {
    /// `display` is needed to draw to windows on it.
    pub fn new(
        display: Option<RawDisplayHandle>,
        validation: bool,
    ) -> Result<Arc<Self>, VulkanError> {
        // SAFETY: runs the start code of the system's Vulkan loader, which every program that uses
        // Vulkan has to trust.
        let entry = unsafe { ash::Entry::load() }
            .map_err(|error| VulkanError::NotInstalled(error.to_string()))?;

        let mut extensions: Vec<*const c_char> = vec![];
        if let Some(display) = display {
            let needed = ash_window::enumerate_required_extensions(display)
                .map_err(|_| VulkanError::Window("unknown window system".to_owned()))?;
            extensions.extend(needed);
        }
        let mut layers = vec![];
        if validation {
            // SAFETY: no arguments, and `entry` is loaded.
            let installed = unsafe { entry.enumerate_instance_layer_properties() }
                .attempt("list its layers")?;
            if !(installed.iter()).any(|l| l.layer_name_as_c_str() == Ok(VALIDATION)) {
                return Err(VulkanError::NoValidation);
            }
            layers.push(VALIDATION.as_ptr());
            extensions.push(ext::debug_utils::NAME.as_ptr());
            extensions.push(ext::layer_settings::NAME.as_ptr());
        }

        let problems = Box::new(Problems::default());
        let mut messenger = messenger(&problems);
        // By default, the layers do not look for missing synchronization, and if they do, not at
        // what shaders read.
        let on = vk::TRUE;
        let settings = [c"validate_sync", c"syncval_shader_accesses_heuristic"].map(|name| {
            let mut setting = vk::LayerSettingEXT::default()
                .layer_name(VALIDATION)
                .setting_name(name)
                .ty(vk::LayerSettingTypeEXT::BOOL32);
            // Not with `values`, which counts bytes where Vulkan expects the number of values.
            setting.value_count = 1;
            setting.p_values = std::ptr::from_ref(&on).cast();
            setting
        });
        let mut settings = vk::LayerSettingsCreateInfoEXT::default().settings(&settings);

        let app = vk::ApplicationInfo::default()
            .application_name(c"Heartstead")
            .engine_name(c"Heartstead")
            .api_version(vk::API_VERSION_1_3);
        let mut info = vk::InstanceCreateInfo::default()
            .application_info(&app)
            .enabled_layer_names(&layers)
            .enabled_extension_names(&extensions);
        if validation {
            info = info.push_next(&mut messenger).push_next(&mut settings);
        }
        let created = {
            let _guard = lock_loader();
            // SAFETY: everything that `info` points to outlives the call, and `problems` lives as
            // long as the instance.
            unsafe { entry.create_instance(&info, None) }
        };
        let raw = created.map_err(|code| match code {
            // This is also the answer if no driver is installed.
            vk::Result::ERROR_INCOMPATIBLE_DRIVER => VulkanError::NoUsableGpu { found: vec![] },
            _ => VulkanError::call("start", code),
        })?;
        let mut instance = Self {
            entry,
            raw,
            reports: None,
            problems,
        };
        if validation {
            let reports = ext::debug_utils::Instance::new(&instance.entry, &instance.raw);
            let info = self::messenger(&instance.problems);
            // SAFETY: as above.
            let messenger = unsafe { reports.create_debug_utils_messenger(&info, None) }
                .attempt("report problems")?;
            instance.reports = Some((reports, messenger));
        }
        Ok(Arc::new(instance))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: everything made from the instance holds an `Arc` of it, so nothing is left.
        unsafe {
            if let Some((reports, messenger)) = self.reports.take() {
                reports.destroy_debug_utils_messenger(messenger, None);
            }
            let _guard = lock_loader();
            self.raw.destroy_instance(None);
        }
    }
}

fn messenger(problems: &Problems) -> vk::DebugUtilsMessengerCreateInfoEXT<'static> {
    use vk::{
        DebugUtilsMessageSeverityFlagsEXT as Severity, DebugUtilsMessageTypeFlagsEXT as Type,
    };
    vk::DebugUtilsMessengerCreateInfoEXT::default()
        .message_severity(Severity::ERROR | Severity::WARNING)
        .message_type(Type::VALIDATION | Type::PERFORMANCE)
        .pfn_user_callback(Some(report))
        .user_data(std::ptr::from_ref(problems).cast_mut().cast())
}

/// Called by the validation layers.
unsafe extern "system" fn report(
    _: vk::DebugUtilsMessageSeverityFlagsEXT,
    _: vk::DebugUtilsMessageTypeFlagsEXT,
    data: *const vk::DebugUtilsMessengerCallbackDataEXT<'_>,
    problems: *mut c_void,
) -> vk::Bool32 {
    // SAFETY: Vulkan promises a valid message for the time of the call. The other pointer is the
    // one from `messenger`, which lives as long as the instance and is only ever read.
    let (message, problems) = unsafe {
        (
            CStr::from_ptr((*data).p_message),
            &*problems.cast::<Problems>(),
        )
    };
    let message = message.to_string_lossy().into_owned();
    tracing::error!("Vulkan: {message}");
    problems.add(message);
    vk::FALSE
}

/// The graphics card in use, with its memory. Everything made from it holds an `Arc` of it.
pub(crate) struct Gpu {
    pub instance: Arc<Instance>,
    pub physical: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub family: u32,
    pub name: String,
    /// The largest width or height of a picture.
    pub max_size: u32,
    /// How many draws one command can start.
    pub max_draws: usize,
    /// Nanoseconds per step of the clock on the graphics card, and which bits of it are valid.
    pub clock: Option<(f32, u64)>,
    memory: Mutex<Option<Allocator>>,
    used: AtomicU64,
}

impl Gpu {
    pub fn new(
        instance: Arc<Instance>,
        surface: Option<&Surface>,
        wanted: Option<&str>,
    ) -> Result<Arc<Self>, VulkanError> {
        let vk = &instance.raw;
        let physical = {
            let _guard = lock_loader();
            // SAFETY: `vk` is a valid instance, here and for the calls below that only read from
            // it.
            unsafe { vk.enumerate_physical_devices() }.attempt("list the graphics cards")?
        };
        let mut candidates = vec![];
        let mut families = vec![];
        for &card in &physical {
            // SAFETY: as above.
            let (properties, features) = unsafe {
                (
                    vk.get_physical_device_properties(card),
                    vk.get_physical_device_features(card),
                )
            };
            let family = drawing_family(&instance, card, surface)?;
            candidates.push(Candidate {
                name: (properties.device_name_as_c_str())
                    .map_or("?".into(), CStr::to_string_lossy)
                    .into_owned(),
                kind: match properties.device_type {
                    vk::PhysicalDeviceType::DISCRETE_GPU => Kind::Dedicated,
                    vk::PhysicalDeviceType::INTEGRATED_GPU => Kind::Integrated,
                    vk::PhysicalDeviceType::CPU => Kind::Software,
                    _ => Kind::Virtual,
                },
                version: (
                    vk::api_version_major(properties.api_version),
                    vk::api_version_minor(properties.api_version),
                ),
                can_draw: family.is_some(),
                many_draws: features.multi_draw_indirect != 0
                    && features.draw_indirect_first_instance != 0,
            });
            families.push(family.unwrap_or_default());
        }
        let chosen = choose(&candidates, wanted)?;
        let (physical, family) = (physical[chosen], families[chosen]);
        let name = candidates.swap_remove(chosen).name;
        // SAFETY: as above.
        let (limits, family_properties) = unsafe {
            (
                vk.get_physical_device_properties(physical).limits,
                vk.get_physical_device_queue_family_properties(physical)[family as usize],
            )
        };

        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let extensions: &[*const c_char] = match surface {
            Some(_) => &[khr::swapchain::NAME.as_ptr()],
            None => &[],
        };
        // `choose` only takes cards that support these.
        let features = vk::PhysicalDeviceFeatures::default()
            .multi_draw_indirect(true)
            .draw_indirect_first_instance(true);
        // Every driver for Vulkan 1.3 must support these.
        let mut features_1_2 =
            vk::PhysicalDeviceVulkan12Features::default().timeline_semaphore(true);
        let mut features_1_3 = vk::PhysicalDeviceVulkan13Features::default()
            .dynamic_rendering(true)
            .synchronization2(true);
        let info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queues)
            .enabled_extension_names(extensions)
            .enabled_features(&features)
            .push_next(&mut features_1_2)
            .push_next(&mut features_1_3);
        let device = {
            let _guard = lock_loader();
            // SAFETY: everything that `info` points to outlives the call.
            unsafe { vk.create_device(physical, &info, None) }
                .attempt("start using the graphics card")?
        };
        // SAFETY: the device was created with one queue of this family.
        let queue = unsafe { device.get_device_queue(family, 0) };

        let mut gpu = Self {
            physical,
            queue,
            family,
            max_size: limits.max_image_dimension2_d,
            max_draws: limits.max_draw_indirect_count.max(1) as usize,
            clock: match family_properties.timestamp_valid_bits {
                0 => None,
                bits => Some((limits.timestamp_period, u64::MAX >> (64 - bits))),
            },
            memory: Mutex::new(None),
            used: AtomicU64::new(0),
            name,
            device,
            instance,
        };
        let mib = 1024 * 1024;
        let allocator = Allocator::new(&AllocatorCreateDesc {
            instance: gpu.instance.raw.clone(),
            device: gpu.device.clone(),
            physical_device: physical,
            debug_settings: Default::default(),
            buffer_device_address: false,
            allocation_sizes: AllocationSizes::new(32 * mib, 32 * mib)
                .with_max_device_memblock_size(256 * mib),
        });
        gpu.memory = Mutex::new(Some(allocator.map_err(|_| VulkanError::OutOfMemory)?));
        tracing::info!("drawing with {}", gpu.name);
        Ok(Arc::new(gpu))
    }

    pub fn allocate(
        &self,
        name: &str,
        requirements: vk::MemoryRequirements,
        location: MemoryLocation,
        linear: bool,
    ) -> Result<Allocation, VulkanError> {
        let mut memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        let allocator = memory.as_mut().ok_or(VulkanError::OutOfMemory)?;
        let allocation = allocator
            .allocate(&AllocationCreateDesc {
                name,
                requirements,
                location,
                linear,
                allocation_scheme: AllocationScheme::GpuAllocatorManaged,
            })
            .map_err(|error| {
                tracing::error!("no memory for {name}: {error}");
                VulkanError::OutOfMemory
            })?;
        self.used.fetch_add(allocation.size(), Ordering::Relaxed);
        Ok(allocation)
    }

    pub fn free(&self, allocation: Allocation) {
        self.used.fetch_sub(allocation.size(), Ordering::Relaxed);
        let mut memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(Err(error)) = memory.as_mut().map(|memory| memory.free(allocation)) {
            tracing::error!("memory was not freed: {error}");
        }
    }

    /// Bytes in use, and bytes taken from the graphics card for them and for later.
    pub fn memory(&self) -> (u64, u64) {
        let memory = self.memory.lock().unwrap_or_else(PoisonError::into_inner);
        let reserved = memory.as_ref().map_or(0, Allocator::capacity);
        (self.used.load(Ordering::Relaxed), reserved)
    }

    /// Waits until the graphics card has nothing left to do. Needed before freeing things that it
    /// may still use.
    pub fn wait_until_idle(&self) {
        // SAFETY: the renderer has exclusive access to the only queue. An error means that the
        // driver has stopped, so then nothing is in use either.
        let _ = unsafe { self.device.device_wait_idle() };
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.wait_until_idle();
        // The allocator frees its memory with the device, so it has to go first.
        let memory = self.memory.get_mut();
        drop(memory.unwrap_or_else(PoisonError::into_inner).take());
        let _guard = lock_loader();
        // SAFETY: everything made from the device holds an `Arc` of it, so nothing is left.
        unsafe { self.device.destroy_device(None) };
    }
}

/// The first family of queues that can draw, and show the result on the surface if there is one.
fn drawing_family(
    instance: &Instance,
    card: vk::PhysicalDevice,
    surface: Option<&Surface>,
) -> Result<Option<u32>, VulkanError> {
    let vk = &instance.raw;
    if surface.is_some() {
        // SAFETY: `card` belongs to this instance, here and below.
        let extensions = unsafe { vk.enumerate_device_extension_properties(card) }
            .attempt("list the abilities of the graphics card")?;
        let name = Ok(khr::swapchain::NAME);
        if !(extensions.iter()).any(|e| e.extension_name_as_c_str() == name) {
            return Ok(None);
        }
    }
    // SAFETY: as above.
    let families = unsafe { vk.get_physical_device_queue_family_properties(card) };
    for (index, family) in (0..).zip(&families) {
        let draws = family.queue_flags.contains(vk::QueueFlags::GRAPHICS);
        if draws && surface.map_or(Ok(true), |surface| surface.shows(card, index))? {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

type Destroy<T> = Box<dyn Fn(&ash::Device, T) + Send>;

/// Something that the graphics card made, together with how to destroy it.
pub(crate) struct Owned<T: Copy> {
    gpu: Arc<Gpu>,
    pub raw: T,
    destroy: Destroy<T>,
}

impl<T: Copy> Owned<T> {
    /// `destroy` must be the right function for `raw`, which must not be destroyed anywhere else.
    pub fn new(gpu: &Arc<Gpu>, raw: T, destroy: impl Fn(&ash::Device, T) + Send + 'static) -> Self {
        Self {
            gpu: gpu.clone(),
            raw,
            destroy: Box::new(destroy),
        }
    }
}

impl<T: Copy> Drop for Owned<T> {
    /// Whoever drops it makes sure that the graphics card no longer uses it.
    fn drop(&mut self) {
        (self.destroy)(&self.gpu.device, self.raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{frames::Frames, memory::Buffer};

    /// The tests for drawing only mean something if the layers would complain. Missing
    /// synchronization is what they do not look for unless told to.
    #[test]
    fn the_validation_layers_notice_missing_synchronization() {
        let gpu = Instance::new(None, true).and_then(|instance| Gpu::new(instance, None, None));
        let Ok(gpu) = gpu else {
            let needed = std::env::var_os("HEARTSTEAD_NEEDS_GPU").is_some();
            assert!(!needed, "there is no graphics card with validation layers");
            return;
        };
        let buffer = Buffer::download(&gpu, "test", 64).unwrap();
        let mut frames = Frames::new(&gpu).unwrap();
        let work = frames.begin().unwrap();
        // SAFETY: the commands are being prepared, and the buffer has 64 bytes.
        unsafe {
            (gpu.device).cmd_fill_buffer(work.commands, buffer.raw, 0, 64, 1);
            (gpu.device).cmd_fill_buffer(work.commands, buffer.raw, 0, 64, 2);
        }
        frames.submit(work, None, None).unwrap();
        frames.finish().unwrap();
        let problems = gpu.instance.problems.list();
        assert!(
            problems.iter().any(|p| p.contains("WRITE_AFTER_WRITE")),
            "{problems:?}"
        );
    }
}
