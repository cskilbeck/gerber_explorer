use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use gerber_geom::{
    DrawBatch, DrawBatchKind, LayerGeometry, VertexArcLens, VertexColor, VertexEntity, VertexSolid,
    entity_flags,
};
use wgpu::util::DeviceExt;

use crate::overlay::{OverlayDrawList, OverlayPrimitive};
use crate::pcb3d::{
    BakeLayerRef, Frame3dRenderPlan, PackUniforms, Pcb3dGpuState, Pcb3dUniforms,
    board_ortho_matrix, mat4_translate_scale,
};
use crate::pcb3d_model::{Frame3dModelPlan, Pcb3dModelGpuState};
use crate::resources::{LayerBindGroupLayouts, LayerGpuResources};

pub const RT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const STENCIL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;

const UNIFORM_SLOT_SIZE: u64 = 512;
const SLOTS_PER_CHUNK: usize = 1024;
const UNIFORM_CHUNK_BYTES: u64 = UNIFORM_SLOT_SIZE * SLOTS_PER_CHUNK as u64;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SolidUniforms {
    transform: [[f32; 4]; 4],
    uniform_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ColorUniforms {
    transform: [[f32; 4]; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LayerUniforms {
    transform: [[f32; 4]; 4],
    draw_flags: u32,
    red_flags: u32,
    green_flags: u32,
    blue_flags: u32,
    value: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SdfUniforms {
    transform: [[f32; 4]; 4],
    world_pad: f32,
    first_instance: u32,
    draw_flags: u32,
    invert_layer: u32,
    red_flag: u32,
    green_flag: u32,
    blue_flag: u32,
    _pad0: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SdfOutlineUniforms {
    transform: [[f32; 4]; 4],
    ppwu: f32,
    thickness_px: f32,
    first_instance: u32,
    wireframe_mode: u32,
    red_flag: u32,
    green_flag: u32,
    blue_flag: u32,
    _pad0: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct StencilArcUniforms {
    transform: [[f32; 4]; 4],
    draw_flags: u32,
    _pad: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Line2Uniforms {
    transform: [[f32; 4]; 4],
    viewport_size: [f32; 2],
    thickness: f32,
    red_flag: u32,
    green_flag: u32,
    blue_flag: u32,
    _pad0: u32,
    _pad1: u32,
    red_color: [f32; 4],
    green_color: [f32; 4],
    blue_color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlitUniforms {
    c0: [f32; 4],
    c1: [f32; 4],
    c2: [f32; 4],
}

struct UniformChunk {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

struct UniformArena {
    layout: wgpu::BindGroupLayout,
    chunks: Vec<UniformChunk>,
    cursor: usize,
}

impl UniformArena {
    fn new(device: &wgpu::Device) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gerber_dynamic_uniform_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(UNIFORM_SLOT_SIZE),
                },
                count: None,
            }],
        });
        Self {
            layout,
            chunks: Vec::new(),
            cursor: 0,
        }
    }

    fn reset(&mut self) {
        self.cursor = 0;
    }

    fn write<T: Pod>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        value: &T,
    ) -> (usize, u32) {
        let bytes = bytemuck::bytes_of(value);
        debug_assert!(bytes.len() as u64 <= UNIFORM_SLOT_SIZE);
        let chunk_idx = self.cursor / SLOTS_PER_CHUNK;
        let slot_idx = self.cursor % SLOTS_PER_CHUNK;
        self.cursor += 1;

        while self.chunks.len() <= chunk_idx {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gerber_uniform_chunk"),
                size: UNIFORM_CHUNK_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("gerber_uniform_chunk_bg"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: NonZeroU64::new(UNIFORM_SLOT_SIZE),
                    }),
                }],
            });
            self.chunks.push(UniformChunk { buffer, bind_group });
        }

        let byte_offset = slot_idx as u64 * UNIFORM_SLOT_SIZE;
        queue.write_buffer(&self.chunks[chunk_idx].buffer, byte_offset, bytes);
        (chunk_idx, byte_offset as u32)
    }

    fn bind_group(&self, chunk_idx: usize) -> &wgpu::BindGroup {
        &self.chunks[chunk_idx].bind_group
    }
}

struct OffscreenTargets {
    width: u32,
    height: u32,
    sample_count: u32,
    color_view: wgpu::TextureView,
    resolve_view: Option<wgpu::TextureView>,
    stencil_view: wgpu::TextureView,
    layer_sample_bg: wgpu::BindGroup,

    composite_view: wgpu::TextureView,
    composite_sample_bg: wgpu::BindGroup,
}

impl OffscreenTargets {
    fn new(
        device: &wgpu::Device,
        texture_bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        sample_count: u32,
    ) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };

        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gerber_layer_rt_color"),
            size,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: RT_FORMAT,
            usage: if sample_count > 1 {
                wgpu::TextureUsages::RENDER_ATTACHMENT
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING
            },
            view_formats: &[],
        });
        let color_view = color_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let resolve_view = if sample_count > 1 {
            let resolve_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("gerber_layer_rt_resolve"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: RT_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            Some(resolve_tex.create_view(&wgpu::TextureViewDescriptor::default()))
        } else {
            None
        };

        let stencil_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gerber_layer_rt_stencil"),
            size,
            mip_level_count: 1,
            sample_count,
            dimension: wgpu::TextureDimension::D2,
            format: STENCIL_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let stencil_view = stencil_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let sample_view = resolve_view.as_ref().unwrap_or(&color_view);
        let layer_sample_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gerber_layer_sample_bg"),
            layout: texture_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(sample_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });

        let composite_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("gerber_composite_tex"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: RT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let composite_view = composite_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let composite_sample_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gerber_composite_sample_bg"),
            layout: texture_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&composite_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });

        Self {
            width,
            height,
            sample_count,
            color_view,
            resolve_view,
            stencil_view,
            layer_sample_bg,
            composite_view,
            composite_sample_bg,
        }
    }
}

struct Pipelines {
    solid: wgpu::RenderPipeline,
    stencil_cover: wgpu::RenderPipeline,
    stencil_cover_select: wgpu::RenderPipeline,
    color_tris: wgpu::RenderPipeline,
    color_lines: wgpu::RenderPipeline,
    layer_fill: wgpu::RenderPipeline,
    layer_fill_select: wgpu::RenderPipeline,
    stencil_chord: wgpu::RenderPipeline,
    sdf_fill: wgpu::RenderPipeline,
    sdf_fill_select: wgpu::RenderPipeline,
    sdf_outline: wgpu::RenderPipeline,
    stencil_arc: wgpu::RenderPipeline,
    line2: wgpu::RenderPipeline,
    blit: wgpu::RenderPipeline,
    selection: wgpu::RenderPipeline,
    present: wgpu::RenderPipeline,
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        uniform_bgl: &wgpu::BindGroupLayout,
        layer_bgls: &LayerBindGroupLayouts,
        texture_bgl: &wgpu::BindGroupLayout,
        surface_format: wgpu::TextureFormat,
        msaa_samples: u32,
    ) -> Self {
        let solid_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("solid.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/solid.wgsl").into()),
        });
        let color_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("color.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/color.wgsl").into()),
        });
        let layer_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("layer.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/layer.wgsl").into()),
        });
        let sdf_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sdf.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sdf.wgsl").into()),
        });
        let sdf_outline_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sdf_outline.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/sdf_outline.wgsl").into()),
        });
        let stencil_arc_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stencil_arc.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/stencil_arc.wgsl").into()),
        });
        let line2_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("line2.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/line2.wgsl").into()),
        });
        let blit_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blit.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/blit.wgsl").into()),
        });

        let pl_uniform_only = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pl_uniform_only"),
            bind_group_layouts: &[Some(uniform_bgl)],
            immediate_size: 0,
        });
        let pl_flags = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pl_flags"),
            bind_group_layouts: &[Some(uniform_bgl), Some(&layer_bgls.flags_only)],
            immediate_size: 0,
        });
        let pl_sdf = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pl_sdf"),
            bind_group_layouts: &[Some(uniform_bgl), Some(&layer_bgls.sdf)],
            immediate_size: 0,
        });
        let pl_line2 = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pl_line2"),
            bind_group_layouts: &[Some(uniform_bgl), Some(&layer_bgls.line2)],
            immediate_size: 0,
        });
        let pl_blit = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pl_blit"),
            bind_group_layouts: &[Some(uniform_bgl), Some(texture_bgl)],
            immediate_size: 0,
        });

        let alpha_blend = wgpu::BlendState::ALPHA_BLENDING;
        let premul_blend = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;
        let additive_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let max_blend = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Max,
            },
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Max,
            },
        };

        let msaa_state = wgpu::MultisampleState {
            count: msaa_samples,
            mask: !0,
            alpha_to_coverage_enabled: false,
        };
        let single_sample = wgpu::MultisampleState::default();

        let noop_depth_stencil = wgpu::DepthStencilState {
            format: STENCIL_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        };

        let cover_stencil_face = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::NotEqual,
            fail_op: wgpu::StencilOperation::Keep,
            depth_fail_op: wgpu::StencilOperation::Keep,
            pass_op: wgpu::StencilOperation::Zero,
        };
        let cover_depth_stencil = wgpu::DepthStencilState {
            format: STENCIL_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState {
                front: cover_stencil_face,
                back: cover_stencil_face,
                read_mask: 0xFF,
                write_mask: 0xFF,
            },
            bias: wgpu::DepthBiasState::default(),
        };

        let winding_depth_stencil = wgpu::DepthStencilState {
            format: STENCIL_FORMAT,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState {
                front: wgpu::StencilFaceState {
                    compare: wgpu::CompareFunction::Always,
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::IncrementWrap,
                },
                back: wgpu::StencilFaceState {
                    compare: wgpu::CompareFunction::Always,
                    fail_op: wgpu::StencilOperation::Keep,
                    depth_fail_op: wgpu::StencilOperation::Keep,
                    pass_op: wgpu::StencilOperation::DecrementWrap,
                },
                read_mask: 0xFF,
                write_mask: 0xFF,
            },
            bias: wgpu::DepthBiasState::default(),
        };

        let solid_vbl = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<VertexSolid>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            }],
        })];

        let entity_vbl = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<VertexEntity>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Uint32,
                    offset: 8,
                    shader_location: 1,
                },
            ],
        })];

        let arc_lens_vbl = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<VertexArcLens>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 8,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Uint32,
                    offset: 16,
                    shader_location: 2,
                },
            ],
        })];

        let color_vbl = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<VertexColor>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Unorm8x4,
                    offset: 8,
                    shader_location: 1,
                },
            ],
        })];

        let make_solid = |label, blend, ds| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl_uniform_only),
                vertex: wgpu::VertexState {
                    module: &solid_sm,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &solid_vbl,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &solid_sm,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: RT_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: Some(ds),
                multisample: msaa_state,
                multiview_mask: None,
                cache: None,
            })
        };

        let solid = make_solid("solid", alpha_blend, noop_depth_stencil.clone());
        let stencil_cover = make_solid("stencil_cover", alpha_blend, cover_depth_stencil.clone());
        let stencil_cover_select =
            make_solid("stencil_cover_select", max_blend, cover_depth_stencil);

        let make_color = |label, topology| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl_uniform_only),
                vertex: wgpu::VertexState {
                    module: &color_sm,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &color_vbl,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &color_sm,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: RT_FORMAT,
                        blend: Some(alpha_blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: single_sample,
                multiview_mask: None,
                cache: None,
            })
        };
        let color_tris = make_color("color_tris", wgpu::PrimitiveTopology::TriangleList);
        let color_lines = make_color("color_lines", wgpu::PrimitiveTopology::LineList);

        let make_layer = |label, blend, write_mask, ds| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl_flags),
                vertex: wgpu::VertexState {
                    module: &layer_sm,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &entity_vbl,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &layer_sm,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: RT_FORMAT,
                        blend,
                        write_mask,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(ds),
                multisample: msaa_state,
                multiview_mask: None,
                cache: None,
            })
        };

        let layer_fill = make_layer(
            "layer_fill",
            Some(alpha_blend),
            wgpu::ColorWrites::ALL,
            noop_depth_stencil.clone(),
        );
        let layer_fill_select = make_layer(
            "layer_fill_select",
            Some(max_blend),
            wgpu::ColorWrites::ALL,
            noop_depth_stencil.clone(),
        );
        let stencil_chord = make_layer(
            "stencil_chord",
            None,
            wgpu::ColorWrites::empty(),
            winding_depth_stencil.clone(),
        );

        let make_sdf = |label, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl_sdf),
                vertex: wgpu::VertexState {
                    module: &sdf_sm,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &solid_vbl,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &sdf_sm,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: RT_FORMAT,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: Some(noop_depth_stencil.clone()),
                multisample: msaa_state,
                multiview_mask: None,
                cache: None,
            })
        };
        let sdf_fill = make_sdf("sdf_fill", alpha_blend);
        let sdf_fill_select = make_sdf("sdf_fill_select", max_blend);

        let sdf_outline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sdf_outline"),
            layout: Some(&pl_sdf),
            vertex: wgpu::VertexState {
                module: &sdf_outline_sm,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &solid_vbl,
            },
            fragment: Some(wgpu::FragmentState {
                module: &sdf_outline_sm,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: RT_FORMAT,
                    blend: Some(additive_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: msaa_state,
            multiview_mask: None,
            cache: None,
        });

        let stencil_arc = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stencil_arc"),
            layout: Some(&pl_flags),
            vertex: wgpu::VertexState {
                module: &stencil_arc_sm,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &arc_lens_vbl,
            },
            fragment: Some(wgpu::FragmentState {
                module: &stencil_arc_sm,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: RT_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(winding_depth_stencil),
            multisample: msaa_state,
            multiview_mask: None,
            cache: None,
        });

        let line2 = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("line2"),
            layout: Some(&pl_line2),
            vertex: wgpu::VertexState {
                module: &line2_sm,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &solid_vbl,
            },
            fragment: Some(wgpu::FragmentState {
                module: &line2_sm,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: RT_FORMAT,
                    blend: Some(additive_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: msaa_state,
            multiview_mask: None,
            cache: None,
        });

        let make_blit = |label, entry, target_fmt, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl_blit),
                vertex: wgpu::VertexState {
                    module: &blit_sm,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &blit_sm,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_fmt,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: single_sample,
                multiview_mask: None,
                cache: None,
            })
        };

        let blit = make_blit("blit", "fs_blit", RT_FORMAT, premul_blend);
        let selection = make_blit("selection", "fs_selection", RT_FORMAT, alpha_blend);
        let present = make_blit("present", "fs_present", surface_format, wgpu::BlendState::REPLACE);

        Self {
            solid,
            stencil_cover,
            stencil_cover_select,
            color_tris,
            color_lines,
            layer_fill,
            layer_fill_select,
            stencil_chord,
            sdf_fill,
            sdf_fill_select,
            sdf_outline,
            stencil_arc,
            line2,
            blit,
            selection,
            present,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GpuLayerId(pub u64);

#[derive(Clone)]
pub struct LayerDrawCmd {
    pub id: GpuLayerId,
    pub fill_color: [f32; 4],
    pub invert: bool,
    pub batches: Arc<Vec<DrawBatch>>,
    pub has_stencil_regions: bool,
}

#[derive(Clone)]
pub struct SelectionDrawCmd {
    pub id: GpuLayerId,
    pub active_sel_mask: u8,
    pub has_stencil_regions: bool,
}

#[derive(Clone)]
pub struct LayerSyncEntry {
    pub id: GpuLayerId,
    pub geom_rev: u64,
    pub flags_rev: u64,
    pub geom: Arc<LayerGeometry>,
}

#[derive(Clone)]
pub struct FrameRenderPlan {
    pub viewport_px: [u32; 2],
    pub stroke_scale: f32,
    pub world_matrix: [[f32; 4]; 4],
    pub ortho_screen_matrix: [[f32; 4]; 4],
    pub ppwu: f32,
    pub background_color: [f32; 4],
    pub wireframe: bool,
    pub outline_width: f32,
    pub outline_color: [f32; 4],
    pub requested_msaa: u32,

    pub sync_layers: Vec<LayerSyncEntry>,

    pub draw_layers: Vec<LayerDrawCmd>,
    pub outline_layer_id: Option<GpuLayerId>,
    pub selection: Option<SelectionDrawCmd>,
    pub overlay: OverlayDrawList,

    /// When `Some`, renders the interactive PBR 3D Render view (GPU-baked textures + bump maps).
    pub mode_3d: Option<Arc<Frame3dRenderPlan>>,

    /// When `Some`, renders the Altium-style physical extruded vector 3D Model view (Reverse-Z).
    pub mode_3d_model: Option<Arc<Frame3dModelPlan>>,
}

/// Queries the MSAA sample counts supported for both our color RT and depth-stencil format
/// on `adapter`/`device` (capped at 8x to match the original desktop application).
pub fn query_supported_msaa_counts(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Vec<u32> {
    if !device
        .features()
        .contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
    {
        return vec![1, 4];
    }
    let color_flags = adapter.get_texture_format_features(RT_FORMAT).flags;
    let stencil_flags = adapter.get_texture_format_features(STENCIL_FORMAT).flags;
    let mut counts = vec![1u32];
    for c in [2u32, 4, 8] {
        if color_flags.sample_count_supported(c) && stencil_flags.sample_count_supported(c) {
            counts.push(c);
        }
    }
    counts
}

pub struct GerberGpuRenderer {
    surface_format: wgpu::TextureFormat,
    supported_msaa: Vec<u32>,
    msaa_samples: u32,
    uniforms: UniformArena,
    layer_bgls: LayerBindGroupLayouts,
    texture_bgl: wgpu::BindGroupLayout,
    nearest_sampler: wgpu::Sampler,
    quad_vbo: wgpu::Buffer,
    overlay_vbo: wgpu::Buffer,
    pipelines: Pipelines,
    bake_pipelines_1x: Option<Pipelines>,
    pcb3d: Option<Pcb3dGpuState>,
    pcb3d_model: Option<Pcb3dModelGpuState>,
    targets: Option<OffscreenTargets>,
    layers: HashMap<GpuLayerId, LayerGpuResources>,
    present_uniform: (usize, u32),
}

impl GerberGpuRenderer {
    pub fn new(device: &wgpu::Device, surface_format: wgpu::TextureFormat) -> Self {
        Self::new_with_msaa(device, surface_format, vec![1, 4])
    }

    pub fn new_with_msaa(
        device: &wgpu::Device,
        surface_format: wgpu::TextureFormat,
        mut supported_msaa: Vec<u32>,
    ) -> Self {
        if !supported_msaa.contains(&1) {
            supported_msaa.insert(0, 1);
        }
        supported_msaa.sort_unstable();
        supported_msaa.dedup();
        let uniforms = UniformArena::new(device);
        let layer_bgls = LayerBindGroupLayouts::new(device);
        let texture_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gerber_texture_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("gerber_nearest_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let quad_verts = [
            VertexSolid { x: -0.5, y: -0.5 },
            VertexSolid { x: 0.5, y: -0.5 },
            VertexSolid { x: -0.5, y: 0.5 },
            VertexSolid { x: 0.5, y: 0.5 },
        ];
        let quad_vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("gerber_quad_vbo"),
            contents: bytemuck::cast_slice(&quad_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let overlay_vbo = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("gerber_overlay_vbo"),
            size: (OverlayDrawList::MAX_VERTS * std::mem::size_of::<VertexColor>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let pipelines = Pipelines::new(
            device,
            &uniforms.layout,
            &layer_bgls,
            &texture_bgl,
            surface_format,
            1,
        );

        Self {
            surface_format,
            supported_msaa,
            msaa_samples: 1,
            uniforms,
            layer_bgls,
            texture_bgl,
            nearest_sampler,
            quad_vbo,
            overlay_vbo,
            pipelines,
            bake_pipelines_1x: None,
            pcb3d: None,
            pcb3d_model: None,
            targets: None,
            layers: HashMap::new(),
            present_uniform: (0, 0),
        }
    }

    pub fn supported_msaa(&self) -> &[u32] {
        &self.supported_msaa
    }

    fn normalize_msaa(&self, requested: u32) -> u32 {
        self.supported_msaa
            .iter()
            .copied()
            .filter(|&c| c <= requested)
            .max()
            .unwrap_or(1)
    }

    pub fn prepare_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &FrameRenderPlan,
    ) {
        self.uniforms.reset();

        // Idempotent revision-based GPU layer sync (immune to egui sizing / discarded passes)
        self.layers
            .retain(|id, _| plan.sync_layers.iter().any(|s| s.id == *id));
        for entry in &plan.sync_layers {
            match self.layers.get_mut(&entry.id) {
                Some(res) if res.geom_rev == entry.geom_rev => {
                    if res.flags_rev != entry.flags_rev {
                        res.update_flags(queue, &entry.geom.entity_flags);
                        res.flags_rev = entry.flags_rev;
                    }
                }
                _ => {
                    let res = LayerGpuResources::from_geometry(
                        device,
                        &self.layer_bgls,
                        &entry.geom,
                        entry.geom_rev,
                        entry.flags_rev,
                    );
                    self.layers.insert(entry.id, res);
                }
            }
        }

        let w = plan.viewport_px[0];
        let h = plan.viewport_px[1];
        if w == 0 || h == 0 {
            return;
        }

        let target_msaa = self.normalize_msaa(plan.requested_msaa);
        if target_msaa != self.msaa_samples {
            self.pipelines = Pipelines::new(
                device,
                &self.uniforms.layout,
                &self.layer_bgls,
                &self.texture_bgl,
                self.surface_format,
                target_msaa,
            );
            self.msaa_samples = target_msaa;
            self.targets = None;
        }

        let need_resize = self
            .targets
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h || t.sample_count != self.msaa_samples);
        if need_resize {
            self.targets = Some(OffscreenTargets::new(
                device,
                &self.texture_bgl,
                &self.nearest_sampler,
                w,
                h,
                self.msaa_samples,
            ));
        }

        // Pre-allocate uniform for present blit
        self.present_uniform = self.uniforms.write(
            device,
            queue,
            &BlitUniforms {
                c0: [1.0; 4],
                c1: [0.0; 4],
                c2: [0.0; 4],
            },
        );

        // If 3D Model mode (physical extruded vector stackup) is active, render via Reverse-Z pipeline
        if let Some(plan_model) = &plan.mode_3d_model {
            self.render_3d_model_frame(device, queue, encoder, plan_model);
            return;
        }

        // If 3D Render mode (GPU-baked PBR textures) is active, bake layer maps and render PBR scene
        if let Some(plan_3d) = &plan.mode_3d {
            self.render_3d_frame(device, queue, encoder, plan_3d);
            return;
        }

        let targets = self.targets.as_ref().unwrap();

        // 1. Clear composite texture to background color
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gerber_clear_composite"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.composite_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: plan.background_color[0] as f64,
                            g: plan.background_color[1] as f64,
                            b: plan.background_color[2] as f64,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }

        // 2. Render each visible layer into MSAA RT and composite onto composite_view
        for cmd in &plan.draw_layers {
            if !self.layers.contains_key(&cmd.id) {
                continue;
            }
            self.render_single_layer(device, queue, encoder, plan, cmd);

            let blit_u = self.uniforms.write(
                device,
                queue,
                &BlitUniforms {
                    c0: cmd.fill_color,
                    c1: [0.0, 0.0, 0.0, 1.0],
                    c2: [0.0; 4],
                },
            );
            let targets = self.targets.as_ref().unwrap();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gerber_blit_layer"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.composite_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipelines.blit);
            pass.set_bind_group(0, self.uniforms.bind_group(blit_u.0), &[blit_u.1]);
            pass.set_bind_group(1, &targets.layer_sample_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // 3. Selection fill + outlines
        if let Some(sel) = &plan.selection
            && sel.active_sel_mask != 0
            && self.layers.contains_key(&sel.id)
        {
            self.render_selection(device, queue, encoder, plan, sel);
        }

        // 4. Overlay (axes, extent, selection rect, measurement line)
        if !plan.overlay.verts.is_empty() {
            self.render_overlay(device, queue, encoder, plan);
        }
    }

    fn render_3d_model_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &Frame3dModelPlan,
    ) {
        let msaa = self.msaa_samples;
        if self.pcb3d_model.is_none() {
            self.pcb3d_model = Some(Pcb3dModelGpuState::new(
                device,
                &self.uniforms.layout,
                msaa,
            ));
        }
        let draw_specs = {
            let state = self.pcb3d_model.as_mut().unwrap();
            state.ensure_msaa(device, &self.uniforms.layout, msaa);
            state.ensure_target(device, plan.viewport_px[0], plan.viewport_px[1]);
            state.sync_model(device, plan);
            state.build_draw_uniforms(plan)
        };

        let mut slots = Vec::with_capacity(draw_specs.len());
        for (pl_kind, part, use_lod, u) in &draw_specs {
            let slot = self.uniforms.write(device, queue, u);
            slots.push((*pl_kind, *part, *use_lod, slot));
        }

        let state = self.pcb3d_model.as_ref().unwrap();
        let targets = self.targets.as_ref().unwrap();
        let bound: Vec<_> = slots
            .iter()
            .map(|&(pl, part, use_lod, (chunk, off))| {
                (pl, part, use_lod, self.uniforms.bind_group(chunk), off)
            })
            .collect();
        state.draw_scene(encoder, &targets.composite_view, plan, &bound);
    }

    fn render_3d_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &Frame3dRenderPlan,
    ) {
        let msaa = self.msaa_samples;
        if self.pcb3d.is_none() {
            self.pcb3d = Some(Pcb3dGpuState::new(
                device,
                &self.uniforms.layout,
                &self.texture_bgl,
                msaa,
            ));
        }
        if self.bake_pipelines_1x.is_none() {
            self.bake_pipelines_1x = Some(Pipelines::new(
                device,
                &self.uniforms.layout,
                &self.layer_bgls,
                &self.texture_bgl,
                self.surface_format,
                1,
            ));
        }

        let needs_rebake = {
            let pcb = self.pcb3d.as_mut().unwrap();
            pcb.ensure_msaa(device, &self.uniforms.layout, msaa);
            pcb.ensure_target_3d(device, plan.viewport_px[0], plan.viewport_px[1]);
            pcb.sync_mesh(device, plan);
            let rebake = pcb.needs_rebake(plan);
            if rebake {
                pcb.prepare_bake_targets(device, &self.texture_bgl, &self.nearest_sampler, plan);
            }
            rebake
        };

        if needs_rebake {
            self.bake_3d_layer_maps(device, queue, encoder, plan);
        }

        let (tex_w, tex_h) = self
            .pcb3d
            .as_ref()
            .and_then(|p| p.bake_maps.as_ref())
            .map(|b| (b.width, b.height))
            .unwrap_or((1024, 1024));

        let bw = plan.mesh.board_rect.width().max(1e-3) as f32;
        let bh = plan.mesh.board_rect.height().max(1e-3) as f32;
        let base_uniform = Pcb3dUniforms {
            view_proj: plan.view_proj,
            model: mat4_translate_scale(0.0, 0.0, 0.0, 1.0, 1.0, 1.0),
            camera_pos: [plan.camera_pos[0], plan.camera_pos[1], plan.camera_pos[2], 1.0],
            top_soldermask_color: [
                plan.top_soldermask_color[0],
                plan.top_soldermask_color[1],
                plan.top_soldermask_color[2],
                if plan.has_top_soldermask {
                    plan.top_soldermask_color[3].clamp(0.0, 1.0)
                } else {
                    0.0
                },
            ],
            bottom_soldermask_color: [
                plan.bottom_soldermask_color[0],
                plan.bottom_soldermask_color[1],
                plan.bottom_soldermask_color[2],
                if plan.has_bottom_soldermask {
                    plan.bottom_soldermask_color[3].clamp(0.0, 1.0)
                } else {
                    0.0
                },
            ],
            silkscreen_color: [
                plan.silkscreen_color[0],
                plan.silkscreen_color[1],
                plan.silkscreen_color[2],
                if plan.show_paste { 1.0 } else { 0.0 },
            ],
            finish_color: [
                plan.finish_color[0],
                plan.finish_color[1],
                plan.finish_color[2],
                plan.finish_roughness,
            ],
            substrate_color: [
                plan.substrate_color[0],
                plan.substrate_color[1],
                plan.substrate_color[2],
                plan.mesh.thickness_mm,
            ],
            board_params: [bw, bh, 1.0 / tex_w as f32, 1.0 / tex_h as f32],
            mode_params: [0.0, 0.0, 0.0, 0.0],
            highlight_box: plan.highlight_uv,
        };

        let pcb_u = self.uniforms.write(device, queue, &base_uniform);

        let shadow_z = -(plan.mesh.thickness_mm * 0.5 + 1.8 + plan.explode_mm * 0.55);
        let shadow_u = self.uniforms.write(
            device,
            queue,
            &Pcb3dUniforms {
                model: mat4_translate_scale(0.0, 0.0, shadow_z, bw * 1.28, bh * 1.28, 1.0),
                mode_params: [2.0, 0.0, 0.0, 0.0],
                ..base_uniform
            },
        );

        let inner_count = plan.inner_copper.len().min(6);
        let mut inner_slots: Vec<(usize, u32)> = Vec::with_capacity(inner_count);
        if plan.explode_mm > 0.05 && inner_count > 0 {
            let spread = plan.explode_mm;
            for i in 0..inner_count {
                let frac = (i as f32 + 1.0) / (inner_count as f32 + 1.0);
                // Place exploded inner copper layers evenly above the substrate so they are clearly visible
                let z = plan.mesh.thickness_mm * 0.5 + spread * frac;
                let slot = self.uniforms.write(
                    device,
                    queue,
                    &Pcb3dUniforms {
                        model: mat4_translate_scale(0.0, 0.0, z, 1.0, 1.0, 1.0),
                        mode_params: [1.0, 0.0, 0.0, 0.0],
                        ..base_uniform
                    },
                );
                inner_slots.push(slot);
            }
        }

        let pcb = self.pcb3d.as_ref().unwrap();
        let targets = self.targets.as_ref().unwrap();
        let inner_refs: Vec<(&wgpu::BindGroup, u32)> = inner_slots
            .iter()
            .map(|&(c, off)| (self.uniforms.bind_group(c), off))
            .collect();
        pcb.draw_scene(
            encoder,
            &targets.composite_view,
            plan,
            (self.uniforms.bind_group(pcb_u.0), pcb_u.1),
            (self.uniforms.bind_group(shadow_u.0), shadow_u.1),
            &inner_refs,
        );
    }

    fn bake_3d_layer_maps(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &Frame3dRenderPlan,
    ) {
        let board_rect = plan.mesh.board_rect;
        let ortho = board_ortho_matrix(board_rect);
        let (tex_w, tex_h) = {
            let maps = self.pcb3d.as_ref().unwrap().bake_maps.as_ref().unwrap();
            (maps.width, maps.height)
        };
        let ppwu = (tex_w as f32 / board_rect.width().max(1e-3) as f32)
            .min(tex_h as f32 / board_rect.height().max(1e-3) as f32)
            .max(1e-3);

        // Clear top_map, bottom_map, and inner_maps to zero
        {
            let maps = self.pcb3d.as_ref().unwrap().bake_maps.as_ref().unwrap();
            let clear_view = |enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, label| {
                let _p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            };
            clear_view(encoder, &maps.top_view, "pcb3d_clear_top");
            clear_view(encoder, &maps.bottom_view, "pcb3d_clear_bottom");
            for iv in &maps.inner_views {
                clear_view(encoder, iv, "pcb3d_clear_inner");
            }
        }

        // Helper closure-style sequence: bake each channel group into top (0), bottom (1), or inner (2 + i)
        let groups: [(usize, [f32; 4], &[BakeLayerRef]); 8] = [
            (0, [1.0, 0.0, 0.0, 0.0], &plan.top_copper),
            (0, [0.0, 1.0, 0.0, 0.0], &plan.top_mask),
            (0, [0.0, 0.0, 1.0, 0.0], &plan.top_silk),
            (0, [0.0, 0.0, 0.0, 1.0], &plan.top_paste),
            (1, [1.0, 0.0, 0.0, 0.0], &plan.bottom_copper),
            (1, [0.0, 1.0, 0.0, 0.0], &plan.bottom_mask),
            (1, [0.0, 0.0, 1.0, 0.0], &plan.bottom_silk),
            (1, [0.0, 0.0, 0.0, 1.0], &plan.bottom_paste),
        ];

        for (target_kind, channel_mask, list) in groups {
            for item in list {
                if !self.layers.contains_key(&item.cmd.id) {
                    continue;
                }
                self.bake_single_layer_into_channel(
                    device,
                    queue,
                    encoder,
                    &item.cmd,
                    ortho,
                    ppwu,
                    target_kind,
                    channel_mask,
                );
            }
        }

        for (i, item) in plan.inner_copper.iter().take(6).enumerate() {
            if !self.layers.contains_key(&item.cmd.id) {
                continue;
            }
            self.bake_single_layer_into_channel(
                device,
                queue,
                encoder,
                &item.cmd,
                ortho,
                ppwu,
                2 + i,
                [1.0, 0.0, 0.0, 0.0],
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bake_single_layer_into_channel(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        cmd: &LayerDrawCmd,
        ortho: [[f32; 4]; 4],
        ppwu: f32,
        target_kind: usize,
        channel_mask: [f32; 4],
    ) {
        let world_pad = 2.0 / ppwu.max(1e-6);

        enum BakeBatchU {
            Direct((usize, u32)),
            Sdf((usize, u32)),
            Stencil {
                chord: (usize, u32),
                arc: (usize, u32),
                cover: (usize, u32),
            },
        }

        // Note: For 3D texture baking we always rasterize raw Gerber polarity (invert = false):
        // copper/silk/paste dark features -> R=1, soldermask dark features (openings) -> R=1.
        let mut batch_uniforms = Vec::with_capacity(cmd.batches.len());
        for batch in cmd.batches.iter() {
            let eff_clear = batch.is_clear;
            match batch.kind {
                DrawBatchKind::DirectTris => {
                    let u = self.uniforms.write(
                        device,
                        queue,
                        &LayerUniforms {
                            transform: ortho,
                            draw_flags: (entity_flags::FILL | entity_flags::CLEAR) as u32,
                            red_flags: if eff_clear { 0 } else { 0xFF },
                            green_flags: if eff_clear { 0xFF } else { 0 },
                            blue_flags: 0,
                            value: [1.0; 4],
                        },
                    );
                    batch_uniforms.push(BakeBatchU::Direct(u));
                }
                DrawBatchKind::SdfPrims => {
                    let u = self.uniforms.write(
                        device,
                        queue,
                        &SdfUniforms {
                            transform: ortho,
                            world_pad,
                            first_instance: batch.first,
                            draw_flags: 0,
                            invert_layer: 0,
                            red_flag: 0,
                            green_flag: 0,
                            blue_flag: 0,
                            _pad0: 0,
                        },
                    );
                    batch_uniforms.push(BakeBatchU::Sdf(u));
                }
                DrawBatchKind::StencilRegion => {
                    let chord = self.uniforms.write(
                        device,
                        queue,
                        &LayerUniforms {
                            transform: ortho,
                            draw_flags: (entity_flags::FILL | entity_flags::CLEAR) as u32,
                            red_flags: 0xFF,
                            green_flags: 0,
                            blue_flags: 0,
                            value: [1.0; 4],
                        },
                    );
                    let arc = self.uniforms.write(
                        device,
                        queue,
                        &StencilArcUniforms {
                            transform: ortho,
                            draw_flags: 0,
                            _pad: [0; 3],
                        },
                    );
                    let cover = self.uniforms.write(
                        device,
                        queue,
                        &SolidUniforms {
                            transform: ortho,
                            uniform_color: if eff_clear {
                                [0.0, 1.0, 0.0, 1.0]
                            } else {
                                [1.0, 0.0, 0.0, 1.0]
                            },
                        },
                    );
                    batch_uniforms.push(BakeBatchU::Stencil { chord, arc, cover });
                }
            }
        }

        let pack_u = self
            .uniforms
            .write(device, queue, &PackUniforms { channel_mask });

        let res = &self.layers[&cmd.id];
        let pl1 = self.bake_pipelines_1x.as_ref().unwrap();
        let pcb = self.pcb3d.as_ref().unwrap();
        let maps = pcb.bake_maps.as_ref().unwrap();

        // Step A: Render layer solid coverage into scratch_color_view (1x)
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pcb3d_bake_layer_solid"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &maps.scratch_color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &maps.scratch_stencil_view,
                    depth_ops: None,
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_stencil_reference(0);

            for (batch, bu) in cmd.batches.iter().zip(&batch_uniforms) {
                match (batch.kind, bu) {
                    (DrawBatchKind::DirectTris, BakeBatchU::Direct(u)) => {
                        if let (Some(vb), Some(ib)) = (&res.vertex_buffer, &res.index_buffer)
                            && batch.count > 0
                        {
                            pass.set_pipeline(&pl1.layer_fill);
                            pass.set_bind_group(0, self.uniforms.bind_group(u.0), &[u.1]);
                            pass.set_bind_group(1, &res.flags_bg, &[]);
                            pass.set_vertex_buffer(0, vb.slice(..));
                            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                            pass.draw_indexed(batch.first..(batch.first + batch.count), 0, 0..1);
                        }
                    }
                    (DrawBatchKind::SdfPrims, BakeBatchU::Sdf(u)) => {
                        if let Some(bg) = &res.sdf_bg
                            && batch.count > 0
                        {
                            pass.set_pipeline(&pl1.sdf_fill);
                            pass.set_bind_group(0, self.uniforms.bind_group(u.0), &[u.1]);
                            pass.set_bind_group(1, bg, &[]);
                            pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                            pass.draw(0..4, 0..batch.count);
                        }
                    }
                    (
                        DrawBatchKind::StencilRegion,
                        BakeBatchU::Stencil { chord, arc, cover },
                    ) => {
                        if let Some(cover_vb) = &res.stencil_cover_buffer
                            && batch.cover_count > 0
                        {
                            if let Some(chord_vb) = &res.stencil_chord_buffer
                                && batch.count > 0
                            {
                                pass.set_pipeline(&pl1.stencil_chord);
                                pass.set_bind_group(
                                    0,
                                    self.uniforms.bind_group(chord.0),
                                    &[chord.1],
                                );
                                pass.set_bind_group(1, &res.flags_bg, &[]);
                                pass.set_vertex_buffer(0, chord_vb.slice(..));
                                pass.draw(batch.first..(batch.first + batch.count), 0..1);
                            }
                            if let Some(arc_vb) = &res.stencil_arc_buffer
                                && batch.arc_count > 0
                            {
                                pass.set_pipeline(&pl1.stencil_arc);
                                pass.set_bind_group(0, self.uniforms.bind_group(arc.0), &[arc.1]);
                                pass.set_bind_group(1, &res.flags_bg, &[]);
                                pass.set_vertex_buffer(0, arc_vb.slice(..));
                                pass.draw(
                                    batch.arc_first..(batch.arc_first + batch.arc_count),
                                    0..1,
                                );
                            }
                            pass.set_pipeline(&pl1.stencil_cover);
                            pass.set_bind_group(0, self.uniforms.bind_group(cover.0), &[cover.1]);
                            pass.set_vertex_buffer(0, cover_vb.slice(..));
                            pass.draw(
                                batch.cover_first..(batch.cover_first + batch.cover_count),
                                0..1,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }

        // Step B: Pack scratch red coverage into target RGBA channel with Max blend
        let dst_view = match target_kind {
            0 => &maps.top_view,
            1 => &maps.bottom_view,
            k => &maps.inner_views[k - 2],
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pcb3d_pack_channel"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: dst_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pcb.pack_pipeline);
            pass.set_bind_group(0, self.uniforms.bind_group(pack_u.0), &[pack_u.1]);
            pass.set_bind_group(1, &maps.scratch_sample_bg, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    fn render_single_layer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &FrameRenderPlan,
        cmd: &LayerDrawCmd,
    ) {
        let world_pad = 2.0 / plan.ppwu.max(1e-6);

        if plan.wireframe {
            let wire_thick = 1.25 * plan.stroke_scale;
            let sdf_u = self.uniforms.write(
                device,
                queue,
                &SdfOutlineUniforms {
                    transform: plan.world_matrix,
                    ppwu: plan.ppwu,
                    thickness_px: wire_thick,
                    first_instance: 0,
                    wireframe_mode: 1,
                    red_flag: 0,
                    green_flag: 0,
                    blue_flag: 0,
                    _pad0: 0,
                },
            );
            let line_u = self.uniforms.write(
                device,
                queue,
                &Line2Uniforms {
                    transform: plan.world_matrix,
                    viewport_size: [plan.viewport_px[0] as f32, plan.viewport_px[1] as f32],
                    thickness: wire_thick,
                    red_flag: (entity_flags::FILL | entity_flags::CLEAR) as u32,
                    green_flag: 0,
                    blue_flag: 0,
                    _pad0: 0,
                    _pad1: 0,
                    red_color: [1.0, 0.0, 0.0, 1.0],
                    green_color: [0.0, 0.0, 0.0, 1.0],
                    blue_color: [0.0, 0.0, 0.0, 1.0],
                },
            );

            let res = &self.layers[&cmd.id];
            let targets = self.targets.as_ref().unwrap();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gerber_layer_wireframe"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.color_view,
                    depth_slice: None,
                    resolve_target: targets.resolve_view.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if let Some(bg) = &res.sdf_bg
                && res.num_sdf_prims > 0
            {
                pass.set_pipeline(&self.pipelines.sdf_outline);
                pass.set_bind_group(0, self.uniforms.bind_group(sdf_u.0), &[sdf_u.1]);
                pass.set_bind_group(1, bg, &[]);
                pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                pass.draw(0..4, 0..res.num_sdf_prims);
            }
            if let Some(bg) = &res.outline_arc_bg
                && res.num_outline_arcs > 0
            {
                pass.set_pipeline(&self.pipelines.sdf_outline);
                pass.set_bind_group(0, self.uniforms.bind_group(sdf_u.0), &[sdf_u.1]);
                pass.set_bind_group(1, bg, &[]);
                pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                pass.draw(0..4, 0..res.num_outline_arcs);
            }
            if let Some(bg) = &res.line2_bg
                && res.num_lines > 0
            {
                pass.set_pipeline(&self.pipelines.line2);
                pass.set_bind_group(0, self.uniforms.bind_group(line_u.0), &[line_u.1]);
                pass.set_bind_group(1, bg, &[]);
                pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                pass.draw(0..4, 0..res.num_lines);
            }
            return;
        }

        // Solid fill mode: pre-allocate all uniforms for this layer before opening the render pass
        let has_outline_mask = plan
            .outline_layer_id
            .and_then(|id| self.layers.get(&id))
            .is_some_and(LayerGpuResources::has_outline_mask);

        let mask_u = if cmd.invert && has_outline_mask {
            Some(self.uniforms.write(
                device,
                queue,
                &SolidUniforms {
                    transform: plan.world_matrix,
                    uniform_color: [1.0, 0.0, 0.0, 1.0],
                },
            ))
        } else {
            None
        };

        enum BatchUniforms {
            Direct((usize, u32)),
            Sdf((usize, u32)),
            Stencil {
                chord: (usize, u32),
                arc: (usize, u32),
                cover: (usize, u32),
            },
        }

        let mut batch_uniforms = Vec::with_capacity(cmd.batches.len());
        for batch in cmd.batches.iter() {
            let eff_clear = batch.is_clear != cmd.invert;
            match batch.kind {
                DrawBatchKind::DirectTris => {
                    let u = self.uniforms.write(
                        device,
                        queue,
                        &LayerUniforms {
                            transform: plan.world_matrix,
                            draw_flags: (entity_flags::FILL | entity_flags::CLEAR) as u32,
                            red_flags: if eff_clear { 0 } else { 0xFF },
                            green_flags: if eff_clear { 0xFF } else { 0 },
                            blue_flags: 0,
                            value: [1.0; 4],
                        },
                    );
                    batch_uniforms.push(BatchUniforms::Direct(u));
                }
                DrawBatchKind::SdfPrims => {
                    let u = self.uniforms.write(
                        device,
                        queue,
                        &SdfUniforms {
                            transform: plan.world_matrix,
                            world_pad,
                            first_instance: batch.first,
                            draw_flags: 0,
                            invert_layer: u32::from(cmd.invert),
                            red_flag: 0,
                            green_flag: 0,
                            blue_flag: 0,
                            _pad0: 0,
                        },
                    );
                    batch_uniforms.push(BatchUniforms::Sdf(u));
                }
                DrawBatchKind::StencilRegion => {
                    let chord = self.uniforms.write(
                        device,
                        queue,
                        &LayerUniforms {
                            transform: plan.world_matrix,
                            draw_flags: (entity_flags::FILL | entity_flags::CLEAR) as u32,
                            red_flags: 0xFF,
                            green_flags: 0,
                            blue_flags: 0,
                            value: [1.0; 4],
                        },
                    );
                    let arc = self.uniforms.write(
                        device,
                        queue,
                        &StencilArcUniforms {
                            transform: plan.world_matrix,
                            draw_flags: 0,
                            _pad: [0; 3],
                        },
                    );
                    let cover = self.uniforms.write(
                        device,
                        queue,
                        &SolidUniforms {
                            transform: plan.world_matrix,
                            uniform_color: if eff_clear {
                                [0.0, 1.0, 0.0, 1.0]
                            } else {
                                [1.0, 0.0, 0.0, 1.0]
                            },
                        },
                    );
                    batch_uniforms.push(BatchUniforms::Stencil { chord, arc, cover });
                }
            }
        }

        let clear_color = if cmd.invert && !has_outline_mask {
            wgpu::Color {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }
        } else {
            wgpu::Color::TRANSPARENT
        };

        let targets = self.targets.as_ref().unwrap();
        let res = &self.layers[&cmd.id];

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("gerber_layer_solid"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.color_view,
                depth_slice: None,
                resolve_target: targets.resolve_view.as_ref(),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear_color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &targets.stencil_view,
                depth_ops: None,
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Discard,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_stencil_reference(0);

        if let Some(mu) = mask_u
            && let Some(outline_id) = plan.outline_layer_id
            && let Some(mask_res) = self.layers.get(&outline_id)
            && let (Some(vb), Some(ib)) =
                (&mask_res.mask_vertex_buffer, &mask_res.mask_index_buffer)
        {
            pass.set_pipeline(&self.pipelines.solid);
            pass.set_bind_group(0, self.uniforms.bind_group(mu.0), &[mu.1]);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mask_res.mask_num_indices, 0, 0..1);
        }

        for (batch, bu) in cmd.batches.iter().zip(&batch_uniforms) {
            match (batch.kind, bu) {
                (DrawBatchKind::DirectTris, BatchUniforms::Direct(u)) => {
                    if let (Some(vb), Some(ib)) = (&res.vertex_buffer, &res.index_buffer)
                        && batch.count > 0
                    {
                        pass.set_pipeline(&self.pipelines.layer_fill);
                        pass.set_bind_group(0, self.uniforms.bind_group(u.0), &[u.1]);
                        pass.set_bind_group(1, &res.flags_bg, &[]);
                        pass.set_vertex_buffer(0, vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(batch.first..(batch.first + batch.count), 0, 0..1);
                    }
                }
                (DrawBatchKind::SdfPrims, BatchUniforms::Sdf(u)) => {
                    if let Some(bg) = &res.sdf_bg
                        && batch.count > 0
                    {
                        pass.set_pipeline(&self.pipelines.sdf_fill);
                        pass.set_bind_group(0, self.uniforms.bind_group(u.0), &[u.1]);
                        pass.set_bind_group(1, bg, &[]);
                        pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                        pass.draw(0..4, 0..batch.count);
                    }
                }
                (
                    DrawBatchKind::StencilRegion,
                    BatchUniforms::Stencil { chord, arc, cover },
                ) => {
                    if let Some(cover_vb) = &res.stencil_cover_buffer
                        && batch.cover_count > 0
                    {
                        if let Some(chord_vb) = &res.stencil_chord_buffer
                            && batch.count > 0
                        {
                            pass.set_pipeline(&self.pipelines.stencil_chord);
                            pass.set_bind_group(0, self.uniforms.bind_group(chord.0), &[chord.1]);
                            pass.set_bind_group(1, &res.flags_bg, &[]);
                            pass.set_vertex_buffer(0, chord_vb.slice(..));
                            pass.draw(batch.first..(batch.first + batch.count), 0..1);
                        }
                        if let Some(arc_vb) = &res.stencil_arc_buffer
                            && batch.arc_count > 0
                        {
                            pass.set_pipeline(&self.pipelines.stencil_arc);
                            pass.set_bind_group(0, self.uniforms.bind_group(arc.0), &[arc.1]);
                            pass.set_bind_group(1, &res.flags_bg, &[]);
                            pass.set_vertex_buffer(0, arc_vb.slice(..));
                            pass.draw(batch.arc_first..(batch.arc_first + batch.arc_count), 0..1);
                        }
                        pass.set_pipeline(&self.pipelines.stencil_cover);
                        pass.set_bind_group(0, self.uniforms.bind_group(cover.0), &[cover.1]);
                        pass.set_vertex_buffer(0, cover_vb.slice(..));
                        pass.draw(
                            batch.cover_first..(batch.cover_first + batch.cover_count),
                            0..1,
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn render_selection(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &FrameRenderPlan,
        sel: &SelectionDrawCmd,
    ) {
        let world_pad = 2.0 / plan.ppwu.max(1e-6);
        let draw_flags = (entity_flags::SELECTED | entity_flags::ACTIVE | entity_flags::HOVERED) as u32;

        let layer_sel_u = self.uniforms.write(
            device,
            queue,
            &LayerUniforms {
                transform: plan.world_matrix,
                draw_flags,
                red_flags: entity_flags::HOVERED as u32,
                green_flags: entity_flags::SELECTED as u32,
                blue_flags: entity_flags::ACTIVE as u32,
                value: [1.0; 4],
            },
        );
        let sdf_sel_u = self.uniforms.write(
            device,
            queue,
            &SdfUniforms {
                transform: plan.world_matrix,
                world_pad,
                first_instance: 0,
                draw_flags,
                invert_layer: 0,
                red_flag: entity_flags::HOVERED as u32,
                green_flag: entity_flags::SELECTED as u32,
                blue_flag: entity_flags::ACTIVE as u32,
                _pad0: 0,
            },
        );

        let channels = [
            (entity_flags::HOVERED, [1.0, 0.0, 0.0, 1.0]),
            (entity_flags::SELECTED, [0.0, 1.0, 0.0, 1.0]),
            (entity_flags::ACTIVE, [0.0, 0.0, 1.0, 1.0]),
        ];
        let mut stencil_ch_u = Vec::new();
        if sel.has_stencil_regions {
            for (flag, color) in channels {
                if (sel.active_sel_mask & flag) == 0 {
                    continue;
                }
                let chord = self.uniforms.write(
                    device,
                    queue,
                    &LayerUniforms {
                        transform: plan.world_matrix,
                        draw_flags: flag as u32,
                        red_flags: 0xFF,
                        green_flags: 0,
                        blue_flags: 0,
                        value: [1.0; 4],
                    },
                );
                let arc = self.uniforms.write(
                    device,
                    queue,
                    &StencilArcUniforms {
                        transform: plan.world_matrix,
                        draw_flags: flag as u32,
                        _pad: [0; 3],
                    },
                );
                let cover = self.uniforms.write(
                    device,
                    queue,
                    &SolidUniforms {
                        transform: plan.world_matrix,
                        uniform_color: color,
                    },
                );
                stencil_ch_u.push((chord, arc, cover));
            }
        }

        let sel_blit_u = self.uniforms.write(
            device,
            queue,
            &BlitUniforms {
                c0: [1.0, 1.0, 1.0, 0x60 as f32 / 255.0],
                c1: [1.0, 1.0, 1.0, 0x90 as f32 / 255.0],
                c2: [1.0, 1.0, 1.0, 0xD0 as f32 / 255.0],
            },
        );

        // Step 1: Selection fill to MSAA RT
        {
            let res = &self.layers[&sel.id];
            let targets = self.targets.as_ref().unwrap();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gerber_selection_fill"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.color_view,
                    depth_slice: None,
                    resolve_target: targets.resolve_view.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.stencil_view,
                    depth_ops: None,
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_stencil_reference(0);

            if let (Some(vb), Some(ib)) = (&res.vertex_buffer, &res.index_buffer)
                && res.num_indices > 0
            {
                pass.set_pipeline(&self.pipelines.layer_fill_select);
                pass.set_bind_group(0, self.uniforms.bind_group(layer_sel_u.0), &[layer_sel_u.1]);
                pass.set_bind_group(1, &res.flags_bg, &[]);
                pass.set_vertex_buffer(0, vb.slice(..));
                pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..res.num_indices, 0, 0..1);
            }
            if let Some(bg) = &res.sdf_bg
                && res.num_sdf_prims > 0
            {
                pass.set_pipeline(&self.pipelines.sdf_fill_select);
                pass.set_bind_group(0, self.uniforms.bind_group(sdf_sel_u.0), &[sdf_sel_u.1]);
                pass.set_bind_group(1, bg, &[]);
                pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                pass.draw(0..4, 0..res.num_sdf_prims);
            }
            if let Some(cover_vb) = &res.stencil_cover_buffer
                && res.num_stencil_cover_verts > 0
            {
                for (chord, arc, cover) in &stencil_ch_u {
                    if let Some(chord_vb) = &res.stencil_chord_buffer
                        && res.num_stencil_chord_verts > 0
                    {
                        pass.set_pipeline(&self.pipelines.stencil_chord);
                        pass.set_bind_group(0, self.uniforms.bind_group(chord.0), &[chord.1]);
                        pass.set_bind_group(1, &res.flags_bg, &[]);
                        pass.set_vertex_buffer(0, chord_vb.slice(..));
                        pass.draw(0..res.num_stencil_chord_verts, 0..1);
                    }
                    if let Some(arc_vb) = &res.stencil_arc_buffer
                        && res.num_stencil_arc_verts > 0
                    {
                        pass.set_pipeline(&self.pipelines.stencil_arc);
                        pass.set_bind_group(0, self.uniforms.bind_group(arc.0), &[arc.1]);
                        pass.set_bind_group(1, &res.flags_bg, &[]);
                        pass.set_vertex_buffer(0, arc_vb.slice(..));
                        pass.draw(0..res.num_stencil_arc_verts, 0..1);
                    }
                    pass.set_pipeline(&self.pipelines.stencil_cover_select);
                    pass.set_bind_group(0, self.uniforms.bind_group(cover.0), &[cover.1]);
                    pass.set_vertex_buffer(0, cover_vb.slice(..));
                    pass.draw(0..res.num_stencil_cover_verts, 0..1);
                }
            }
        }

        // Step 2: Blit selection fill onto composite
        {
            let targets = self.targets.as_ref().unwrap();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("gerber_blit_selection_fill"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.composite_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipelines.selection);
            pass.set_bind_group(0, self.uniforms.bind_group(sel_blit_u.0), &[sel_blit_u.1]);
            pass.set_bind_group(1, &targets.layer_sample_bg, &[]);
            pass.draw(0..3, 0..1);
        }

        // Step 3 & 4: Selection outlines
        let has_outlines = {
            let res = &self.layers[&sel.id];
            res.num_lines > 0 || res.num_sdf_prims > 0 || res.num_outline_arcs > 0
        };
        if plan.outline_width > 0.0 && has_outlines {
            let thick = plan.outline_width * plan.stroke_scale;
            let line_u = self.uniforms.write(
                device,
                queue,
                &Line2Uniforms {
                    transform: plan.world_matrix,
                    viewport_size: [plan.viewport_px[0] as f32, plan.viewport_px[1] as f32],
                    thickness: thick,
                    red_flag: entity_flags::ACTIVE as u32,
                    green_flag: entity_flags::SELECTED as u32,
                    blue_flag: entity_flags::HOVERED as u32,
                    _pad0: 0,
                    _pad1: 0,
                    red_color: [1.0, 0.0, 0.0, 1.0],
                    green_color: [0.0, 1.0, 0.0, 1.0],
                    blue_color: [0.0, 0.0, 1.0, 1.0],
                },
            );
            let sdf_out_u = self.uniforms.write(
                device,
                queue,
                &SdfOutlineUniforms {
                    transform: plan.world_matrix,
                    ppwu: plan.ppwu,
                    thickness_px: thick,
                    first_instance: 0,
                    wireframe_mode: 0,
                    red_flag: entity_flags::ACTIVE as u32,
                    green_flag: entity_flags::SELECTED as u32,
                    blue_flag: entity_flags::HOVERED as u32,
                    _pad0: 0,
                },
            );
            let oc = plan.outline_color;
            let out_blit_u = self.uniforms.write(
                device,
                queue,
                &BlitUniforms {
                    c0: [oc[0], oc[1], oc[2], 0.9],
                    c1: [oc[0], oc[1], oc[2], 0.75],
                    c2: [oc[0], oc[1], oc[2], 0.5],
                },
            );

            {
                let res = &self.layers[&sel.id];
                let targets = self.targets.as_ref().unwrap();
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("gerber_selection_outlines"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.color_view,
                        depth_slice: None,
                        resolve_target: targets.resolve_view.as_ref(),
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                if let Some(bg) = &res.line2_bg
                    && res.num_lines > 0
                {
                    pass.set_pipeline(&self.pipelines.line2);
                    pass.set_bind_group(0, self.uniforms.bind_group(line_u.0), &[line_u.1]);
                    pass.set_bind_group(1, bg, &[]);
                    pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                    pass.draw(0..4, 0..res.num_lines);
                }
                if let Some(bg) = &res.sdf_bg
                    && res.num_sdf_prims > 0
                {
                    pass.set_pipeline(&self.pipelines.sdf_outline);
                    pass.set_bind_group(0, self.uniforms.bind_group(sdf_out_u.0), &[sdf_out_u.1]);
                    pass.set_bind_group(1, bg, &[]);
                    pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                    pass.draw(0..4, 0..res.num_sdf_prims);
                }
                if let Some(bg) = &res.outline_arc_bg
                    && res.num_outline_arcs > 0
                {
                    pass.set_pipeline(&self.pipelines.sdf_outline);
                    pass.set_bind_group(0, self.uniforms.bind_group(sdf_out_u.0), &[sdf_out_u.1]);
                    pass.set_bind_group(1, bg, &[]);
                    pass.set_vertex_buffer(0, self.quad_vbo.slice(..));
                    pass.draw(0..4, 0..res.num_outline_arcs);
                }
            }

            {
                let targets = self.targets.as_ref().unwrap();
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("gerber_blit_selection_outlines"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.composite_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.pipelines.selection);
                pass.set_bind_group(0, self.uniforms.bind_group(out_blit_u.0), &[out_blit_u.1]);
                pass.set_bind_group(1, &targets.layer_sample_bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
    }

    fn render_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        plan: &FrameRenderPlan,
    ) {
        let count = plan.overlay.verts.len().min(OverlayDrawList::MAX_VERTS);
        if count == 0 {
            return;
        }
        queue.write_buffer(
            &self.overlay_vbo,
            0,
            bytemuck::cast_slice(&plan.overlay.verts[..count]),
        );

        let u = self.uniforms.write(
            device,
            queue,
            &ColorUniforms {
                transform: plan.ortho_screen_matrix,
            },
        );
        let targets = self.targets.as_ref().unwrap();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("gerber_overlay"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &targets.composite_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        let mut cur_prim: Option<OverlayPrimitive> = None;
        for entry in &plan.overlay.entries {
            if entry.count == 0 {
                continue;
            }
            if cur_prim != Some(entry.primitive) {
                cur_prim = Some(entry.primitive);
                let pl = match entry.primitive {
                    OverlayPrimitive::Lines => &self.pipelines.color_lines,
                    OverlayPrimitive::Triangles => &self.pipelines.color_tris,
                };
                pass.set_pipeline(pl);
                pass.set_bind_group(0, self.uniforms.bind_group(u.0), &[u.1]);
                pass.set_vertex_buffer(0, self.overlay_vbo.slice(..));
            }
            pass.draw(entry.offset..(entry.offset + entry.count), 0..1);
        }
    }

    pub fn paint_present(&self, render_pass: &mut wgpu::RenderPass<'_>) {
        let Some(targets) = &self.targets else {
            return;
        };
        render_pass.set_pipeline(&self.pipelines.present);
        render_pass.set_bind_group(
            0,
            self.uniforms.bind_group(self.present_uniform.0),
            &[self.present_uniform.1],
        );
        render_pass.set_bind_group(1, &targets.composite_sample_bg, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

pub struct ViewportCallback {
    pub plan: FrameRenderPlan,
    pub surface_format: wgpu::TextureFormat,
}

impl egui_wgpu::CallbackTrait for ViewportCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &egui_wgpu::ScreenDescriptor,
        egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let renderer = callback_resources
            .entry::<GerberGpuRenderer>()
            .or_insert_with(|| GerberGpuRenderer::new(device, self.surface_format));
        renderer.prepare_frame(device, queue, egui_encoder, &self.plan);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &egui_wgpu::CallbackResources,
    ) {
        if let Some(renderer) = callback_resources.get::<GerberGpuRenderer>() {
            renderer.paint_present(render_pass);
        }
    }
}
