//! Meshes in graphics memory, and how they get there and into the picture.
//!
//! The checker decides where each mesh goes. It gives room away as soon as a mesh is removed, even
//! if frames that show the mesh are still being drawn. That is fine, because the copy that
//! overwrites it waits until everything handed over before has read its data.

use std::{collections::BTreeMap, sync::Arc};

use ash::vk;
use hs_render::{Color, Frame, MISSING, Mesh, MeshDraw, MeshId, Place, limits};

use crate::{
    VulkanError,
    frames::{Frames, IN_PROGRESS, Work},
    gpu::{Gpu, Owned},
    memory::Buffer,
    painter::{pool, set},
    pipeline::Pipelines,
};

const QUAD: usize = size_of::<hs_render::Quad>();
/// How much is copied with one piece of work. Enough for the largest mesh.
const COPY_SIZE: usize = 8 << 20;
const _: () = assert!(limits::MESH_QUADS * QUAD <= COPY_SIZE);

/// The part of a pixel by which every rectangle reaches over its edges. The graphics card rounds
/// corners to 1/256 of a pixel, but less than 1/8 still left single holes in tests.
const ENLARGE: f32 = 0.125;

/// Where a draw is, as the shader gets it.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(crate) struct DrawData {
    origin: [i32; 3],
    side: u32,
}

/// The same as `VkDrawIndexedIndirectCommand`.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Command {
    index_count: u32,
    instance_count: u32,
    first_index: u32,
    /// Added to every index.
    vertex_offset: i32,
    first_instance: u32,
}
const COMMAND: usize = size_of::<Command>();

/// What the vertex shader gets for all draws together.
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub(crate) struct View {
    matrix: [f32; 16],
    offset: [f32; 3],
    enlarge: f32,
}

// Where each kind of data starts in the buffer that every frame fills.
const DRAWS_AT: usize = 0;
const COMMANDS_AT: usize = DRAWS_AT + limits::MESH_DRAWS * size_of::<DrawData>();
const DATA_SIZE: usize = COMMANDS_AT + limits::MESH_DRAWS * COMMAND;

/// What one piece of work writes.
struct Slot {
    /// Quads on their way to a block.
    copies: Buffer,
    data: Buffer,
    set: vk::DescriptorSet,
}

/// One block of graphics memory for quads.
struct Block {
    quads: Buffer,
    set: vk::DescriptorSet,
}

pub(crate) struct Meshes {
    slots: Vec<Slot>,
    _slot_pool: Owned<vk::DescriptorPool>,
    /// Created when they are needed.
    blocks: [Option<Block>; limits::MESH_BLOCKS],
    block_pool: Owned<vk::DescriptorPool>,
    /// Which corners belong to each triangle. The same for every draw.
    indices: Buffer,
    colors: Buffer,
    /// Not copied yet. Two copies that wait together never go to the same place.
    waiting: BTreeMap<MeshId, (Place, Arc<Mesh>)>,
    waiting_bytes: usize,
    new_indices: Option<Vec<u16>>,
    new_colors: Option<Vec<[u8; 4]>>,
}

impl Meshes {
    pub fn new(gpu: &Arc<Gpu>, pipelines: &Pipelines) -> Result<Self, VulkanError> {
        let kind = vk::DescriptorType::STORAGE_BUFFER;
        let copied = vk::BufferUsageFlags::TRANSFER_DST;
        let storage = vk::BufferUsageFlags::STORAGE_BUFFER;
        let colors = limits::MATERIALS * 4;
        let colors = Buffer::keep(gpu, "colours of materials", colors, storage | copied)?;
        let indices: Vec<_> = (0..limits::DRAW_QUADS)
            .flat_map(|quad| [0, 1, 2, 0, 2, 3].map(|corner| (quad * 4 + corner) as u16))
            .collect();
        let size = size_of_val(indices.as_slice());
        let usage = vk::BufferUsageFlags::INDEX_BUFFER | copied;

        let slot_pool = pool(gpu, IN_PROGRESS as u32, &[(kind, 2 * IN_PROGRESS as u32)])?;
        let slots = (0..IN_PROGRESS).map(|_| {
            let usage = storage | vk::BufferUsageFlags::INDIRECT_BUFFER;
            let data = Buffer::upload(gpu, "mesh draws", DATA_SIZE, usage)?;
            let usage = vk::BufferUsageFlags::TRANSFER_SRC;
            let copies = Buffer::upload(gpu, "mesh copies", COPY_SIZE, usage)?;
            let set = set(gpu, slot_pool.raw, pipelines.mesh_data.raw)?;
            let draws = (DRAWS_AT, COMMANDS_AT - DRAWS_AT);
            show_to_shader(gpu, set, 0, &data, draws);
            show_to_shader(gpu, set, 1, &colors, (0, limits::MATERIALS * 4));
            Ok(Slot { copies, data, set })
        });
        let blocks = limits::MESH_BLOCKS as u32;
        Ok(Self {
            slots: slots.collect::<Result<_, VulkanError>>()?,
            _slot_pool: slot_pool,
            blocks: [const { None }; limits::MESH_BLOCKS],
            block_pool: pool(gpu, blocks, &[(kind, blocks)])?,
            indices: Buffer::keep(gpu, "mesh indices", size, usage)?,
            colors,
            waiting: BTreeMap::new(),
            waiting_bytes: 0,
            new_indices: Some(indices),
            new_colors: Some(colors_of(&[])),
        })
    }

    pub fn add(&mut self, id: MeshId, place: Place, mesh: &Arc<Mesh>) {
        if place.count > 0 {
            self.waiting_bytes += mesh.bytes();
            self.waiting.insert(id, (place, mesh.clone()));
        }
    }

    /// Another mesh may take its place from now on.
    pub fn remove(&mut self, id: MeshId) {
        if let Some((_, mesh)) = self.waiting.remove(&id) {
            self.waiting_bytes -= mesh.bytes();
        }
    }

    pub fn set_colors(&mut self, colors: &[Color]) {
        self.new_colors = Some(colors_of(colors));
    }

    /// Whether there is more to copy than the next frame can take along.
    pub fn has_too_much_waiting(&self) -> bool {
        self.waiting_bytes > COPY_SIZE
    }

    /// Copies as much as possible of what is waiting. Work that is handed over later can use it.
    pub fn copy(
        &mut self,
        gpu: &Arc<Gpu>,
        pipelines: &Pipelines,
        frames: &mut Frames,
        work: Work,
    ) -> Result<(), VulkanError> {
        let mut uploads = vec![];
        let new = [
            (
                self.new_indices.as_deref().map(bytemuck::cast_slice),
                &self.indices,
            ),
            (
                self.new_colors.as_deref().map(bytemuck::cast_slice),
                &self.colors,
            ),
        ];
        for (bytes, target) in new {
            let Some(bytes): Option<&[u8]> = bytes else {
                continue;
            };
            let usage = vk::BufferUsageFlags::TRANSFER_SRC;
            let mut upload = Buffer::upload(gpu, "mesh setup", bytes.len(), usage)?;
            upload.bytes_mut()[..bytes.len()].copy_from_slice(bytes);
            let region = vk::BufferCopy::default().size(bytes.len() as u64);
            uploads.push((upload, target.raw, region));
        }

        let slot = &mut self.slots[work.slot];
        let staging = slot.copies.bytes_mut();
        let mut regions = [const { vec![] }; limits::MESH_BLOCKS];
        let mut used = 0;
        while let Some(next) = self.waiting.first_entry()
            && used + next.get().1.bytes() <= COPY_SIZE
        {
            let (place, mesh) = next.remove();
            let bytes = bytemuck::cast_slice(mesh.quads());
            staging[used..][..bytes.len()].copy_from_slice(bytes);
            let region = vk::BufferCopy::default()
                .src_offset(used as u64)
                .dst_offset((place.start as usize * QUAD) as u64)
                .size(bytes.len() as u64);
            regions[place.block as usize].push(region);
            used += bytes.len();
        }
        self.waiting_bytes -= used;
        if used == 0 && uploads.is_empty() {
            return Ok(());
        }

        // Earlier frames may still read what is there now, and earlier copies may still write it.
        let readers = vk::PipelineStageFlags2::VERTEX_SHADER | vk::PipelineStageFlags2::INDEX_INPUT;
        let reads = vk::AccessFlags2::SHADER_STORAGE_READ | vk::AccessFlags2::INDEX_READ;
        let copy = vk::PipelineStageFlags2::COPY;
        let write = vk::AccessFlags2::TRANSFER_WRITE;
        let before = [vk::MemoryBarrier2::default()
            .src_stage_mask(readers | copy)
            .src_access_mask(write)
            .dst_stage_mask(copy)
            .dst_access_mask(write)];
        let after = [vk::MemoryBarrier2::default()
            .src_stage_mask(copy)
            .src_access_mask(write)
            .dst_stage_mask(readers)
            .dst_access_mask(reads)];
        for (block, regions) in self.blocks.iter_mut().zip(&regions) {
            if block.is_none() && !regions.is_empty() {
                let size = limits::MESH_BLOCK_QUADS * QUAD;
                let usage =
                    vk::BufferUsageFlags::STORAGE_BUFFER | vk::BufferUsageFlags::TRANSFER_DST;
                let quads = Buffer::keep(gpu, "meshes", size, usage)?;
                let set = set(gpu, self.block_pool.raw, pipelines.mesh_block.raw)?;
                show_to_shader(gpu, set, 0, &quads, (0, size));
                *block = Some(Block { quads, set });
            }
        }
        // SAFETY: the commands are being prepared, outside of drawing. The checker made sure that
        // every place lies inside its block and belongs to one mesh only. All buffers are kept
        // until the copies are done.
        unsafe {
            let (device, commands) = (&gpu.device, work.commands);
            let info = vk::DependencyInfo::default().memory_barriers(&before);
            device.cmd_pipeline_barrier2(commands, &info);
            for (upload, target, region) in &uploads {
                device.cmd_copy_buffer(commands, upload.raw, *target, &[*region]);
            }
            for (block, regions) in self.blocks.iter().zip(&regions) {
                if let Some(block) = block
                    && !regions.is_empty()
                {
                    device.cmd_copy_buffer(commands, slot.copies.raw, block.quads.raw, regions);
                }
            }
            let info = vk::DependencyInfo::default().memory_barriers(&after);
            device.cmd_pipeline_barrier2(commands, &info);
        }
        for (upload, ..) in uploads {
            frames.retire(upload);
        }
        (self.new_indices, self.new_colors) = (None, None);
        Ok(())
    }

    /// Writes the draws of a checked frame into the buffer of its slot, which no unfinished work
    /// uses.
    pub fn fill(&mut self, work: Work, draws: &[MeshDraw]) {
        let bytes = self.slots[work.slot].data.bytes_mut();
        let (data, commands) = bytes.split_at_mut(COMMANDS_AT);
        let data = data.as_chunks_mut::<{ size_of::<DrawData>() }>().0;
        let commands = commands.as_chunks_mut::<COMMAND>().0;
        for (index, draw) in draws.iter().enumerate() {
            data[index] = bytemuck::cast(DrawData {
                origin: draw.origin,
                side: draw.face as u32,
            });
            commands[index] = bytemuck::cast(Command {
                index_count: draw.quads.len() as u32 * 6,
                instance_count: 1,
                first_index: 0,
                vertex_offset: (draw.quads.start * 4).cast_signed(),
                first_instance: index as u32,
            });
        }
    }

    /// Draws what `fill` has written.
    ///
    /// # Safety
    /// The commands must be in preparation and drawing into a picture of the given height. `draws`
    /// must be the same as for `fill`, from the checker that knows the same meshes, and everything
    /// must have been copied.
    pub unsafe fn draw(
        &self,
        gpu: &Gpu,
        pipelines: &Pipelines,
        work: Work,
        frame: &Frame,
        matrix: glam::Mat4,
        (draws, height): (&[MeshDraw], u32),
    ) {
        if draws.is_empty() {
            return;
        }
        let (device, commands) = (&gpu.device, work.commands);
        let slot = &self.slots[work.slot];
        let layout = pipelines.mesh_layout.raw;
        let graphics = vk::PipelineBindPoint::GRAPHICS;
        let pixel = 2.0 * (frame.camera.fov / 2.0).tan() / height as f32;
        let view = View {
            matrix: matrix.to_cols_array(),
            offset: frame.camera.at.offset.to_array(),
            enlarge: ENLARGE * pixel,
        };
        // SAFETY: mostly promised by the caller. The layout has room for exactly one `View`, and
        // every index lies inside the block that its draw belongs to.
        unsafe {
            let stage = vk::ShaderStageFlags::VERTEX;
            device.cmd_bind_pipeline(commands, graphics, pipelines.meshes.raw);
            device.cmd_push_constants(commands, layout, stage, 0, bytemuck::bytes_of(&view));
            device.cmd_bind_descriptor_sets(commands, graphics, layout, 0, &[slot.set], &[]);
            let kind = vk::IndexType::UINT16;
            device.cmd_bind_index_buffer(commands, self.indices.raw, 0, kind);
            let mut first = 0;
            for draws in draws.chunk_by(|a, b| a.block == b.block) {
                // Something was copied into it, so this one exists.
                if let Some(block) = &self.blocks[draws[0].block as usize] {
                    let sets = [block.set];
                    device.cmd_bind_descriptor_sets(commands, graphics, layout, 1, &sets, &[]);
                    for part in draws.chunks(gpu.max_draws) {
                        let at = (COMMANDS_AT + first * COMMAND) as u64;
                        let (count, step) = (part.len() as u32, COMMAND as u32);
                        device.cmd_draw_indexed_indirect(commands, slot.data.raw, at, count, step);
                        first += part.len();
                    }
                }
            }
        }
    }
}

/// One colour for every possible material.
fn colors_of(colors: &[Color]) -> Vec<[u8; 4]> {
    let missing = std::iter::repeat(&MISSING);
    (colors.iter().chain(missing))
        .take(limits::MATERIALS)
        .map(|&Color([r, g, b])| [r, g, b, 255])
        .collect()
}

/// Connects a part of a buffer to one number of a new set.
fn show_to_shader(
    gpu: &Gpu,
    set: vk::DescriptorSet,
    number: u32,
    buffer: &Buffer,
    (start, size): (usize, usize),
) {
    let info = [vk::DescriptorBufferInfo::default()
        .buffer(buffer.raw)
        .offset(start as u64)
        .range(size as u64)];
    let write = vk::WriteDescriptorSet::default()
        .dst_set(set)
        .dst_binding(number)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .buffer_info(&info);
    // SAFETY: the set is new, so nothing uses it yet, and the buffer lives as long.
    unsafe { gpu.device.update_descriptor_sets(&[write], &[]) };
}

#[cfg(test)]
mod tests {
    use ash::vk;

    use super::*;

    #[test]
    fn a_command_is_what_vulkan_expects() {
        let command = Command {
            index_count: 1,
            instance_count: 2,
            first_index: 3,
            vertex_offset: -4,
            first_instance: 5,
        };
        // SAFETY: both are plain numbers without gaps.
        let vulkan: vk::DrawIndexedIndirectCommand = unsafe { std::mem::transmute(command) };
        let found = (
            vulkan.index_count,
            vulkan.instance_count,
            vulkan.first_index,
        );
        assert_eq!(found, (1, 2, 3));
        assert_eq!((vulkan.vertex_offset, vulkan.first_instance), (-4, 5));
    }
}
