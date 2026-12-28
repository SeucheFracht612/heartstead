//! How the graphics card turns each kind of data into pixels.

use std::sync::Arc;

use ash::vk;

use crate::{
    VulkanError,
    error::Attempt,
    gpu::{Gpu, Owned},
    memory::DEPTH,
    meshes::View,
    shader,
};

pub(crate) struct Pipelines {
    pub boxes: Owned<vk::Pipeline>,
    pub lines: Owned<vk::Pipeline>,
    pub meshes: Owned<vk::Pipeline>,
    pub overlay: Owned<vk::Pipeline>,
    /// For everything but meshes.
    pub layout: Owned<vk::PipelineLayout>,
    pub mesh_layout: Owned<vk::PipelineLayout>,
    /// The boxes, lines, and overlay vertices of one frame.
    pub data: Owned<vk::DescriptorSetLayout>,
    /// One image of the overlay.
    pub image: Owned<vk::DescriptorSetLayout>,
    /// The draws of one frame, and the colours of the materials.
    pub mesh_data: Owned<vk::DescriptorSetLayout>,
    /// One block of quads.
    pub mesh_block: Owned<vk::DescriptorSetLayout>,
    _sampler: Owned<vk::Sampler>,
}

/// The matrix that every vertex shader gets.
pub(crate) const MATRIX_SIZE: u32 = 64;

impl Pipelines {
    /// `format` is the format of the pictures to draw.
    pub fn new(gpu: &Arc<Gpu>, format: vk::Format) -> Result<Self, VulkanError> {
        let sampler = sampler(gpu)?;
        let slot = |number, kind, stage| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(number)
                .descriptor_type(kind)
                .descriptor_count(1)
                .stage_flags(stage)
        };
        let buffer = |number| {
            let kind = vk::DescriptorType::STORAGE_BUFFER;
            slot(number, kind, vk::ShaderStageFlags::VERTEX)
        };
        let data = set_layout(gpu, &[buffer(0), buffer(1), buffer(2)])?;
        let samplers = [sampler.raw];
        let fragment = vk::ShaderStageFlags::FRAGMENT;
        let image = set_layout(
            gpu,
            &[
                slot(0, vk::DescriptorType::SAMPLED_IMAGE, fragment),
                slot(1, vk::DescriptorType::SAMPLER, fragment).immutable_samplers(&samplers),
            ],
        )?;

        let mesh_data = set_layout(gpu, &[buffer(0), buffer(1)])?;
        let mesh_block = set_layout(gpu, &[buffer(0)])?;
        let layout = pipeline_layout(gpu, &[data.raw, image.raw], MATRIX_SIZE)?;
        let view = size_of::<View>() as u32;
        let mesh_layout = pipeline_layout(gpu, &[mesh_data.raw, mesh_block.raw], view)?;

        let build = |shader, kind| pipeline(gpu, layout.raw, format, shader, kind);
        Ok(Self {
            boxes: build(shader::BOXES, Kind::Solid)?,
            lines: build(shader::LINES, Kind::Lines)?,
            meshes: pipeline(gpu, mesh_layout.raw, format, shader::MESHES, Kind::Solid)?,
            overlay: build(shader::OVERLAY, Kind::Flat)?,
            layout,
            mesh_layout,
            data,
            image,
            mesh_data,
            mesh_block,
            _sampler: sampler,
        })
    }
}

fn sampler(gpu: &Arc<Gpu>) -> Result<Owned<vk::Sampler>, VulkanError> {
    let edge = vk::SamplerAddressMode::CLAMP_TO_EDGE;
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(vk::Filter::LINEAR)
        .min_filter(vk::Filter::LINEAR)
        .address_mode_u(edge)
        .address_mode_v(edge)
        .address_mode_w(edge);
    // SAFETY: `info` is complete, and `Owned` destroys what is created.
    let sampler = unsafe { gpu.device.create_sampler(&info, None) }.attempt("read images")?;
    Ok(Owned::new(gpu, sampler, |d, sampler| unsafe {
        d.destroy_sampler(sampler, None);
    }))
}

fn set_layout(
    gpu: &Arc<Gpu>,
    bindings: &[vk::DescriptorSetLayoutBinding<'_>],
) -> Result<Owned<vk::DescriptorSetLayout>, VulkanError> {
    let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings);
    // SAFETY: `info` is complete, and `Owned` destroys what is created.
    let layout = unsafe { gpu.device.create_descriptor_set_layout(&info, None) }
        .attempt("prepare its shaders")?;
    Ok(Owned::new(gpu, layout, |d, layout| unsafe {
        d.destroy_descriptor_set_layout(layout, None);
    }))
}

/// `constants` is the size of the data that every vertex shader gets directly.
fn pipeline_layout(
    gpu: &Arc<Gpu>,
    sets: &[vk::DescriptorSetLayout],
    constants: u32,
) -> Result<Owned<vk::PipelineLayout>, VulkanError> {
    let constants = [vk::PushConstantRange::default()
        .stage_flags(vk::ShaderStageFlags::VERTEX)
        .size(constants)];
    let info = vk::PipelineLayoutCreateInfo::default()
        .set_layouts(sets)
        .push_constant_ranges(&constants);
    // SAFETY: `info` is complete, and `Owned` destroys what is created.
    let layout =
        unsafe { gpu.device.create_pipeline_layout(&info, None) }.attempt("prepare its shaders")?;
    Ok(Owned::new(gpu, layout, |d, layout| unsafe {
        d.destroy_pipeline_layout(layout, None);
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Triangles that hide each other, seen from the front only.
    Solid,
    /// Lines that boxes can hide.
    Lines,
    /// Triangles on top of everything, partly transparent.
    Flat,
}

fn pipeline(
    gpu: &Arc<Gpu>,
    layout: vk::PipelineLayout,
    format: vk::Format,
    source: (&str, &str),
    kind: Kind,
) -> Result<Owned<vk::Pipeline>, VulkanError> {
    let code = shader::compile(source)?;
    let info = vk::ShaderModuleCreateInfo::default().code(&code);
    // SAFETY: `naga` checked the code, and `Owned` destroys the module at the end of the function,
    // when the pipeline no longer needs it.
    let module =
        unsafe { gpu.device.create_shader_module(&info, None) }.attempt("accept a shader")?;
    let module = Owned::new(gpu, module, |d, module| unsafe {
        d.destroy_shader_module(module, None);
    });
    let stage = |stage, name| {
        vk::PipelineShaderStageCreateInfo::default()
            .stage(stage)
            .module(module.raw)
            .name(name)
    };
    let stages = [
        stage(vk::ShaderStageFlags::VERTEX, c"vertex"),
        stage(vk::ShaderStageFlags::FRAGMENT, c"fragment"),
    ];

    // The shaders read their data from buffers themselves.
    let input = vk::PipelineVertexInputStateCreateInfo::default();
    let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(match kind {
        Kind::Lines => vk::PrimitiveTopology::LINE_LIST,
        Kind::Solid | Kind::Flat => vk::PrimitiveTopology::TRIANGLE_LIST,
    });
    let viewport = vk::PipelineViewportStateCreateInfo::default()
        .viewport_count(1)
        .scissor_count(1);
    let raster = vk::PipelineRasterizationStateCreateInfo::default()
        .cull_mode(match kind {
            Kind::Solid => vk::CullModeFlags::BACK,
            Kind::Lines | Kind::Flat => vk::CullModeFlags::NONE,
        })
        .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
        .line_width(1.0);
    let samples = vk::PipelineMultisampleStateCreateInfo::default()
        .rasterization_samples(vk::SampleCountFlags::TYPE_1);
    // Depth falls with distance, so whatever is nearer has the greater depth.
    let depth = vk::PipelineDepthStencilStateCreateInfo::default()
        .depth_test_enable(kind != Kind::Flat)
        .depth_write_enable(kind != Kind::Flat)
        .depth_compare_op(vk::CompareOp::GREATER);
    let behind = vk::BlendFactor::ONE_MINUS_SRC_ALPHA;
    let blend = [vk::PipelineColorBlendAttachmentState::default()
        .blend_enable(kind == Kind::Flat)
        .src_color_blend_factor(vk::BlendFactor::ONE)
        .dst_color_blend_factor(behind)
        .src_alpha_blend_factor(vk::BlendFactor::ONE)
        .dst_alpha_blend_factor(behind)
        .color_write_mask(vk::ColorComponentFlags::RGBA)];
    let blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend);
    let changing = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    let changing = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&changing);
    let formats = [format];
    let mut targets = vk::PipelineRenderingCreateInfo::default()
        .color_attachment_formats(&formats)
        .depth_attachment_format(DEPTH);
    let info = vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&input)
        .input_assembly_state(&assembly)
        .viewport_state(&viewport)
        .rasterization_state(&raster)
        .multisample_state(&samples)
        .depth_stencil_state(&depth)
        .color_blend_state(&blend)
        .dynamic_state(&changing)
        .layout(layout)
        .push_next(&mut targets);
    // SAFETY: `info` is complete, and `Owned` destroys what is created.
    let pipelines = unsafe {
        let cache = vk::PipelineCache::null();
        (gpu.device).create_graphics_pipelines(cache, &[info], None)
    };
    let pipeline = pipelines
        .map_err(|(_, code)| code)
        .attempt("prepare a shader")?[0];
    Ok(Owned::new(gpu, pipeline, |d, pipeline| unsafe {
        d.destroy_pipeline(pipeline, None);
    }))
}
