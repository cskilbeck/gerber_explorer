use std::sync::Arc;

use egui::{CursorIcon, Key, PointerButton, Sense, Ui};
use gerber_app::{
    AppCommand, AppState, Camera3dPreset, MouseDragAction, ProjectionMode, SoldermaskPreset,
    View3dMode,
};
use gerber_geom::entity_flags;
use gerber_gpu::{
    BakeLayerRef, Frame3dModelPlan, Frame3dRenderPlan, FrameRenderPlan, GpuLayerId, LayerDrawCmd,
    LayerSyncEntry, OverlayDrawList, SelectionDrawCmd, viewport_paint_callback,
};
use gerber_lib::{LayerType, Rect, Vec2d};

use crate::web_io::request_open_gerber_files;

const COLOR_AXIS: u32 = 0x8000_0000;
const COLOR_EXTENT: u32 = 0xff00_8080;
const COLOR_ACTIVE_BOUNDS: u32 = 0xff00_ffff;
const COLOR_ZOOM_SELECT_FILL: u32 = 0x40ff_ff00;
const COLOR_ZOOM_SELECT_OUTLINE: u32 = 0x80ff_ffff;
const COLOR_DRAG_TOUCHING_FILL: u32 = 0x4000_ff00;
const COLOR_DRAG_TOUCHING_OUTLINE: u32 = 0x8000_ff00;
const COLOR_DRAG_ENCLOSED_FILL: u32 = 0x4000_80ff;
const COLOR_DRAG_ENCLOSED_OUTLINE: u32 = 0x8000_80ff;
const COLOR_MEASURE: u32 = 0xff00_ffff;

pub fn viewport_ui(
    ui: &mut Ui,
    state: &mut AppState,
    surface_format: wgpu::TextureFormat,
    request_save_settings: &mut bool,
    request_load_settings: &mut bool,
) {
    let avail = ui.available_size();
    let (rect, response) = ui.allocate_exact_size(avail, Sense::click_and_drag());

    if rect.width() < 2.0 || rect.height() < 2.0 {
        return;
    }

    // Do not run camera/input mutations or emit GPU paint callbacks during egui/craft-ui sizing passes
    if ui.is_sizing_pass() {
        return;
    }

    let ppp = ui.ctx().pixels_per_point();
    state
        .camera
        .set_viewport_size(rect.width() as f64, rect.height() as f64);

    // Keyboard shortcuts (only when no text widget is focused and no modal dialog is open)
    let wants_kb = ui.ctx().egui_wants_keyboard_input();
    if !wants_kb && !state.show_close_all_confirm {
        handle_keyboard(ui, state, request_save_settings, request_load_settings);
    }

    if state.view3d.enabled {
        state.ensure_active_3d_geometry();
        handle_3d_pointer(ui, state, rect, &response);
        if state.update_3d_zoom_lod(rect.width(), rect.height()) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(45));
        }
        let vp_w_px = ((rect.width() * ppp).round() as u32).max(1);
        let vp_h_px = ((rect.height() * ppp).round() as u32).max(1);
        let plan = match state.view3d.settings.mode {
            View3dMode::Render => build_frame_3d_render_plan(state, [vp_w_px, vp_h_px], ppp),
            View3dMode::Model => build_frame_3d_model_plan(state, [vp_w_px, vp_h_px], ppp),
        };
        ui.painter()
            .add(viewport_paint_callback(rect, plan, surface_format));
        return;
    }

    let to_vp = |p: egui::Pos2| -> Vec2d {
        Vec2d::new((p.x - rect.min.x) as f64, (rect.max.y - p.y) as f64)
    };

    // Alt key measure mode
    let alt_down = ui.input(|i| i.modifiers.alt);
    state.set_measure_mode(alt_down);

    if response.hovered() && (state.measure.active_mode || state.measure.dragging) {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }

    // Pointer hover / movement
    if let Some(hover_pos) = ui.input(|i| i.pointer.hover_pos())
        && (rect.contains(hover_pos)
            || state.mouse_mode != MouseDragAction::None
            || state.measure.dragging)
    {
        state.on_viewport_pointer_move(to_vp(hover_pos));
    }

    // Pointer button down / up & scroll events
    let events = ui.input(|i| i.events.clone());
    for ev in &events {
        match *ev {
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            } => {
                let btn_idx = match button {
                    PointerButton::Primary => Some(0u8),
                    PointerButton::Secondary => Some(1u8),
                    PointerButton::Middle => Some(2u8),
                    _ => None,
                };
                if let Some(b) = btn_idx {
                    if pressed {
                        if rect.contains(pos) && response.hovered() {
                            state.on_viewport_mouse_down(
                                b,
                                to_vp(pos),
                                modifiers.ctrl || modifiers.command || modifiers.shift,
                            );
                        }
                    } else if state.mouse_mode != MouseDragAction::None || state.measure.dragging {
                        state.on_viewport_mouse_up(b, to_vp(pos));
                    }
                }
            }
            egui::Event::MouseWheel { delta, .. } => {
                if response.hovered()
                    && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
                    && delta.y.abs() > 0.0
                {
                    let notches = if delta.y.abs() > 10.0 {
                        (delta.y / 50.0) as f64
                    } else {
                        delta.y as f64
                    };
                    state.on_viewport_scroll(notches, to_vp(pos));
                }
            }
            egui::Event::Zoom(zoom_factor) => {
                if response.hovered()
                    && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
                    && zoom_factor.is_finite()
                    && zoom_factor > 0.0
                    && (zoom_factor - 1.0).abs() > 1e-4
                {
                    let anchor = state.camera.world_pos_from_viewport_pos(to_vp(pos));
                    state.camera.zoom_anim = false;
                    state.camera.zoom_at_point(anchor, 1.0 / zoom_factor as f64);
                }
            }
            _ => {}
        }
    }

    // Smooth zoom animation step
    if state.camera.tick_zoom_anim() {
        ui.ctx().request_repaint();
    }

    // Build GPU FrameRenderPlan & paint via egui_wgpu custom callback
    let vp_w_px = ((rect.width() * ppp).round() as u32).max(1);
    let vp_h_px = ((rect.height() * ppp).round() as u32).max(1);
    let plan = build_frame_render_plan(state, [vp_w_px, vp_h_px], ppp);
    ui.painter()
        .add(viewport_paint_callback(rect, plan, surface_format));
}

fn handle_3d_pointer(ui: &mut Ui, state: &mut AppState, rect: egui::Rect, response: &egui::Response) {
    let delta = ui.input(|i| i.pointer.delta());
    if response.dragged_by(PointerButton::Primary) {
        if ui.input(|i| i.modifiers.shift) {
            state.view3d.orbit_pivot = None;
            state.view3d.camera.pan(delta.x, delta.y, rect.height());
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        } else {
            let pivot = if let Some(p) = state.view3d.orbit_pivot {
                p
            } else {
                let start_pos = if response.drag_started_by(PointerButton::Primary) {
                    ui.input(|i| i.pointer.press_origin())
                        .or_else(|| response.interact_pointer_pos())
                        .unwrap_or_else(|| rect.center())
                } else {
                    response
                        .interact_pointer_pos()
                        .or_else(|| ui.input(|i| i.pointer.hover_pos()))
                        .unwrap_or_else(|| rect.center())
                };
                let p = state.pick_3d_orbit_pivot(
                    start_pos.x - rect.min.x,
                    start_pos.y - rect.min.y,
                    rect.width(),
                    rect.height(),
                );
                state.view3d.orbit_pivot = Some(p);
                p
            };
            state.view3d.camera.orbit_around(delta.x, delta.y, pivot);
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    } else if response.dragged_by(PointerButton::Secondary)
        || response.dragged_by(PointerButton::Middle)
    {
        state.view3d.orbit_pivot = None;
        state.view3d.camera.pan(delta.x, delta.y, rect.height());
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else {
        state.view3d.orbit_pivot = None;
        if response.clicked_by(PointerButton::Primary)
            && let Some(pos) = response.interact_pointer_pos()
        {
            state.pick_3d_at(
                pos.x - rect.min.x,
                pos.y - rect.min.y,
                rect.width(),
                rect.height(),
            );
        }
    }

    let hover_pos = ui.input(|i| i.pointer.hover_pos());
    let events = ui.input(|i| i.events.clone());
    for ev in &events {
        match *ev {
            egui::Event::MouseWheel { delta, .. }
                if response.hovered() && delta.y.abs() > 0.0 =>
            {
                let notches = if delta.y.abs() > 10.0 {
                    delta.y / 50.0
                } else {
                    delta.y
                };
                if let Some(pos) = hover_pos {
                    state.view3d.camera.zoom_at(
                        notches,
                        pos.x - rect.min.x,
                        pos.y - rect.min.y,
                        rect.width(),
                        rect.height(),
                    );
                } else {
                    state.view3d.camera.zoom(notches);
                }
            }
            egui::Event::Zoom(factor)
                if response.hovered() && factor.is_finite() && factor > 0.0 =>
            {
                if let Some(pos) = hover_pos {
                    state.view3d.camera.zoom_factor_at(
                        1.0 / factor,
                        pos.x - rect.min.x,
                        pos.y - rect.min.y,
                        rect.width(),
                        rect.height(),
                    );
                } else {
                    state.view3d.camera.distance =
                        (state.view3d.camera.distance / factor).clamp(2.5, 8000.0);
                }
            }
            _ => {}
        }
    }
}

fn handle_keyboard(
    ui: &mut Ui,
    state: &mut AppState,
    request_save_settings: &mut bool,
    request_load_settings: &mut bool,
) {
    let mut want_open = false;
    ui.input(|i| {
        let cmd = i.modifiers.command;
        if cmd && i.key_pressed(Key::O) {
            want_open = true;
        } else if cmd && i.key_pressed(Key::S) {
            *request_save_settings = true;
        } else if cmd && i.key_pressed(Key::L) {
            *request_load_settings = true;
        } else if cmd && i.key_pressed(Key::Comma) {
            state.dispatch(AppCommand::TogglePreferences);
        } else if !cmd && !i.modifiers.alt {
            if i.key_pressed(Key::Num3) {
                state.dispatch(AppCommand::Toggle3dView);
            }
            if i.key_pressed(Key::Escape) {
                state.set_active_entity(None);
                state.active_entities.clear();
                state.active_entity_cycle = 0;
                state.view3d.picked_uv = [0.0; 4];
                if let Some(sel_id) = state.selected_layer_id
                    && let Some(layer) = state.layer_by_id_mut(sel_id)
                {
                    layer
                        .geom_mut()
                        .clear_entity_flags(entity_flags::ALL_SELECT);
                    layer.mark_flags_dirty();
                }
                state.measure.line_visible = false;
            }
            if i.key_pressed(Key::F) {
                state.dispatch(AppCommand::FitToViewport);
            }
            if state.view3d.enabled {
                if i.key_pressed(Key::Num1) {
                    state.dispatch(AppCommand::Set3dCameraPreset(Camera3dPreset::Top));
                }
                if i.key_pressed(Key::Num2) {
                    state.dispatch(AppCommand::Set3dCameraPreset(Camera3dPreset::Bottom));
                }
                if i.key_pressed(Key::Num0) {
                    state.dispatch(AppCommand::Set3dCameraPreset(Camera3dPreset::Isometric));
                }
                if i.key_pressed(Key::P) {
                    let next = match state.view3d.settings.projection {
                        ProjectionMode::Perspective => ProjectionMode::Orthographic,
                        ProjectionMode::Orthographic => ProjectionMode::Perspective,
                    };
                    state.dispatch(AppCommand::Set3dProjection(next));
                }
            } else {
                if i.key_pressed(Key::V) {
                    state.dispatch(AppCommand::NextBoardView);
                }
                if i.key_pressed(Key::X) {
                    state.dispatch(AppCommand::ToggleFlipX);
                }
                if i.key_pressed(Key::Y) {
                    state.dispatch(AppCommand::ToggleFlipY);
                }
                if i.key_pressed(Key::W) {
                    state.dispatch(AppCommand::ToggleWireframe);
                }
                if i.key_pressed(Key::A) {
                    state.dispatch(AppCommand::ToggleShowAxes);
                }
                if i.key_pressed(Key::E) {
                    state.dispatch(AppCommand::ToggleShowExtent);
                }
            }
        }
    });
    if want_open {
        request_open_gerber_files(ui.ctx(), state);
    }
}

fn sync_gpu_layers(state: &mut AppState) -> Vec<LayerSyncEntry> {
    state.removed_gpu_layers.clear();
    let mut sync_layers = Vec::with_capacity(state.layers.len());
    for layer in &mut state.layers {
        if layer.gpu_dirty || layer.flags_dirty {
            layer.geom_mut().sync_entity_flags();
            layer.gpu_dirty = false;
            layer.flags_dirty = false;
        }
        sync_layers.push(LayerSyncEntry {
            id: GpuLayerId(layer.id),
            geom_rev: layer.geom_rev,
            flags_rev: layer.flags_rev,
            geom: Arc::clone(&layer.geom),
        });
    }
    sync_layers
}

fn build_frame_3d_render_plan(
    state: &mut AppState,
    viewport_px: [u32; 2],
    stroke_scale: f32,
) -> FrameRenderPlan {
    let sync_layers = sync_gpu_layers(state);
    let outline_layer_id = state.outline_layer_id().map(GpuLayerId);

    let mut top_copper = Vec::new();
    let mut top_mask = Vec::new();
    let mut top_silk = Vec::new();
    let mut top_paste = Vec::new();
    let mut bottom_copper = Vec::new();
    let mut bottom_mask = Vec::new();
    let mut bottom_silk = Vec::new();
    let mut bottom_paste = Vec::new();
    let mut inner_copper = Vec::new();

    for layer in &state.layers {
        if !layer.visible {
            continue;
        }
        let lt = layer.layer_type();
        let entry = BakeLayerRef {
            cmd: LayerDrawCmd {
                id: GpuLayerId(layer.id),
                fill_color: layer.fill_color,
                invert: false,
                batches: Arc::new(layer.geom.batches.clone()),
                has_stencil_regions: layer.geom.has_stencil_regions,
            },
            geom_rev: layer.geom_rev,
        };
        if lt.is_band(LayerType::COPPER_TOP) || lt.is_band(LayerType::PADS_TOP) {
            top_copper.push(entry);
        } else if lt.is_band(LayerType::SOLDERMASK_TOP) {
            top_mask.push(entry);
        } else if lt.is_band(LayerType::OVERLAY_TOP) {
            top_silk.push(entry);
        } else if lt.is_band(LayerType::PASTE_TOP) {
            top_paste.push(entry);
        } else if lt.is_band(LayerType::COPPER_BOTTOM) || lt.is_band(LayerType::PADS_BOTTOM) {
            bottom_copper.push(entry);
        } else if lt.is_band(LayerType::SOLDERMASK_BOTTOM) {
            bottom_mask.push(entry);
        } else if lt.is_band(LayerType::OVERLAY_BOTTOM) {
            bottom_silk.push(entry);
        } else if lt.is_band(LayerType::PASTE_BOTTOM) {
            bottom_paste.push(entry);
        } else if lt.is_band(LayerType::COPPER_INNER) {
            inner_copper.push(entry);
        }
    }

    let has_top_soldermask = !top_mask.is_empty();
    let has_bottom_soldermask = !bottom_mask.is_empty();
    let (top_soldermask_color, bottom_soldermask_color) = state.effective_3d_soldermask_colors();
    let (finish_color, finish_roughness) = state.view3d.settings.finish.material();
    let aspect = viewport_px[0] as f32 / viewport_px[1].max(1) as f32;
    let view_proj = state.view3d.camera.view_proj_matrix(aspect);
    let camera_pos = state.view3d.camera.camera_pos();

    // Subtle dark studio backdrop for 3D PCB rendering
    let studio_bg = [0.11, 0.12, 0.14, 1.0];

    let highlight_uv = if state.active_entity().is_some()
        && state.selected_layer().is_some_and(|l| l.visible)
    {
        state.view3d.picked_uv
    } else {
        [0.0; 4]
    };

    let plan_3d = Arc::new(Frame3dRenderPlan {
        viewport_px,
        requested_msaa: state.settings.multisamples.max(1) as u32,
        background_color: studio_bg,
        view_proj,
        camera_pos,
        mesh_rev: state.view3d.mesh_rev,
        mesh: Arc::clone(&state.view3d.mesh),
        max_map_dim: state.view3d.settings.map_resolution.max_dim(),
        top_soldermask_color,
        has_top_soldermask,
        bottom_soldermask_color,
        has_bottom_soldermask,
        silkscreen_color: state.view3d.settings.silkscreen_color,
        show_paste: state.view3d.settings.show_paste,
        finish_color,
        finish_roughness,
        substrate_color: state.view3d.settings.substrate_color,
        explode_mm: state.view3d.settings.explode_mm,
        highlight_uv,
        outline_layer_id,
        top_copper,
        top_mask,
        top_silk,
        top_paste,
        bottom_copper,
        bottom_mask,
        bottom_silk,
        bottom_paste,
        inner_copper,
    });

    FrameRenderPlan {
        viewport_px,
        stroke_scale,
        world_matrix: state.camera.world_matrix(),
        ortho_screen_matrix: state.camera.ortho_screen_matrix(),
        ppwu: 1.0,
        background_color: studio_bg,
        wireframe: false,
        outline_width: state.settings.outline_width,
        outline_color: state.settings.outline_color.to_array(),
        requested_msaa: state.settings.multisamples.max(1) as u32,
        sync_layers,
        draw_layers: Vec::new(),
        outline_layer_id,
        selection: None,
        overlay: OverlayDrawList::default(),
        mode_3d: Some(plan_3d),
        mode_3d_model: None,
    }
}

fn build_frame_3d_model_plan(
    state: &mut AppState,
    viewport_px: [u32; 2],
    stroke_scale: f32,
) -> FrameRenderPlan {
    let sync_layers = sync_gpu_layers(state);
    let outline_layer_id = state.outline_layer_id().map(GpuLayerId);

    let (mut top_soldermask_color, mut bottom_soldermask_color) =
        state.effective_3d_soldermask_colors();
    // In 3D Model mode, built-in soldermask presets default to translucent (~0.78 alpha) so
    // the physical extruded copper traces underneath read crisply like Altium Designer;
    // "From Layer Color" honors the user's exact layer alpha slider.
    if state.view3d.settings.soldermask != SoldermaskPreset::FromLayer {
        top_soldermask_color[3] = 0.78;
        bottom_soldermask_color[3] = 0.78;
    }

    let (finish_color, finish_roughness) = state.view3d.settings.finish.material();
    let aspect = viewport_px[0] as f32 / viewport_px[1].max(1) as f32;
    let view_proj_reverse_z = state.view3d.camera.view_proj_matrix_reverse_z(aspect);
    let camera_pos = state.view3d.camera.camera_pos();

    let studio_bg = [0.11, 0.12, 0.14, 1.0];

    let highlight_uv = if state.active_entity().is_some()
        && state.selected_layer().is_some_and(|l| l.visible)
    {
        state.view3d.picked_uv
    } else {
        [0.0; 4]
    };

    let plan_model = Arc::new(Frame3dModelPlan {
        viewport_px,
        requested_msaa: state.settings.multisamples.max(1) as u32,
        background_color: studio_bg,
        view_proj_reverse_z,
        camera_pos,
        model_rev: state.view3d.model_rev,
        model: Arc::clone(&state.view3d.model),
        lod_model: state
            .view3d
            .model_lod
            .as_ref()
            .map(|m| (state.view3d.model_lod_rev, Arc::clone(m))),
        top_soldermask_color,
        bottom_soldermask_color,
        silkscreen_color: state.view3d.settings.silkscreen_color,
        show_paste: state.view3d.settings.show_paste,
        finish_color,
        finish_roughness,
        substrate_color: state.view3d.settings.substrate_color,
        explode_mm: state.view3d.settings.explode_mm,
        highlight_uv,
    });

    FrameRenderPlan {
        viewport_px,
        stroke_scale,
        world_matrix: state.camera.world_matrix(),
        ortho_screen_matrix: state.camera.ortho_screen_matrix(),
        ppwu: 1.0,
        background_color: studio_bg,
        wireframe: false,
        outline_width: state.settings.outline_width,
        outline_color: state.settings.outline_color.to_array(),
        requested_msaa: state.settings.multisamples.max(1) as u32,
        sync_layers,
        draw_layers: Vec::new(),
        outline_layer_id,
        selection: None,
        overlay: OverlayDrawList::default(),
        mode_3d: None,
        mode_3d_model: Some(plan_model),
    }
}

fn build_frame_render_plan(
    state: &mut AppState,
    viewport_px: [u32; 2],
    stroke_scale: f32,
) -> FrameRenderPlan {
    let sync_layers = sync_gpu_layers(state);
    let outline_layer_id = state.outline_layer_id().map(GpuLayerId);

    // Use AppState's All/Front/Back visibility filtering & layer Z-ordering
    let ordered_indices = state.ordered_visible_layer_indices();
    let mut draw_layers = Vec::with_capacity(ordered_indices.len());
    for idx in ordered_indices {
        let layer = &state.layers[idx];
        draw_layers.push(LayerDrawCmd {
            id: GpuLayerId(layer.id),
            fill_color: layer.fill_color,
            invert: layer.invert,
            batches: Arc::new(layer.geom.batches.clone()),
            has_stencil_regions: layer.geom.has_stencil_regions,
        });
    }

    let selection = state.selected_layer().and_then(|layer| {
        let mut mask = 0u8;
        for e in &layer.geom.entities {
            mask |= e.flags & entity_flags::ALL_SELECT;
        }
        if mask == 0 {
            None
        } else {
            Some(SelectionDrawCmd {
                id: GpuLayerId(layer.id),
                active_sel_mask: mask,
                has_stencil_regions: layer.geom.has_stencil_regions,
            })
        }
    });

    let overlay = build_overlay(state);
    let world_matrix = state.camera.world_matrix();
    let ortho_screen_matrix = state.camera.ortho_screen_matrix();
    let ppwu = (state.camera.view_scale().x as f32 * stroke_scale).max(1e-6);

    FrameRenderPlan {
        viewport_px,
        stroke_scale,
        world_matrix,
        ortho_screen_matrix,
        ppwu,
        background_color: state.settings.background_color.to_array(),
        wireframe: state.settings.wireframe,
        outline_width: state.settings.outline_width,
        outline_color: state.settings.outline_color.to_array(),
        requested_msaa: state.settings.multisamples.max(1) as u32,
        sync_layers,
        draw_layers,
        outline_layer_id,
        selection,
        overlay,
        mode_3d: None,
        mode_3d_model: None,
    }
}

fn build_overlay(state: &AppState) -> OverlayDrawList {
    let mut ov = OverlayDrawList::default();
    let vp = state.camera.viewport_size;

    // Axes
    if state.settings.show_axes {
        let origin = state
            .camera
            .viewport_pos_from_board_pos(Vec2d::new(0.0, 0.0));
        ov.add_line(
            Vec2d::new(0.0, origin.y),
            Vec2d::new(vp.x, origin.y),
            COLOR_AXIS,
        );
        ov.add_line(
            Vec2d::new(origin.x, 0.0),
            Vec2d::new(origin.x, vp.y),
            COLOR_AXIS,
        );
    }

    // Board extent box
    if state.settings.show_extent && !state.layers.is_empty() {
        let r = state.camera.visible_board_extent;
        let p0 = state.camera.viewport_pos_from_board_pos(r.min_pos);
        let p1 = state.camera.viewport_pos_from_board_pos(r.max_pos);
        ov.add_outline_rect(Rect::from_points(p0, p1).normalize(), COLOR_EXTENT);
    }

    // Active entity bounding box (only when Show Extent is enabled)
    if state.settings.show_extent
        && let Some(ent) = state.active_entity()
    {
        let b = ent.bounds;
        let p0 = state.camera.viewport_pos_from_board_pos(b.min_pos);
        let p1 = state.camera.viewport_pos_from_board_pos(b.max_pos);
        ov.add_outline_rect(Rect::from_points(p0, p1).normalize(), COLOR_ACTIVE_BOUNDS);
    }

    // Drag-select or zoom-select rectangle
    match state.mouse_mode {
        MouseDragAction::ZoomSelect => {
            let r = state.drag_rect.normalize();
            ov.add_rect(r, COLOR_ZOOM_SELECT_FILL);
            ov.add_outline_rect(r, COLOR_ZOOM_SELECT_OUTLINE);
        }
        MouseDragAction::Select => {
            let touching = state.drag_rect.max_pos.x < state.drag_rect.min_pos.x;
            let r = state.drag_rect.normalize();
            if touching {
                ov.add_rect(r, COLOR_DRAG_TOUCHING_FILL);
                ov.add_outline_rect(r, COLOR_DRAG_TOUCHING_OUTLINE);
            } else {
                ov.add_rect(r, COLOR_DRAG_ENCLOSED_FILL);
                ov.add_outline_rect(r, COLOR_DRAG_ENCLOSED_OUTLINE);
            }
        }
        _ => {}
    }

    // Measurement line + crosshairs
    if state.measure.line_visible {
        let a = state
            .camera
            .viewport_pos_from_world_pos(state.measure.start_world);
        let b = state
            .camera
            .viewport_pos_from_world_pos(state.measure.end_world);
        ov.add_line(a, b, COLOR_MEASURE);
        let tick = 5.0;
        for pt in [a, b] {
            ov.add_line(
                Vec2d::new(pt.x - tick, pt.y),
                Vec2d::new(pt.x + tick, pt.y),
                COLOR_MEASURE,
            );
            ov.add_line(
                Vec2d::new(pt.x, pt.y - tick),
                Vec2d::new(pt.x, pt.y + tick),
                COLOR_MEASURE,
            );
        }
    }

    ov
}
