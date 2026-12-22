//! Reverse-Z (`Depth32Float`) physical 3D PCB Model renderer (Altium-style extruded vector
//! traces, exposed metallic pads, translucent cut-window soldermask, silkscreen, and paste).

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use gerber_3d::{ModelMeshBucket, PcbModelData, PcbVertex};
use wgpu::util::DeviceExt;

use crate::pcb3d::mat4_translate_scale;
use crate::renderer::RT_FORMAT;

pub const DEPTH3D_MODEL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Complete per-frame render plan for the physical 3D Model mode.
pub struct Frame3dModelPlan {
    pub viewport_px: [u32; 2],
    pub requested_msaa: u32,
    pub background_color: [f32; 4],

    /// Reverse-Z (`near -> 1.0`, `far -> 0.0`) view-projection matrix.
    pub view_proj_reverse_z: [[f32; 4]; 4],
    pub camera_pos: [f32; 3],

    pub model_rev: u64,
    pub model: Arc<PcbModelData>,
    /// Optional zoomed-in ultra-high-resolution ROI patch `(lod_rev, lod_model)`.
    pub lod_model: Option<(u64, Arc<PcbModelData>)>,

    pub top_soldermask_color: [f32; 4],
    pub bottom_soldermask_color: [f32; 4],
    pub silkscreen_color: [f32; 3],
    pub show_paste: bool,
    pub finish_color: [f32; 3],
    pub finish_roughness: f32,
    pub substrate_color: [f32; 3],
    pub explode_mm: f32,
    pub highlight_uv: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Model3dUniforms {
    pub view_proj: [[f32; 4]; 4],
    pub model: [[f32; 4]; 4],
    pub camera_pos: [f32; 4],
    pub albedo_alpha: [f32; 4],
    pub finish_color: [f32; 4],
    pub mat_params: [f32; 4],
    pub board_params: [f32; 4],
    pub highlight_box: [f32; 4],
    pub roi_clip: [f32; 4],
}

struct GpuBucket {
    vbo: wgpu::Buffer,
    ibo: wgpu::Buffer,
    num_indices: u32,
}

impl GpuBucket {
    fn from_slices(device: &wgpu::Device, label: &str, verts: &[PcbVertex], inds: &[u32]) -> Option<Self> {
        if verts.is_empty() || inds.is_empty() {
            return None;
        }
        let vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::cast_slice(inds),
            usage: wgpu::BufferUsages::INDEX,
        });
        Some(Self {
            vbo,
            ibo,
            num_indices: inds.len() as u32,
        })
    }

    fn from_bucket(device: &wgpu::Device, label: &str, b: &ModelMeshBucket) -> Option<Self> {
        Self::from_slices(device, label, &b.vertices, &b.indices)
    }
}

struct ModelGpuBuffers {
    model_rev: u64,
    substrate: Option<GpuBucket>,
    top_copper: Option<GpuBucket>,
    bottom_copper: Option<GpuBucket>,
    top_pads: Option<GpuBucket>,
    bottom_pads: Option<GpuBucket>,
    top_mask: Option<GpuBucket>,
    bottom_mask: Option<GpuBucket>,
    top_silk: Option<GpuBucket>,
    bottom_silk: Option<GpuBucket>,
    top_paste: Option<GpuBucket>,
    bottom_paste: Option<GpuBucket>,
    inner_copper: Vec<Option<GpuBucket>>,
}

struct Target3dModel {
    width: u32,
    height: u32,
    sample_count: u32,
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
}

pub(crate) struct Pcb3dModelGpuState {
    msaa_samples: u32,
    opaque_pipeline: wgpu::RenderPipeline,
    /// Back-face culled alpha-blended pipeline for translucent soldermask sheets (writes depth).
    mask_blend_pipeline: wgpu::RenderPipeline,
    /// Double-sided transparent pipeline for soft ground shadow (no depth write).
    shadow_pipeline: wgpu::RenderPipeline,
    target: Option<Target3dModel>,
    buffers: Option<ModelGpuBuffers>,
    lod_buffers: Option<ModelGpuBuffers>,
    shadow_vbo: wgpu::Buffer,
    shadow_ibo: wgpu::Buffer,
}

impl Pcb3dModelGpuState {
    pub fn new(
        device: &wgpu::Device,
        uniform_bgl: &wgpu::BindGroupLayout,
        msaa_samples: u32,
    ) -> Self {
        let (opaque_pipeline, mask_blend_pipeline, shadow_pipeline) =
            Self::create_pipelines(device, uniform_bgl, msaa_samples);

        let shadow_verts = [
            PcbVertex { pos: [-0.5, -0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 0.0], kind: 0, _pad: 0 },
            PcbVertex { pos: [0.5, -0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 0.0], kind: 0, _pad: 0 },
            PcbVertex { pos: [0.5, 0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 1.0], kind: 0, _pad: 0 },
            PcbVertex { pos: [-0.5, 0.5, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 1.0], kind: 0, _pad: 0 },
        ];
        let shadow_indices: [u32; 6] = [0, 1, 2, 0, 2, 3];
        let shadow_vbo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_model_shadow_vbo"),
            contents: bytemuck::cast_slice(&shadow_verts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let shadow_ibo = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pcb3d_model_shadow_ibo"),
            contents: bytemuck::cast_slice(&shadow_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        Self {
            msaa_samples,
            opaque_pipeline,
            mask_blend_pipeline,
            shadow_pipeline,
            target: None,
            buffers: None,
            lod_buffers: None,
            shadow_vbo,
            shadow_ibo,
        }
    }

    fn create_pipelines(
        device: &wgpu::Device,
        uniform_bgl: &wgpu::BindGroupLayout,
        msaa_samples: u32,
    ) -> (wgpu::RenderPipeline, wgpu::RenderPipeline, wgpu::RenderPipeline) {
        let sm = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pcb3d_model.wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/pcb3d_model.wgsl").into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pcb3d_model_pl"),
            bind_group_layouts: &[Some(uniform_bgl)],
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

        let make = |label, blend, depth_write, cull, bias| {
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
                // Reverse-Z Depth32Float: GreaterEqual with clear = 0.0 gives sub-micron precision!
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH3D_MODEL_FORMAT,
                    depth_write_enabled: Some(depth_write),
                    depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                    stencil: wgpu::StencilState::default(),
                    bias,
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

        let opaque = make(
            "pcb3d_model_opaque",
            None,
            true,
            Some(wgpu::Face::Back),
            wgpu::DepthBiasState::default(),
        );
        // Tiny positive Reverse-Z depth bias so translucent soldermask cleanly wins coplanar
        // vertical wall ties against copper along shared drill-hole & board-edge contours.
        // `depth_write = false` (standard for translucent alpha-blended passes) ensures the
        // slope-scaled bias never writes into the depth buffer and clips the 15 µm silkscreen
        // drawn on top of the soldermask at oblique viewing angles.
        let mask_blend = make(
            "pcb3d_model_mask_blend",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
            Some(wgpu::Face::Back),
            wgpu::DepthBiasState {
                constant: 4,
                slope_scale: 1.5,
                clamp: 0.0,
            },
        );
        let shadow = make(
            "pcb3d_model_shadow",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
            None,
            wgpu::DepthBiasState::default(),
        );
        (opaque, mask_blend, shadow)
    }

    pub fn ensure_msaa(
        &mut self,
        device: &wgpu::Device,
        uniform_bgl: &wgpu::BindGroupLayout,
        msaa_samples: u32,
    ) {
        if self.msaa_samples != msaa_samples {
            self.msaa_samples = msaa_samples;
            let (op, mb, sh) = Self::create_pipelines(device, uniform_bgl, msaa_samples);
            self.opaque_pipeline = op;
            self.mask_blend_pipeline = mb;
            self.shadow_pipeline = sh;
            self.target = None;
        }
    }

    pub fn ensure_target(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        let recreate = self
            .target
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h || t.sample_count != self.msaa_samples);
        if !recreate {
            return;
        }
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let color_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pcb3d_model_msaa_color"),
            size,
            mip_level_count: 1,
            sample_count: self.msaa_samples,
            dimension: wgpu::TextureDimension::D2,
            format: RT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("pcb3d_model_depth32"),
            size,
            mip_level_count: 1,
            sample_count: self.msaa_samples,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH3D_MODEL_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.target = Some(Target3dModel {
            width: w,
            height: h,
            sample_count: self.msaa_samples,
            color_view: color_tex.create_view(&wgpu::TextureViewDescriptor::default()),
            depth_view: depth_tex.create_view(&wgpu::TextureViewDescriptor::default()),
        });
    }

    fn upload_model_buffers(
        device: &wgpu::Device,
        model_rev: u64,
        m: &PcbModelData,
    ) -> ModelGpuBuffers {
        let inner_copper = m
            .inner_copper
            .iter()
            .enumerate()
            .map(|(i, b)| GpuBucket::from_bucket(device, &format!("pcb3d_model_inner_{i}"), b))
            .collect();

        ModelGpuBuffers {
            model_rev,
            substrate: GpuBucket::from_slices(
                device,
                "pcb3d_model_substrate",
                &m.substrate.vertices,
                &m.substrate.indices,
            ),
            top_copper: GpuBucket::from_bucket(device, "pcb3d_model_top_cu", &m.top_copper),
            bottom_copper: GpuBucket::from_bucket(device, "pcb3d_model_bot_cu", &m.bottom_copper),
            top_pads: GpuBucket::from_bucket(device, "pcb3d_model_top_pads", &m.top_pads),
            bottom_pads: GpuBucket::from_bucket(device, "pcb3d_model_bot_pads", &m.bottom_pads),
            top_mask: GpuBucket::from_bucket(device, "pcb3d_model_top_mask", &m.top_mask),
            bottom_mask: GpuBucket::from_bucket(device, "pcb3d_model_bot_mask", &m.bottom_mask),
            top_silk: GpuBucket::from_bucket(device, "pcb3d_model_top_silk", &m.top_silk),
            bottom_silk: GpuBucket::from_bucket(device, "pcb3d_model_bot_silk", &m.bottom_silk),
            top_paste: GpuBucket::from_bucket(device, "pcb3d_model_top_paste", &m.top_paste),
            bottom_paste: GpuBucket::from_bucket(device, "pcb3d_model_bot_paste", &m.bottom_paste),
            inner_copper,
        }
    }

    pub fn sync_model(&mut self, device: &wgpu::Device, plan: &Frame3dModelPlan) {
        if !self
            .buffers
            .as_ref()
            .is_some_and(|b| b.model_rev == plan.model_rev)
        {
            self.buffers = Some(Self::upload_model_buffers(
                device,
                plan.model_rev,
                &plan.model,
            ));
        }

        match &plan.lod_model {
            Some((lod_rev, lod)) => {
                if !self
                    .lod_buffers
                    .as_ref()
                    .is_some_and(|b| b.model_rev == *lod_rev)
                {
                    self.lod_buffers = Some(Self::upload_model_buffers(device, *lod_rev, lod));
                }
            }
            None => {
                self.lod_buffers = None;
            }
        }
    }

    /// Collects the ordered list of `(pipeline_kind, bucket_tag, use_lod, Model3dUniforms)` draws for this frame.
    pub fn build_draw_uniforms(
        &self,
        plan: &Frame3dModelPlan,
    ) -> Vec<(u8, DrawPart, bool, Model3dUniforms)> {
        let bw = plan.model.board_rect.width().max(1e-3) as f32;
        let bh = plan.model.board_rect.height().max(1e-3) as f32;
        let ex = plan.explode_mm.max(0.0);
        let active_roi = plan.lod_model.as_ref().and_then(|(_, m)| m.roi_centered);

        let make_u = |z_off: f32,
                      albedo_alpha: [f32; 4],
                      metallic: f32,
                      roughness: f32,
                      draw_mode: f32,
                      roi_mode: f32,
                      roi_clip: [f32; 4]| Model3dUniforms {
            view_proj: plan.view_proj_reverse_z,
            model: mat4_translate_scale(0.0, 0.0, z_off, 1.0, 1.0, 1.0),
            camera_pos: [plan.camera_pos[0], plan.camera_pos[1], plan.camera_pos[2], 1.0],
            albedo_alpha,
            finish_color: [
                plan.finish_color[0],
                plan.finish_color[1],
                plan.finish_color[2],
                plan.finish_roughness,
            ],
            mat_params: [metallic, roughness, draw_mode, 0.0],
            board_params: [bw, bh, 0.0, roi_mode],
            highlight_box: plan.highlight_uv,
            roi_clip,
        };

        let bare_cu = [0.84, 0.50, 0.28, 1.0];
        let fin = [plan.finish_color[0], plan.finish_color[1], plan.finish_color[2], 1.0];
        let silk = [
            plan.silkscreen_color[0],
            plan.silkscreen_color[1],
            plan.silkscreen_color[2],
            1.0,
        ];
        let paste = [0.74, 0.76, 0.79, 1.0];
        let sub = [
            plan.substrate_color[0],
            plan.substrate_color[1],
            plan.substrate_color[2],
            1.0,
        ];

        // Z-offsets when exploded: core stays at 0, copper lifts by 0.35*ex, mask by 0.65*ex, silk by 0.90*ex
        let cu_off = ex * 0.35;
        let mask_off = ex * 0.65;
        let silk_off = ex * 0.90;

        let mut draws: Vec<(u8, DrawPart, bool, Model3dUniforms)> = Vec::with_capacity(40);
        let mut push_part = |pl: u8,
                             part: DrawPart,
                             z_off: f32,
                             albedo_alpha: [f32; 4],
                             metallic: f32,
                             roughness: f32,
                             draw_mode: f32| {
            if let Some(roi) = active_roi {
                draws.push((
                    pl,
                    part,
                    false,
                    make_u(z_off, albedo_alpha, metallic, roughness, draw_mode, 1.0, roi),
                ));
                draws.push((
                    pl,
                    part,
                    true,
                    make_u(z_off, albedo_alpha, metallic, roughness, draw_mode, 2.0, roi),
                ));
            } else {
                draws.push((
                    pl,
                    part,
                    false,
                    make_u(
                        z_off,
                        albedo_alpha,
                        metallic,
                        roughness,
                        draw_mode,
                        0.0,
                        [0.0; 4],
                    ),
                ));
            }
        };

        // 1. Opaque FR-4 Substrate Core + Plated/Unplated Drill Barrels
        push_part(0, DrawPart::Substrate, 0.0, sub, 0.0, 0.74, 0.0);

        // 2. Opaque Copper Traces & Pours (covered by soldermask)
        push_part(0, DrawPart::TopCopper, cu_off, bare_cu, 0.88, 0.28, 1.0);
        push_part(0, DrawPart::BottomCopper, -cu_off, bare_cu, 0.88, 0.28, 1.0);

        // 3. Opaque Exposed Metallic Pads (inside mask openings)
        push_part(0, DrawPart::TopPads, cu_off, fin, 0.94, plan.finish_roughness, 1.0);
        push_part(
            0,
            DrawPart::BottomPads,
            -cu_off,
            fin,
            0.94,
            plan.finish_roughness,
            1.0,
        );

        // 4. Exploded Inner Copper Layers (when explode_mm > 0.05)
        let inner_count = plan.model.inner_copper.len().min(6);
        if ex > 0.05 && inner_count > 0 {
            for i in 0..inner_count {
                let frac = (i as f32 + 1.0) / (inner_count as f32 + 1.0);
                let z = plan.model.thickness_mm * 0.5 + ex * 0.35 * frac;
                push_part(0, DrawPart::InnerCopper(i), z, bare_cu, 0.90, 0.26, 1.0);
            }
        }

        // 5. Translucent Top & Bottom Soldermask Sheets (cut-window walls around every pad!)
        if plan.top_soldermask_color[3] > 0.01 {
            push_part(
                1,
                DrawPart::TopMask,
                mask_off,
                plan.top_soldermask_color,
                0.04,
                0.30,
                1.0,
            );
        }
        if plan.bottom_soldermask_color[3] > 0.01 {
            push_part(
                1,
                DrawPart::BottomMask,
                -mask_off,
                plan.bottom_soldermask_color,
                0.04,
                0.30,
                1.0,
            );
        }

        // 6. Opaque Silkscreen (sits cleanly on top of soldermask)
        push_part(0, DrawPart::TopSilk, silk_off, silk, 0.0, 0.80, 1.0);
        push_part(0, DrawPart::BottomSilk, -silk_off, silk, 0.0, 0.80, 1.0);

        // 7. Optional Opaque Solder Paste Bricks
        if plan.show_paste {
            push_part(0, DrawPart::TopPaste, cu_off, paste, 0.76, 0.44, 1.0);
            push_part(0, DrawPart::BottomPaste, -cu_off, paste, 0.76, 0.44, 1.0);
        }

        // 8. Soft Ground Contact Shadow
        let shadow_z = -(plan.model.thickness_mm * 0.5 + 1.8 + ex * 1.1);
        let mut sh_u = make_u(shadow_z, [0.0; 4], 0.0, 1.0, 2.0, 0.0, [0.0; 4]);
        sh_u.model = mat4_translate_scale(0.0, 0.0, shadow_z, bw * 1.28, bh * 1.28, 1.0);
        draws.push((2, DrawPart::Shadow, false, sh_u));

        draws
    }

    pub fn draw_scene<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        composite_view: &wgpu::TextureView,
        plan: &Frame3dModelPlan,
        bound_draws: &[(u8, DrawPart, bool, &'a wgpu::BindGroup, u32)],
    ) {
        let Some(target) = &self.target else {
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
            (&target.color_view, Some(composite_view))
        } else {
            (composite_view, None)
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("pcb3d_model_scene_pass"),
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
                view: &target.depth_view,
                depth_ops: Some(wgpu::Operations {
                    // Reverse-Z clears to 0.0 (far plane)
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        let Some(base_bufs) = &self.buffers else {
            return;
        };

        for &(pl_kind, part, use_lod, bg_u, off_u) in bound_draws {
            let pl = match pl_kind {
                0 => &self.opaque_pipeline,
                1 => &self.mask_blend_pipeline,
                _ => &self.shadow_pipeline,
            };

            if matches!(part, DrawPart::Shadow) {
                pass.set_pipeline(pl);
                pass.set_bind_group(0, bg_u, &[off_u]);
                pass.set_vertex_buffer(0, self.shadow_vbo.slice(..));
                pass.set_index_buffer(self.shadow_ibo.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..6, 0, 0..1);
                continue;
            }

            let bufs = if use_lod {
                let Some(lb) = &self.lod_buffers else {
                    continue;
                };
                lb
            } else {
                base_bufs
            };

            let bucket_opt = match part {
                DrawPart::Substrate => bufs.substrate.as_ref(),
                DrawPart::TopCopper => bufs.top_copper.as_ref(),
                DrawPart::BottomCopper => bufs.bottom_copper.as_ref(),
                DrawPart::TopPads => bufs.top_pads.as_ref(),
                DrawPart::BottomPads => bufs.bottom_pads.as_ref(),
                DrawPart::TopMask => bufs.top_mask.as_ref(),
                DrawPart::BottomMask => bufs.bottom_mask.as_ref(),
                DrawPart::TopSilk => bufs.top_silk.as_ref(),
                DrawPart::BottomSilk => bufs.bottom_silk.as_ref(),
                DrawPart::TopPaste => bufs.top_paste.as_ref(),
                DrawPart::BottomPaste => bufs.bottom_paste.as_ref(),
                DrawPart::InnerCopper(i) => bufs.inner_copper.get(i).and_then(Option::as_ref),
                DrawPart::Shadow => None,
            };

            if let Some(b) = bucket_opt {
                pass.set_pipeline(pl);
                pass.set_bind_group(0, bg_u, &[off_u]);
                pass.set_vertex_buffer(0, b.vbo.slice(..));
                pass.set_index_buffer(b.ibo.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..b.num_indices, 0, 0..1);
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum DrawPart {
    Substrate,
    TopCopper,
    BottomCopper,
    TopPads,
    BottomPads,
    TopMask,
    BottomMask,
    TopSilk,
    BottomSilk,
    TopPaste,
    BottomPaste,
    InnerCopper(usize),
    Shadow,
}
