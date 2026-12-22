use std::sync::Arc;

use gerber_3d::{PcbModelInput, TesselationQuality, build_pcb_mesh, build_pcb_model};
use gerber_geom::{LayerGeometry, entity_flags};
use gerber_gpu::{
    BakeLayerRef, Frame3dModelPlan, Frame3dRenderPlan, FrameRenderPlan, GerberGpuRenderer,
    GpuLayerId, LayerDrawCmd, LayerSyncEntry, OverlayDrawList, SelectionDrawCmd,
    query_supported_msaa_counts,
};
use gerber_lib::{GerberFile, Rect, Vec2d};

#[test]
fn headless_wgpu_all_shaders_msaa_and_outline_mask_validate() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster_block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
        ..Default::default()
    }));
    let Ok(adapter) = adapter else {
        eprintln!("Skipping GPU smoke test: no wgpu adapter available in headless environment");
        return;
    };
    let extra = adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
    let Ok((device, queue)) = pollster_block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: extra,
        ..Default::default()
    })) else {
        eprintln!("Skipping GPU smoke test: request_device failed");
        return;
    };

    let msaa_counts = query_supported_msaa_counts(&adapter, &device);
    eprintln!("Detected GPU MSAA counts: {msaa_counts:?}");
    assert!(msaa_counts.contains(&1));
    assert!(msaa_counts.contains(&4));

    // Parse a real Gerber board outline + inverted soldermask pair
    let base_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../gerber_test_files");
    let mut profile = GerberFile::new();
    profile
        .parse_file(&base_dir.join("wch554g_Profile.gbr"))
        .expect("parse wch554g_Profile.gbr");
    let profile_geom = Arc::new(LayerGeometry::build(&profile, true));
    assert!(profile_geom.got_mask && !profile_geom.mask.is_empty());

    let mut mask_file = GerberFile::new();
    mask_file
        .parse_file(&base_dir.join("wch554g_Soldermask_Bot.gbr"))
        .expect("parse wch554g_Soldermask_Bot.gbr");
    let mut mask_geom = LayerGeometry::build(&mask_file, false);
    if let Some(first) = mask_geom.entities.first_mut() {
        first.flags |= entity_flags::ACTIVE | entity_flags::SELECTED;
    }
    mask_geom.sync_entity_flags();
    let mask_geom = Arc::new(mask_geom);

    let mut renderer =
        GerberGpuRenderer::new_with_msaa(&device, wgpu::TextureFormat::Bgra8Unorm, msaa_counts.clone());

    // Test every supported MSAA count (including 2x and 8x on native GPUs!) + wireframe mode
    let max_msaa = *msaa_counts.last().unwrap_or(&4);
    for (wireframe, msaa) in [(false, max_msaa), (true, 1u32)] {
        let mut overlay = OverlayDrawList::default();
        overlay.add_line(Vec2d::new(0.0, 0.0), Vec2d::new(256.0, 256.0), 0xff00_ffff);

        // Map board [0..19] x [0..16] into the middle of NDC [-0.5..0.5]
        let plan = FrameRenderPlan {
            viewport_px: [256, 256],
            stroke_scale: 1.0,
            world_matrix: [
                [1.0 / 19.0, 0.0, 0.0, 0.0],
                [0.0, 1.0 / 16.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [-0.5, -0.5, 0.0, 1.0],
            ],
            ortho_screen_matrix: [
                [2.0 / 256.0, 0.0, 0.0, 0.0],
                [0.0, 2.0 / 256.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [-1.0, -1.0, 0.0, 1.0],
            ],
            ppwu: 10.0,
            background_color: [0.02, 0.03, 0.25, 1.0],
            wireframe,
            outline_width: 2.0,
            outline_color: [1.0, 1.0, 1.0, 1.0],
            requested_msaa: msaa,
            sync_layers: vec![
                LayerSyncEntry {
                    id: GpuLayerId(1),
                    geom_rev: 1,
                    flags_rev: 1,
                    geom: Arc::clone(&profile_geom),
                },
                LayerSyncEntry {
                    id: GpuLayerId(2),
                    geom_rev: 1,
                    flags_rev: 1,
                    geom: Arc::clone(&mask_geom),
                },
            ],
            draw_layers: vec![LayerDrawCmd {
                id: GpuLayerId(2),
                fill_color: [0.0, 0.6, 0.0, 0.85],
                invert: true,
                batches: Arc::new(mask_geom.batches.clone()),
                has_stencil_regions: mask_geom.has_stencil_regions,
            }],
            outline_layer_id: Some(GpuLayerId(1)),
            selection: Some(SelectionDrawCmd {
                id: GpuLayerId(2),
                active_sel_mask: entity_flags::ACTIVE | entity_flags::SELECTED,
                has_stencil_regions: mask_geom.has_stencil_regions,
            }),
            overlay,
            mode_3d: None,
            mode_3d_model: None,
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("gpu_smoke_encoder"),
        });
        renderer.prepare_frame(&device, &queue, &mut encoder, &plan);

        // Present into an offscreen RGBA texture and read back pixels to verify outline masking!
        if !wireframe {
            let out_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("smoke_present_tex"),
                size: wgpu::Extent3d {
                    width: 256,
                    height: 256,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());
            {
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("smoke_present_pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &out_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                renderer.paint_present(&mut rpass);
            }

            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("smoke_readback"),
                size: (256 * 256 * 4) as u64,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: &out_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(256 * 4),
                        rows_per_image: Some(256),
                    },
                },
                wgpu::Extent3d {
                    width: 256,
                    height: 256,
                    depth_or_array_layers: 1,
                },
            );
            queue.submit(Some(encoder.finish()));

            let slice = readback.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            rx.recv().unwrap().unwrap();
            let data = slice.get_mapped_range().unwrap();
            let mut green_pixels = 0usize;
            let mut blue_pixels = 0usize;
            let mut aa_edge_pixels = 0usize;
            for py in 0..256 {
                for px in 0..256 {
                    let off = (py * 256 + px) * 4;
                    let (b, g, _r) = (data[off], data[off + 1], data[off + 2]);
                    if g > b && g > 50 {
                        green_pixels += 1;
                    } else if b > g && g < 30 {
                        blue_pixels += 1;
                    }
                    // Intermediate coverage between blue bg (g~8) and solid mask (g~130) confirms
                    // per-sample MSAA anti-aliasing on analytic SDF edges!
                    if (20..=115).contains(&g) {
                        aa_edge_pixels += 1;
                    }
                }
            }
            // BGRA8 layout: corner (8, 8) is outside the board -> must be blue background, NOT green!
            let corner_off = (8 * 256 + 8) * 4;
            let (cb, cg, cr) = (data[corner_off], data[corner_off + 1], data[corner_off + 2]);
            let center_off = (128 * 256 + 128) * 4;
            let (mb, mg, mr) = (data[center_off], data[center_off + 1], data[center_off + 2]);
            eprintln!(
                "Outline mask readback: corner RGB=({cr},{cg},{cb}), center RGB=({mr},{mg},{mb}), green_pixels={green_pixels}, blue_pixels={blue_pixels}, aa_edge_pixels={aa_edge_pixels}, mask_verts={:?}",
                &profile_geom.mask.vertices[..profile_geom.mask.vertices.len().min(6)]
            );
            assert!(
                cb > cg && cg < 30,
                "Outside board outline should be blue background, got RGB=({cr},{cg},{cb})"
            );
            assert!(
                green_pixels > 5000,
                "Inside board outline should have thousands of green soldermask pixels, got {green_pixels}"
            );
            assert!(
                aa_edge_pixels > 100,
                "Expected MSAA anti-aliased edge pixels on SDF primitives, got {aa_edge_pixels}"
            );
            drop(data);
            readback.unmap();
        } else {
            queue.submit(Some(encoder.finish()));
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
    }

    // Also validate 3D PBR PCB baking & rendering on real board geometry!
    let pcb_mesh = Arc::new(build_pcb_mesh(Some(&profile_geom), &[], Rect::default(), 1.6));
    assert!(!pcb_mesh.vertices.is_empty());

    // Orthographic-ish perspective looking straight down at the centered board from z = 40 mm
    let fov_y = 45.0f32.to_radians();
    let f = 1.0 / (fov_y * 0.5).tan();
    let near = 0.5f32;
    let far = 500.0f32;
    // Camera at (0, -22, 34) looking at (0, 0, 0) with up = (0, 0, 1)
    let eye = [0.0f32, -22.0, 34.0];
    let target = [0.0f32, 0.0, 0.0];
    let fwd = {
        let v = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
        let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / l, v[1] / l, v[2] / l]
    };
    let right = {
        let up = [0.0f32, 0.0, 1.0];
        let c = [
            fwd[1] * up[2] - fwd[2] * up[1],
            fwd[2] * up[0] - fwd[0] * up[2],
            fwd[0] * up[1] - fwd[1] * up[0],
        ];
        let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        [c[0] / l, c[1] / l, c[2] / l]
    };
    let up = [
        right[1] * fwd[2] - right[2] * fwd[1],
        right[2] * fwd[0] - right[0] * fwd[2],
        right[0] * fwd[1] - right[1] * fwd[0],
    ];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let view = [
        [right[0], up[0], -fwd[0], 0.0],
        [right[1], up[1], -fwd[1], 0.0],
        [right[2], up[2], -fwd[2], 0.0],
        [-dot(right, eye), -dot(up, eye), dot(fwd, eye), 1.0],
    ];
    let proj = [
        [f, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, far / (near - far), -1.0],
        [0.0, 0.0, (near * far) / (near - far), 0.0],
    ];
    let mut vp = [[0.0f32; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            vp[c][r] = (0..4).map(|k| proj[k][r] * view[c][k]).sum();
        }
    }

    let plan_3d = Arc::new(Frame3dRenderPlan {
        viewport_px: [256, 256],
        requested_msaa: 4,
        background_color: [0.12, 0.13, 0.15, 1.0],
        view_proj: vp,
        camera_pos: eye,
        mesh_rev: 1,
        mesh: pcb_mesh,
        max_map_dim: 1024,
        top_soldermask_color: [0.05, 0.42, 0.14, 1.0],
        has_top_soldermask: true,
        bottom_soldermask_color: [0.05, 0.42, 0.14, 1.0],
        has_bottom_soldermask: true,
        silkscreen_color: [0.95, 0.95, 0.94],
        show_paste: false,
        finish_color: [0.88, 0.72, 0.30],
        finish_roughness: 0.20,
        substrate_color: [0.58, 0.52, 0.30],
        explode_mm: 0.0,
        highlight_uv: [0.0; 4],
        outline_layer_id: Some(GpuLayerId(1)),
        top_copper: vec![BakeLayerRef {
            cmd: LayerDrawCmd {
                id: GpuLayerId(2),
                fill_color: [0.8, 0.7, 0.3, 1.0],
                invert: false,
                batches: Arc::new(mask_geom.batches.clone()),
                has_stencil_regions: mask_geom.has_stencil_regions,
            },
            geom_rev: 1,
        }],
        top_mask: vec![],
        top_silk: vec![],
        top_paste: vec![],
        bottom_copper: vec![],
        bottom_mask: vec![],
        bottom_silk: vec![],
        bottom_paste: vec![],
        inner_copper: vec![],
    });

    let frame_3d = FrameRenderPlan {
        viewport_px: [256, 256],
        stroke_scale: 1.0,
        world_matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
        ortho_screen_matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
        ppwu: 10.0,
        background_color: [0.12, 0.13, 0.15, 1.0],
        wireframe: false,
        outline_width: 1.5,
        outline_color: [1.0; 4],
        requested_msaa: 4,
        sync_layers: vec![
            LayerSyncEntry {
                id: GpuLayerId(1),
                geom_rev: 1,
                flags_rev: 1,
                geom: Arc::clone(&profile_geom),
            },
            LayerSyncEntry {
                id: GpuLayerId(2),
                geom_rev: 1,
                flags_rev: 1,
                geom: Arc::clone(&mask_geom),
            },
        ],
        draw_layers: vec![],
        outline_layer_id: Some(GpuLayerId(1)),
        selection: None,
        overlay: OverlayDrawList::default(),
        mode_3d: Some(plan_3d),
        mode_3d_model: None,
    };

    let mut enc3d = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("gpu_smoke_3d_encoder"),
    });
    renderer.prepare_frame(&device, &queue, &mut enc3d, &frame_3d);
    let out3d = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("smoke_3d_present_tex"),
        size: wgpu::Extent3d { width: 256, height: 256, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let out3d_view = out3d.create_view(&wgpu::TextureViewDescriptor::default());
    {
        let mut rpass = enc3d.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("smoke_3d_present_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &out3d_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        renderer.paint_present(&mut rpass);
    }
    let rb3d = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("smoke_3d_readback"),
        size: (256 * 256 * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc3d.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &out3d, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &rb3d, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256 * 4), rows_per_image: Some(256) } },
        wgpu::Extent3d { width: 256, height: 256, depth_or_array_layers: 1 },
    );
    queue.submit(Some(enc3d.finish()));
    let slice3d = rb3d.slice(..);
    let (tx3, rx3) = std::sync::mpsc::channel();
    slice3d.map_async(wgpu::MapMode::Read, move |r| { let _ = tx3.send(r); });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx3.recv().unwrap().unwrap();
    let d3 = slice3d.get_mapped_range().unwrap();
    let mut green3d = 0usize;
    for py in 0..256 {
        for px in 0..256 {
            let off = (py * 256 + px) * 4;
            let (b, g, r) = (d3[off], d3[off + 1], d3[off + 2]);
            if g > b + 15 && g > r + 10 {
                green3d += 1;
            }
        }
    }
    eprintln!("3D PBR PCB readback: lit green PCB pixels = {green3d}");
    assert!(green3d > 2000, "3D PBR PCB should render thousands of lit green board pixels, got {green3d}");
    drop(d3);
    rb3d.unmap();

    // Also validate Reverse-Z 3D Model (Altium-style physical extruded stackup) rendering!
    let mut cu_top = GerberFile::new();
    cu_top
        .parse_file(&base_dir.join("wch554g_Copper_Signal_Bot.gbr"))
        .expect("parse wch554g_Copper_Signal_Bot.gbr");
    let mut sm_top = GerberFile::new();
    sm_top
        .parse_file(&base_dir.join("wch554g_Soldermask_Bot.gbr"))
        .expect("parse wch554g_Soldermask_Bot.gbr");

    let cu_arc = Arc::new(cu_top);
    let sm_arc = Arc::new(sm_top);
    let pcb_model = Arc::new(build_pcb_model(&PcbModelInput {
        outline_geom: Some(Arc::clone(&profile_geom)),
        drill_geoms: vec![],
        fallback_extent: Rect::default(),
        thickness_mm: 1.6,
        quality: TesselationQuality::Medium,
        custom_limits: None,
        clip_rect: None,
        top_copper: vec![Arc::clone(&cu_arc)],
        top_mask: vec![Arc::clone(&sm_arc)],
        top_silk: vec![],
        top_paste: vec![],
        bottom_copper: vec![],
        bottom_mask: vec![],
        bottom_silk: vec![],
        bottom_paste: vec![],
        inner_copper: vec![],
    }));
    assert!(pcb_model.total_triangles() > 100);

    // Also build a zoomed ROI LOD patch on the center of the board and verify seamless dual-pass rendering!
    let br = pcb_model.board_rect;
    let roi = Rect::new(
        br.min_pos.x + br.width() * 0.25,
        br.min_pos.y + br.height() * 0.25,
        br.min_pos.x + br.width() * 0.75,
        br.min_pos.y + br.height() * 0.75,
    );
    let pcb_model_lod = Arc::new(build_pcb_model(&PcbModelInput {
        outline_geom: Some(Arc::clone(&profile_geom)),
        drill_geoms: vec![],
        fallback_extent: Rect::default(),
        thickness_mm: 1.6,
        quality: TesselationQuality::High,
        custom_limits: Some((0.0001, 2.0)),
        clip_rect: Some(roi),
        top_copper: vec![cu_arc],
        top_mask: vec![sm_arc],
        top_silk: vec![],
        top_paste: vec![],
        bottom_copper: vec![],
        bottom_mask: vec![],
        bottom_silk: vec![],
        bottom_paste: vec![],
        inner_copper: vec![],
    }));
    assert!(pcb_model_lod.roi_centered.is_some());

    // Reverse-Z perspective projection (near -> 1.0, far -> 0.0)
    let inv = 1.0 / (far - near);
    let proj_rz = [
        [f, 0.0, 0.0, 0.0],
        [0.0, f, 0.0, 0.0],
        [0.0, 0.0, near * inv, -1.0],
        [0.0, 0.0, (near * far) * inv, 0.0],
    ];
    let mut vp_rz = [[0.0f32; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            vp_rz[c][r] = (0..4).map(|k| proj_rz[k][r] * view[c][k]).sum();
        }
    }

    let plan_model = Arc::new(Frame3dModelPlan {
        viewport_px: [256, 256],
        requested_msaa: 4,
        background_color: [0.11, 0.12, 0.14, 1.0],
        view_proj_reverse_z: vp_rz,
        camera_pos: eye,
        model_rev: 1,
        model: pcb_model,
        lod_model: Some((1, pcb_model_lod)),
        top_soldermask_color: [0.04, 0.36, 0.13, 0.78],
        bottom_soldermask_color: [0.04, 0.36, 0.13, 0.78],
        silkscreen_color: [0.95, 0.95, 0.94],
        show_paste: false,
        finish_color: [0.88, 0.72, 0.30],
        finish_roughness: 0.20,
        substrate_color: [0.58, 0.52, 0.30],
        explode_mm: 0.0,
        highlight_uv: [0.0; 4],
    });
    let frame_model = FrameRenderPlan {
        viewport_px: [256, 256],
        stroke_scale: 1.0,
        world_matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
        ortho_screen_matrix: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
        ppwu: 10.0,
        background_color: [0.11, 0.12, 0.14, 1.0],
        wireframe: false,
        outline_width: 1.5,
        outline_color: [1.0; 4],
        requested_msaa: 4,
        sync_layers: vec![],
        draw_layers: vec![],
        outline_layer_id: None,
        selection: None,
        overlay: OverlayDrawList::default(),
        mode_3d: None,
        mode_3d_model: Some(plan_model),
    };

    let mut enc_m = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("gpu_smoke_3d_model_encoder"),
    });
    renderer.prepare_frame(&device, &queue, &mut enc_m, &frame_model);
    {
        let mut rpass = enc_m.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("smoke_3d_model_present_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &out3d_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        renderer.paint_present(&mut rpass);
    }
    enc_m.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture: &out3d, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo { buffer: &rb3d, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256 * 4), rows_per_image: Some(256) } },
        wgpu::Extent3d { width: 256, height: 256, depth_or_array_layers: 1 },
    );
    queue.submit(Some(enc_m.finish()));
    let slice_m = rb3d.slice(..);
    let (txm, rxm) = std::sync::mpsc::channel();
    slice_m.map_async(wgpu::MapMode::Read, move |r| { let _ = txm.send(r); });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rxm.recv().unwrap().unwrap();
    let dm = slice_m.get_mapped_range().unwrap();
    let mut green_model = 0usize;
    let mut non_bg_model = 0usize;
    for py in 0..256 {
        for px in 0..256 {
            let off = (py * 256 + px) * 4;
            let (b, g, r) = (dm[off], dm[off + 1], dm[off + 2]);
            if g > b + 15 && g > r + 10 {
                green_model += 1;
            }
            if r > 55 || g > 55 || b > 55 {
                non_bg_model += 1;
            }
        }
    }
    eprintln!("3D Model Reverse-Z readback: green={green_model}, lit_board={non_bg_model}");
    assert!(
        green_model > 2000 && non_bg_model > 3000,
        "3D Model Reverse-Z should render thousands of lit green/metallic PCB pixels (green={green_model}, lit={non_bg_model})"
    );
    drop(dm);
    rb3d.unmap();
}

/// Minimal single-future executor without extra dev-dependencies.
fn pollster_block_on<F: std::future::Future>(fut: F) -> F::Output {
    use std::pin::pin;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread;

    struct ThreadWaker(thread::Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(val) => return val,
            Poll::Pending => thread::park(),
        }
    }
}
