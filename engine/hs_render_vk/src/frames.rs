//! Work for the graphics card, at most two pieces at a time.
//!
//! Each piece has a number, starting at 1. A counter on the graphics card shows the number of the
//! last finished one. Whatever a piece may still use is kept until the counter has reached it.

use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use ash::vk;

use crate::{
    VulkanError,
    error::Attempt,
    gpu::{Gpu, Owned},
};

/// How many pieces of work may be unfinished at the same time.
pub(crate) const IN_PROGRESS: usize = 2;

/// If a single frame takes longer than this, the driver has stopped working.
const PATIENCE: Duration = Duration::from_secs(10);

/// What one piece of work needs for itself. Used again as soon as the piece is finished.
struct Slot {
    pool: Owned<vk::CommandPool>,
    commands: vk::CommandBuffer,
    /// Two points in time: before and after drawing.
    times: Owned<vk::QueryPool>,
    measured: bool,
}

/// A piece of work that is being prepared.
#[derive(Clone, Copy)]
pub(crate) struct Work {
    /// Which of the two slots it uses.
    pub slot: usize,
    pub commands: vk::CommandBuffer,
}

pub(crate) struct Frames {
    gpu: Arc<Gpu>,
    /// The counter on the graphics card.
    finished: Owned<vk::Semaphore>,
    /// The number of the last piece that was handed over.
    submitted: u64,
    slots: Vec<Slot>,
    /// Things to drop once the piece with that number is finished, lowest number first.
    retired: VecDeque<(u64, Box<dyn Send>)>,
    pub gpu_time: Option<Duration>,
    /// Time spent waiting since the last `begin`, including that one.
    pub waited: Duration,
}

impl Frames {
    pub fn new(gpu: &Arc<Gpu>) -> Result<Self, VulkanError> {
        let device = &gpu.device;
        let slots = (0..IN_PROGRESS)
            .map(|_| {
                let pool = vk::CommandPoolCreateInfo::default()
                    .flags(vk::CommandPoolCreateFlags::TRANSIENT)
                    .queue_family_index(gpu.family);
                let times = vk::QueryPoolCreateInfo::default()
                    .query_type(vk::QueryType::TIMESTAMP)
                    .query_count(2);
                // SAFETY: all descriptions are complete, and `Owned` destroys what is created. The
                // command buffer belongs to the pool and goes away with it.
                unsafe {
                    let pool = (device.create_command_pool(&pool, None))
                        .attempt("prepare its commands")?;
                    let pool = Owned::new(gpu, pool, |d, pool| {
                        d.destroy_command_pool(pool, None);
                    });
                    let times = (device.create_query_pool(&times, None))
                        .attempt("prepare its measurements")?;
                    let times = Owned::new(gpu, times, |d, pool| {
                        d.destroy_query_pool(pool, None);
                    });
                    let commands = vk::CommandBufferAllocateInfo::default()
                        .command_pool(pool.raw)
                        .command_buffer_count(1);
                    let commands = (device.allocate_command_buffers(&commands))
                        .attempt("prepare its commands")?[0];
                    Ok(Slot {
                        pool,
                        commands,
                        times,
                        measured: false,
                    })
                }
            })
            .collect::<Result<_, VulkanError>>()?;
        let mut counter = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let info = vk::SemaphoreCreateInfo::default().push_next(&mut counter);
        // SAFETY: as above.
        let finished = unsafe { device.create_semaphore(&info, None) }.attempt("count its work")?;
        Ok(Self {
            gpu: gpu.clone(),
            finished: Owned::new(gpu, finished, |d, s| unsafe {
                d.destroy_semaphore(s, None)
            }),
            submitted: 0,
            slots,
            retired: VecDeque::new(),
            gpu_time: None,
            waited: Duration::ZERO,
        })
    }

    /// Waits until fewer than two pieces of work are unfinished, and starts the next one. It can
    /// be abandoned by not handing it over.
    pub fn begin(&mut self) -> Result<Work, VulkanError> {
        let next = self.submitted + 1;
        let start = Instant::now();
        self.wait_for(next.saturating_sub(IN_PROGRESS as u64))?;
        self.waited = start.elapsed();

        let index = (next % IN_PROGRESS as u64) as usize;
        self.read_times(index);
        let slot = &mut self.slots[index];
        let device = &self.gpu.device;
        let once = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: the last piece of work in this slot is finished, so its commands can go.
        unsafe {
            (device.reset_command_pool(slot.pool.raw, vk::CommandPoolResetFlags::empty()))
                .attempt("prepare its commands")?;
            (device.begin_command_buffer(slot.commands, &once)).attempt("prepare its commands")?;
        }
        Ok(Work {
            slot: index,
            commands: slot.commands,
        })
    }

    /// Hands over a piece of work. It starts after `wait`, and `signal` tells others that it is
    /// finished.
    pub fn submit(
        &mut self,
        work: Work,
        wait: Option<vk::Semaphore>,
        signal: Option<vk::Semaphore>,
    ) -> Result<(), VulkanError> {
        let device = &self.gpu.device;
        let commands = [vk::CommandBufferSubmitInfo::default().command_buffer(work.commands)];
        // Until then, only drawing has to wait. Everything before it can already start.
        let wait = wait.map(|semaphore| {
            vk::SemaphoreSubmitInfo::default()
                .semaphore(semaphore)
                .stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
        });
        let mut signals = vec![
            vk::SemaphoreSubmitInfo::default()
                .semaphore(self.finished.raw)
                .value(self.submitted + 1)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS),
        ];
        signals.extend(signal.map(|semaphore| {
            vk::SemaphoreSubmitInfo::default()
                .semaphore(semaphore)
                .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        }));
        let info = vk::SubmitInfo2::default()
            .wait_semaphore_infos(wait.as_slice())
            .command_buffer_infos(&commands)
            .signal_semaphore_infos(&signals);
        // SAFETY: the commands were started by `begin`, and everything that they use is kept until
        // the counter reaches this piece of work.
        unsafe {
            (device.end_command_buffer(work.commands)).attempt("accept its commands")?;
            (device.queue_submit2(self.gpu.queue, &[info], vk::Fence::null()))
                .attempt("accept its work")?;
        }
        self.submitted += 1;
        Ok(())
    }

    /// Waits until everything that was handed over is finished.
    pub fn finish(&mut self) -> Result<(), VulkanError> {
        self.wait_for(self.submitted)
    }

    /// Keeps something until all work that was handed over so far is finished, and also the piece
    /// that is being prepared.
    pub fn retire(&mut self, thing: impl Send + 'static) {
        let last_use = self.submitted + 1;
        self.retired.push_back((last_use, Box::new(thing)));
    }

    /// Adds the first (0) or second (1) point in time to a piece of work.
    pub fn note_time(&mut self, work: Work, point: u32) {
        if self.gpu.clock.is_none() {
            return;
        }
        let slot = &mut self.slots[work.slot];
        slot.measured = true;
        let (device, times) = (&self.gpu.device, slot.times.raw);
        // SAFETY: the commands are being prepared, outside of drawing. Both points are reset
        // before the first one is used.
        unsafe {
            if point == 0 {
                device.cmd_reset_query_pool(work.commands, times, 0, 2);
            }
            let after = vk::PipelineStageFlags2::ALL_COMMANDS;
            device.cmd_write_timestamp2(work.commands, after, times, point);
        }
    }

    /// Reads how long the last piece of work in a slot took to draw.
    fn read_times(&mut self, slot: usize) {
        let slot = &mut self.slots[slot];
        let measured = std::mem::take(&mut slot.measured);
        let Some((step, valid)) = self.gpu.clock.filter(|_| measured) else {
            return;
        };
        let mut times = [0u64; 2];
        // SAFETY: the piece of work is finished, so both times are there.
        let result = unsafe {
            let flags = vk::QueryResultFlags::TYPE_64;
            (self.gpu.device).get_query_pool_results(slot.times.raw, 0, &mut times, flags)
        };
        if result.is_ok() {
            let steps = times[1].wrapping_sub(times[0]) & valid;
            self.gpu_time = Some(Duration::from_nanos(
                (steps as f64 * f64::from(step)) as u64,
            ));
        }
    }

    fn wait_for(&mut self, number: u64) -> Result<(), VulkanError> {
        let (semaphores, values) = ([self.finished.raw], [number]);
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        // SAFETY: the counter exists.
        let result = unsafe {
            let patience = PATIENCE.as_nanos() as u64;
            self.gpu.device.wait_semaphores(&info, patience)
        };
        if result == Err(vk::Result::TIMEOUT) {
            return Err(VulkanError::DeviceLost);
        }
        result.attempt("finish its work")?;
        while (self.retired.front()).is_some_and(|(last_use, _)| *last_use <= number) {
            self.retired.pop_front();
        }
        Ok(())
    }
}
