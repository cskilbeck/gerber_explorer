//! Real-time PBR 3D PCB renderer (GPU layer mask baking, watertight FR-4 substrate + plated
//! barrels, exploded stackup inner layers, MSAA + Depth24Plus).

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use gerber_3d::{PcbMeshData, PcbVertex};
use gerber_lib::Rect;
use wgpu::util::DeviceExt;

use crate::renderer::{GpuLayerId, LayerDrawCmd, RT_FORMAT, STENCIL_FORMAT};

pub const DEPTH3D_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24Plus;

/// One layer reference included in a 3D side/inner bake.
#[derive(Clone)]
pub struct BakeLayerRef {
    pub cmd: LayerDrawCmd,
    pub geom_rev: u64,
}

/// Complete per-frame render plan for the 3D PCB viewport.
pub struct Frame3dRenderPlan {
    pub viewport_px: [u32; 2],
    pub requested_msaa: u32,
    pub background_color: [f32; 4],

    pub view_proj: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],

    pub mesh_rev: u64,
    pub mesh: Arc<PcbMeshData>,
    pub max_map_dim: u32,

    pub top_soldermask_color: [f32; 4],
    pub has_top_soldermask: bool,
    pub bottom_soldermask_color: [f32; 4],
    pub has_bottom_soldermask: bool,
    pub silkscreen_color: [f32; 3],
    pub show_paste: bool,
    pub finish_color: [f32; 3],
    pub finish_roughness: f32,
    pub substrate_color: [f32; 3],
    pub explode_mm: f32,

    /// Optional active picked entity highlight box in board UV [min_u, min_v, max_u, max_v].
    pub highlight_uv: [f32; 4],

    // Layer assignments for GPU texture baking
    pub outline_layer_id: Option<GpuLayerId>,
    pub top_copper: Vec<BakeLayerRef>,
    pub top_mask: Vec<BakeLayerRef>,
    pub top_silk: Vec<BakeLayerRef>,
    pub top_paste: Vec<BakeLayerRef>,
    pub bottom_copper: Vec<BakeLayerRef>,
    pub bottom_mask: Vec<BakeLayerRef>,
    pub bottom_silk: Vec<BakeLayerRef>,
    pub bottom_paste: Vec<BakeLayerRef>,
    pub inner_copper: Vec<BakeLayerRef>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct PackUniforms {
    pub channel_mask: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Pcb3dUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub model: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub top_soldermask_color: [f32; 4],
    pub bottom_soldermask_color: [f32; 4],
    pub silkscreen_color: [f32; 4],
    pub finish_color: [f32; 4],
    pub substrate_color: [f32; 4],
    pub board_params: [f32; 4],
    pub mode_params: [f32; 4],
    pub highlight_box: [f32; 4],
}

#[derive(Clone, PartialEq, Eq)]
struct BakeSignature {
    max_map_dim: u32,
    rect_bits: [u64; 4],
    entries: Vec<(u8, u64, u64)>,
}

impl BakeSignature {
    fn from_plan(plan: &Frame3dRenderPlan) -> Self {
        let r = plan.mesh.board_rect;
        let rect_bits = [
            r.min_pos.x.to_bits(),
            r.min_pos.y.to_bits(),
            r.max_pos.x.to_bits(),
            r.max_pos.y.to_bits(),
        ];
        let mut entries = Vec::new();
        let mut push_group = |tag: u8, list: &[BakeLayerRef]| {
            for item in list {
                entries.push((tag, item.cmd.id.0, item.geom_rev));
            }
        };
        push_group(0, &plan.top_copper);
        push_group(1, &plan.top_mask);
        push_group(2, &plan.top_silk);
        push_group(3, &plan.top_paste);
        push_group(4, &plan.bottom_copper);
        push_group(5, &plan.bottom_mask);
        push_group(6, &plan.bottom_silk);
        push_group(7, &plan.bottom_paste);
        push_group(8, &plan.inner_copper);
        Self {
            max_map_dim: plan.max_map_dim,
            rect_bits,
            entries,
        }
    }
}

pub(crate) struct BakeMapTargets {
    pub width: u32,
    pub height: u32,
    pub scratch_color_view: wgpu::TextureView,
    pub scratch_stencil_view: wgpu::TextureView,
    pub scratch_sample_bg: wgpu::BindGroup,

    pub top_view: wgpu::TextureView,
    pub bottom_view: wgpu::TextureView,
    pub pcb_maps_bg: wgpu::BindGroup,

    pub inner_views: Vec<wgpu::TextureView>,
    pub inner_bgs: Vec<wgpu::BindGroup>,
}

struct Target3d {
    width: u32,
    height: u32,
    sample_count: u32,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
}

struct MeshGpuBuffers {
    mesh_rev: u64,
    vbo: wgpu::Buffer,
    ibo: wgpu::Buffer,
    num_indices: u32,
    cap_vbo: wgpu::Buffer,
    cap_ibo: wgpu::Buffer,
    cap_num_indices: u32,
}

pub(crate) struct Pcb3dGpuState {
    pub pack_pipeline: wgpu::RenderPipeline,
    pub pcb_maps_bgl: wgpu::BindGroupLayout,
    pub map_sampler: wgpu::Sampler,

    pub msaa_samples: u32,
    pub opaque_pipeline: wgpu::RenderPipeline,
    pub transparent_pipeline: wgpu::RenderPipeline,

    target_3d: Option<Target3d>,
    bake_sig: Option<BakeSignature>,
    pub bake_maps: Option<BakeMapTargets>,
    mesh_gpu: Option<MeshGpuBuffers>,

    shadow_vbo: wgpu::Buffer,
    shadow_ibo: wgpu::Buffer,
}

impl Pcb3dGpuState {
    pub fn new(
        device: &wgpu::Device,
        uniform_bgl: &wgpu::BindGroupLayout,
        texture_bgl: &wgpu::BindGroupLayout,
        msaa_samples: u32,
    ) -> Self {
        let pack_sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pcb3d_bake_pack.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/pcb3d_bake_pack.wgsl").into()),
        });
        let pack_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pcb3d_pack_pl"),
            bind_group_layouts: &[Some(uniform_bgl), Some(texture_bgl)],
            immediate_size: 0,
        });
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
        let pack_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pcb3d_pack_pipeline"),
            layout: Some(&pack_pl),
            vertex: wgpu::VertexState {
                module: &pack_sm,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &pack_sm,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: RT_FORMAT,
                    blend: Some(max_blend),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let pcb_maps_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pcb3d_maps_bgl"),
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
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let map_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pcb3d_map_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let (opaque_pipeline, transparent_pipeline) =
            Self::create_3d_pipelines(device, uniform_bgl, &pcb_maps_bgl, msaa_samples);

        // Unit quad in XY at z = 0 for soft ground contact shadow
        let shadow_verts = [
            PcbVertex { pos: [-0.5, -0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 0.0], kind: 0, _pad: 0 },
            PcbVertex { pos: [0.5, -0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 0.0], kind: 0, _pad: 0 },
            PcbVertex { pos: [0.5, 0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 1.0], kind: 0, _pad: 0 },
            PcbVertex { pos: [-0.5, 0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 1.0], kind: 0, _pad: 0 },
        ];
        let shadow_indices: [u32; 6] = [0, 1, 2, 0, 2, 3];
        let shadow_vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_shadow_vbo"),
            contents: bytemuck::cast_slice(&shadow_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let shadow_ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_shadow_ibo"),
            contents: bytemuck::cast_slice(&shadow_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        Self {
            pack_pipeline,
            pcb_maps_bgl,
            map_sampler,
            msaa_samples,
            opaque_pipeline,
            transparent_pipeline,
            target_3d: None,
            bake_sig: None,
            bake_maps: None,
            mesh_gpu: None,
            shadow_vbo,
            shadow_ibo,
        }
    }

    fn create_3d_pipelines(
        device: &wgpu::Device,
        uniform_bgl: &wgpu::BindGroupLayout,
        pcb_maps_bgl: &wgpu::BindGroupLayout,
        msaa_samples: u32,
    ) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
        let sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pcb3d.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/pcb3d.wgsl").into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pcb3d_pl"),
            bind_group_layouts: &[Some(uniform_bgl), Some(pcb_maps_bgl)],
            immediate_size: 0,
        });
        let vbl = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<PcbVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x3,
                    offset: 12,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 24,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Uint32,
                    offset: 32,
                    shader_location: 3,
                },
            ],
        })];

        let make = |label, blend, depth_write, cull| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &sm,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &vbl,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &sm,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: RT_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    front_face: wgpu::FrontFace::Ccw,
                    cull_mode: cull,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH3D_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: msaa_samples,
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
                multiview_mask: None,
                cache: None,
            })
        };

        let opaque = make("pcb3d_opaque", None, true, Some(wgpu::Face::Back));
        let transparent = make(
            "pcb3d_transparent",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
            None,
        );
        (opaque, transparent)
    }

    pub fn ensure_msaa(
        &mut self,
        device: &wgpu::Device,
        uniform_bgl: &wgpu::BindGroupLayout,
        msaa_samples: u32,
    ) {
        if self.msaa_samples != msaa_samples {
            self.msaa_samples = msaa_samples;
            let (op, tr) =
                Self::create_3d_pipelines(device, uniform_bgl, &self.pcb_maps_bgl, msaa_samples);
            self.opaque_pipeline = op;
            self.transparent_pipeline = tr;
            self.target_3d = None;
        }
    }

    pub fn ensure_target_3d(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        let recreate = self.target_3d.as_ref().is_none_or(|t| {
            t.width != w || t.height != h || t.sample_count != self.msaa_samples
        });
        if !recreate {
            return;
        }
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pcb3d_msaa_color"),
            size,
            mip_level_count: 1,
            sample_count: self.msaa_samples,
            dimension: wgpu::TextureDimension::D2,
            format: RT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pcb3d_depth"),
            size,
            mip_level_count: 1,
            sample_count: self.msaa_samples,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH3D_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.target_3d = Some(Target3d {
            width: w,
            height: h,
            sample_count: self.msaa_samples,
            color_view: color_tex.create_view(&wgpu::TextureViewDescriptor::default()),
            depth_view: depth_tex.create_view(&wgpu::TextureViewDescriptor::default()),
        });
    }

    pub fn needs_rebake(&self, plan: &Frame3dRenderPlan) -> bool {
        let sig = BakeSignature::from_plan(plan);
        self.bake_sig.as_ref() != Some(&sig) || self.bake_maps.is_none()
    }

    pub fn prepare_bake_targets(
        &mut self,
        device: &wgpu::Device,
        texture_bgl: &wgpu::BindGroupLayout,
        nearest_sampler: &wgpu::Sampler,
        plan: &Frame3dRenderPlan,
    ) {
        let r = plan.mesh.board_rect;
        let bw = r.width().max(1e-3);
        let bh = r.height().max(1e-3);
        let hw_max = device.limits().max_texture_dimension_2d.min(8192);
        let max_dim_u32 = plan.max_map_dim.clamp(256, hw_max);
        let max_dim = max_dim_u32 as f64;
        let (tex_w, tex_h) = if bw >= bh {
            (
                max_dim_u32,
                ((max_dim * (bh / bw)).round() as u32).clamp(128, max_dim_u32),
            )
        } else {
            (
                ((max_dim * (bw / bh)).round() as u32).clamp(128, max_dim_u32),
                max_dim_u32,
            )
        };
        let inner_count = plan.inner_copper.len().min(6);

        let recreate = self.bake_maps.as_ref().is_none_or(|b| {
            b.width != tex_w || b.height != tex_h || b.inner_views.len() != inner_count
        });
        if recreate {
            let size = wgpu::Extent3d {
                width: tex_w,
                height: tex_h,
                depth_or_array_layers: 1,
            };
            let make_rt = |label: &str| {
                device
                    .create_texture(&wgpu::TextureDescriptor {
                        label: Some(label),
                        size,
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: RT_FORMAT,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                            | wgpu::TextureUsages::TEXTURE_BINDING,
                        view_formats: &[],
                    })
                    .create_view(&wgpu::TextureViewDescriptor::default())
            };

            let scratch_color_view = make_rt("pcb3d_bake_scratch");
            let scratch_stencil_view = device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("pcb3d_bake_stencil"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: STENCIL_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default());
            let scratch_sample_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pcb3d_bake_scratch_bg"),
                layout: texture_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&scratch_color_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(nearest_sampler),
                    },
                ],
            });

            let top_view = make_rt("pcb3d_top_map");
            let bottom_view = make_rt("pcb3d_bottom_map");
            let pcb_maps_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("pcb3d_maps_bg"),
                layout: &self.pcb_maps_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&top_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&bottom_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.map_sampler),
                    },
                ],
            });

            let mut inner_views = Vec::with_capacity(inner_count);
            let mut inner_bgs = Vec::with_capacity(inner_count);
            for i in 0..inner_count {
                let iv = make_rt(&format!("pcb3d_inner_map_{i}"));
                let ibg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pcb3d_inner_bg"),
                    layout: &self.pcb_maps_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&iv),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&iv),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.map_sampler),
                        },
                    ],
                });
                inner_views.push(iv);
                inner_bgs.push(ibg);
            }

            self.bake_maps = Some(BakeMapTargets {
                width: tex_w,
                height: tex_h,
                scratch_color_view,
                scratch_stencil_view,
                scratch_sample_bg,
                top_view,
                bottom_view,
                pcb_maps_bg,
                inner_views,
                inner_bgs,
            });
        }
        self.bake_sig = Some(BakeSignature::from_plan(plan));
    }

    pub fn sync_mesh(&mut self, device: &wgpu::Device, plan: &Frame3dRenderPlan) {
        let up_to_date = self
            .mesh_gpu
            .as_ref()
            .is_some_and(|m| m.mesh_rev == plan.mesh_rev);
        if up_to_date {
            return;
        }
        if plan.mesh.vertices.is_empty() || plan.mesh.indices.is_empty() {
            self.mesh_gpu = None;
            return;
        }
        let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_vbo"),
            contents: bytemuck::cast_slice(&plan.mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_ibo"),
            contents: bytemuck::cast_slice(&plan.mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        let cap_vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_cap_vbo"),
            contents: bytemuck::cast_slice(&plan.mesh.cap_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let cap_ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_cap_ibo"),
            contents: bytemuck::cast_slice(&plan.mesh.cap_indices),
            usage: wgpu::BufferUsages::INDEX,
        });
        self.mesh_gpu = Some(MeshGpuBuffers {
            mesh_rev: plan.mesh_rev,
            vbo,
            ibo,
            num_indices: plan.mesh.indices.len() as u32,
            cap_vbo,
            cap_ibo,
            cap_num_indices: plan.mesh.cap_indices.len() as u32,
        });
    }

    pub fn draw_scene<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        composite_view: &wgpu::TextureView,
        plan: &Frame3dRenderPlan,
        pcb_uniform: (&'a wgpu::BindGroup, u32),
        shadow_uniform: (&'a wgpu::BindGroup, u32),
        inner_uniforms: &[(&'a wgpu::BindGroup, u32)],
    ) {
        let Some(t3d) = &self.target_3d else {
            return;
        };
        let Some(maps) = &self.bake_maps else {
            return;
        };

        let bg = plan.background_color;
        let clear = wgpu::Color {
            r: bg[0] as f64,
            g: bg[1] as f64,
            b: bg[2] as f64,
            a: 1.0,
        };

        let (color_view, resolve_target) = if self.msaa_samples > 1 {
            (&t3d.color_view, Some(composite_view))
        } else {
            (composite_view, None)
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pcb3d_scene_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: color_view,
                depth_slice: None,
                resolve_target,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(clear),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &t3d.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // 1. Opaque PCB board mesh (top, bottom, FR-4 edges, plated hole barrels)
        if let Some(mesh) = &self.mesh_gpu
            && mesh.num_indices > 0
        {
            pass.set_pipeline(&self.opaque_pipeline);
            pass.set_bind_group(0, pcb_uniform.0, &[pcb_uniform.1]);
            pass.set_bind_group(1, &maps.pcb_maps_bg, &[]);
            pass.set_vertex_buffer(0, mesh.vbo.slice(..));
            pass.set_index_buffer(mesh.ibo.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..mesh.num_indices, 0, 0..1);
        }

        // 2. Soft ground contact shadow under the board
        pass.set_pipeline(&self.transparent_pipeline);
        pass.set_bind_group(0, shadow_uniform.0, &[shadow_uniform.1]);
        pass.set_bind_group(1, &maps.pcb_maps_bg, &[]);
        pass.set_vertex_buffer(0, self.shadow_vbo.slice(..));
        pass.set_index_buffer(self.shadow_ibo.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..6, 0, 0..1);

        // 3. Exploded inner copper layer sheets (when explode_mm > 0.05)
        if plan.explode_mm > 0.05
            && let Some(mesh) = &self.mesh_gpu
            && mesh.cap_num_indices > 0
        {
            for (idx, &(bg_u, off_u)) in inner_uniforms.iter().enumerate() {
                if let Some(inner_bg) = maps.inner_bgs.get(idx) {
                    pass.set_bind_group(0, bg_u, &[off_u]);
                    pass.set_bind_group(1, inner_bg, &[]);
                    pass.set_vertex_buffer(0, mesh.cap_vbo.slice(..));
                    pass.set_index_buffer(mesh.cap_ibo.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.cap_num_indices, 0, 0..1);
                }
            }
        }
    }
}

/// Computes an orthographic 4x4 matrix mapping `board_rect` to NDC `[-1, 1] x [-1, 1]`.
pub(crate) fn board_ortho_matrix(board_rect: Rect) -> [[f32; 4]; 4] {
    let w = board_rect.width().max(1e-4);
    let h = board_rect.height().max(1e-4);
    let sx = (2.0 / w) as f32;
    let sy = (2.0 / h) as f32;
    let tx = (-(board_rect.min_pos.x + board_rect.max_pos.x) / w) as f32;
    let ty = (-(board_rect.min_pos.y + board_rect.max_pos.y) / h) as f32;
    [
        [sx, 0.0, 0.0, 0.0],
        [0.0, sy, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [tx, ty, 0.0, 1.0],
    ]
}

pub(crate) fn mat4_translate_scale(tx: f32, ty: f32, tz: f32, sx: f32, sy: f32, sz: f32) -> [[f32; 4]; 4] {
    [
        [sx, 0.0, 0.0, 0.0],
        [0.0, sy, 0.0, 0.0],
        [0.0, 0.0, sz, 0.0],
        [tx, ty, tz, 1.0],
    ]
}
