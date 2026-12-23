use craft_behavior::IconId;
use craft_theme::ControlSize;
use craft_ui::buttons::IconButton;
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Entry, LabelScheme, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::{Divider, Icon, Shade, Text};
use craft_ui::form::{Field, FieldGroup, SliderField, SliderFieldLayout};
use craft_ui::pickers::Select;
use craft_ui::runtime::env::Env;
use craft_ui::style::{Ink, TypeRole, rgba_color};
use egui::{Color32, CornerRadius, FontId, Sense, Stroke, Ui, Vec2, pos2};
use gerber_app::{
    AppCommand, AppState, CurveQuality, MapResolution, OrbitMode, ProjectionMode, SoldermaskPreset,
    SurfaceFinish, Units, View3dMode,
};
use gerber_lib::{
    GerberApertureState, GerberApertureType, GerberInterpolation, GerberPolarity, LayerType,
};

use crate::chrome::craft_color_swatch;
use crate::i18n::{FmtArg, I18n};
use crate::icons::{
    ICON_ADD, ICON_CLOSE, ICON_EYE, ICON_EYE_OFF, ICON_INVERT, ICON_OUTLINE, svg_icon,
};
use crate::web_io::{request_export_stl, request_open_gerber_files};

pub fn layers_panel_ui(ui: &mut Ui, state: &mut AppState, i18n: &I18n) {
    let env = Env::of(ui);
    let colors = &env.tokens.color;
    let accent_fill = rgba_color(colors.accent.fill);
    let text_normal = rgba_color(colors.text.normal);
    let text_muted = rgba_color(colors.text.muted);
    let state_selected = rgba_color(colors.state.selected);
    let state_hover = rgba_color(colors.state.hover);
    let label_size = env.tokens.typography.label.size;
    let mut pending_cmds: Vec<AppCommand> = Vec::new();
    let mut want_open_files = false;
    let mut want_export_stl: Option<(u64, String)> = None;

    // Header bar: layer count + Isolated indicator + Add button
    ui.horizontal(|ui| {
        let count_str = i18n.tr_plural("layers.count", state.layers.len());
        Text::new(count_str)
            .role(TypeRole::Caption)
            .shade(Shade::Muted)
            .show(ui);

        if state.isolate_selected_layer {
            Text::new(i18n.tr_owned("layers.isolated"))
                .role(TypeRole::Caption)
                .tone(craft_theme::variant::Tone::Info)
                .show(ui);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if IconButton::new(IconId::new(ICON_ADD))
                .size(ControlSize::Sm)
                .label(i18n.tr_owned("layers.add.tooltip"))
                .tooltip(i18n.tr_owned("layers.add.tooltip"))
                .show(ui)
                .clicked()
            {
                want_open_files = true;
            }
        });
    });

    Divider::horizontal().show(ui);

    if state.layers.is_empty() {
        ui.add_space(10.0);
        Text::new(i18n.tr_owned("layers.empty_hint"))
            .role(TypeRole::Label)
            .shade(Shade::Muted)
            .show(ui);
        for cmd in pending_cmds {
            state.dispatch(cmd);
        }
        if want_open_files {
            request_open_gerber_files(ui.ctx(), state);
        }
        return;
    }

    let drag_id = ui.make_persistent_id("gerber_layer_drag_id");
    let mut dragged_id: Option<u64> = ui.ctx().data(|d| d.get_temp(drag_id));
    let mut drop_target: Option<(u64, bool)> = None;

    egui::ScrollArea::vertical()
        .id_salt("layers_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;

            // Render layers top-to-bottom matching draw order (topmost layer first)
            for idx in (0..state.layers.len()).rev() {
                let layer_id = state.layers[idx].id;
                let layer_name = state.layers[idx].name.clone();
                let visible = state.layers[idx].visible;
                let invert = state.layers[idx].invert;
                let is_outline = state.layers[idx].is_outline_layer;
                let mut color = state.layers[idx].fill_color;
                let is_selected = state.selected_layer_id == Some(layer_id);

                let row_id = ui.make_persistent_id(("layer_row", layer_id));
                let row_hovered = ui.ctx().data(|d| d.get_temp::<bool>(row_id)).unwrap_or(false);
                let row_bg = if is_selected {
                    state_selected
                } else if row_hovered {
                    state_hover
                } else {
                    Color32::TRANSPARENT
                };

                let frame_resp = egui::Frame::NONE
                    .fill(row_bg)
                    .corner_radius(CornerRadius::same(3))
                    .inner_margin(egui::Margin::symmetric(3, 2))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.horizontal(|ui| {
                            // Eye visibility toggle (thin SVG IconButton)
                            let eye_icon = if visible { ICON_EYE } else { ICON_EYE_OFF };
                            if IconButton::new(IconId::new(eye_icon))
                                .size(ControlSize::Sm)
                                .label(i18n.tr_owned("layers.tooltip.toggle_visibility"))
                                .tooltip(i18n.tr_owned("layers.tooltip.toggle_visibility"))
                                .show(ui)
                                .clicked()
                            {
                                pending_cmds.push(AppCommand::ToggleLayerVisible(layer_id));
                            }

                            // Crisp craft-styled RGBA color swatch
                            if craft_color_swatch(
                                ui,
                                ("layer_color", layer_id),
                                &mut color,
                                true,
                                Vec2::new(20.0, 14.0),
                            ) {
                                pending_cmds.push(AppCommand::SetLayerColor(layer_id, color));
                            }

                            // Layer name label at theme's exact label typography size (11.5 pt Inter)
                            let name_color = if visible { text_normal } else { text_muted };
                            let badge_count = usize::from(is_outline) + usize::from(invert);
                            let badges_w = badge_count as f32 * 16.0;
                            let avail_w = (ui.available_width() - 24.0 - badges_w).max(40.0);
                            let (name_rect, name_resp) = ui.allocate_exact_size(
                                Vec2::new(avail_w, 20.0),
                                Sense::click_and_drag(),
                            );
                            let clip = ui.painter().with_clip_rect(name_rect);
                            clip.text(
                                pos2(name_rect.min.x + 2.0, name_rect.center().y),
                                egui::Align2::LEFT_CENTER,
                                &layer_name,
                                FontId::proportional(label_size),
                                name_color,
                            );

                            if name_resp.clicked() {
                                pending_cmds.push(AppCommand::SelectLayer(Some(layer_id)));
                            }
                            if name_resp.drag_started() {
                                dragged_id = Some(layer_id);
                                ui.ctx().data_mut(|d| d.insert_temp(drag_id, layer_id));
                            }
                            name_resp.context_menu(|ui| {
                                let iso_label = if state.isolate_selected_layer && is_selected {
                                    i18n.tr("layers.ctx.unisolate")
                                } else {
                                    i18n.tr("layers.ctx.isolate")
                                };
                                if ui.button(iso_label).clicked() {
                                    pending_cmds.push(AppCommand::SelectLayer(Some(layer_id)));
                                    pending_cmds.push(AppCommand::ToggleIsolateSelected);
                                    ui.close();
                                }
                                let mut inv_checked = invert;
                                if ui
                                    .checkbox(&mut inv_checked, i18n.tr("layers.ctx.invert"))
                                    .changed()
                                {
                                    pending_cmds.push(AppCommand::ToggleLayerInvert(layer_id));
                                    ui.close();
                                }
                                let mut out_checked = is_outline;
                                if ui
                                    .checkbox(
                                        &mut out_checked,
                                        i18n.tr("layers.ctx.board_outline"),
                                    )
                                    .changed()
                                {
                                    let next = if out_checked { Some(layer_id) } else { None };
                                    pending_cmds.push(AppCommand::SetOutlineLayer(next));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button(i18n.tr("layers.ctx.export_stl")).clicked() {
                                    want_export_stl = Some((layer_id, layer_name.clone()));
                                    ui.close();
                                }
                            });

                            // Thin-stroke craft-ui SVG indicator badges for Board Outline & Inverted
                            if is_outline {
                                Icon::new(svg_icon(ICON_OUTLINE).ink(Ink::Accent))
                                    .size(ControlSize::Sm)
                                    .label(i18n.tr_owned("layers.ctx.board_outline"))
                                    .tooltip(i18n.tr_owned("layers.ctx.board_outline"))
                                    .show(ui);
                            }
                            if invert {
                                let spec = if is_selected {
                                    svg_icon(ICON_INVERT).ink(Ink::Accent)
                                } else {
                                    svg_icon(ICON_INVERT).ink(Ink::Muted)
                                };
                                Icon::new(spec)
                                    .size(ControlSize::Sm)
                                    .label(i18n.tr_owned("layers.ctx.invert"))
                                    .tooltip(i18n.tr_owned("layers.ctx.invert"))
                                    .show(ui);
                            }

                            // Delete layer button (thin SVG IconButton)
                            if IconButton::new(IconId::new(ICON_CLOSE))
                                .size(ControlSize::Sm)
                                .label(i18n.tr_owned("layers.tooltip.remove"))
                                .tooltip(i18n.tr_owned("layers.tooltip.remove"))
                                .show(ui)
                                .clicked()
                            {
                                pending_cmds.push(AppCommand::DeleteLayer(layer_id));
                            }
                        });
                    })
                    .response;

                let is_hov = frame_resp.hovered();
                ui.ctx().data_mut(|d| d.insert_temp(row_id, is_hov));

                // Drag reorder indicator
                if let Some(did) = dragged_id
                    && did != layer_id
                    && let Some(pos) = ui.input(|i| i.pointer.hover_pos())
                    && frame_resp.rect.contains(pos)
                {
                    let before = pos.y < frame_resp.rect.center().y;
                    let y = if before {
                        frame_resp.rect.min.y
                    } else {
                        frame_resp.rect.max.y
                    };
                    ui.painter().line_segment(
                        [
                            pos2(frame_resp.rect.min.x, y),
                            pos2(frame_resp.rect.max.x, y),
                        ],
                        Stroke::new(2.0, accent_fill),
                    );
                    drop_target = Some((layer_id, before));
                }
            }
        });

    if !ui.input(|i| i.pointer.primary_down())
        && let Some(did) = dragged_id
    {
        if let Some((target_id, before)) = drop_target {
            pending_cmds.push(AppCommand::ReorderLayer {
                dragged_id: did,
                target_id,
                before,
            });
        }
        ui.ctx().data_mut(|d| d.remove_temp::<u64>(drag_id));
    }

    for cmd in pending_cmds {
        state.dispatch(cmd);
    }
    if want_open_files {
        request_open_gerber_files(ui.ctx(), state);
    }
    if let Some((lid, lname)) = want_export_stl {
        request_export_stl(state, lid, &lname);
    }
}

pub fn info_panel_ui(ui: &mut Ui, state: &mut AppState, i18n: &I18n) {
    let env = Env::of(ui);
    let colors = &env.tokens.color;
    let sunken = rgba_color(colors.surface.sunken);
    let border = rgba_color(colors.line.border);

    let units = state.settings.units_enum();
    let unit_scale = units.scale();
    let unit_suffix = units.suffix();

    if state.view3d.enabled {
        Text::new("3D Board Appearance")
            .role(TypeRole::BodyStrong)
            .show(ui);
        ui.add_space(4.0);

        let mut mode_3d = state.view3d.settings.mode;
        let mut curve_quality = state.view3d.settings.curve_quality;
        let mut thickness = state.view3d.settings.thickness_mm as f64;
        let mut explode = state.view3d.settings.explode_mm as f64;
        let mut mask_preset = state.view3d.settings.soldermask;
        let mut finish = state.view3d.settings.finish;
        let mut map_res = state.view3d.settings.map_resolution;
        let mut orbit_mode = state.view3d.settings.orbit_mode;
        let mut projection = state.view3d.settings.projection;
        let mut show_paste = state.view3d.settings.show_paste;
        let mut silk_rgba = [
            state.view3d.settings.silkscreen_color[0],
            state.view3d.settings.silkscreen_color[1],
            state.view3d.settings.silkscreen_color[2],
            1.0,
        ];
        let mut fr4_rgba = [
            state.view3d.settings.substrate_color[0],
            state.view3d.settings.substrate_color[1],
            state.view3d.settings.substrate_color[2],
            1.0,
        ];

        let mode_entries: Vec<Entry<View3dMode>> = View3dMode::ALL
            .iter()
            .map(|&m| Entry::new(m, m.label()))
            .collect();
        let curve_entries: Vec<Entry<CurveQuality>> = CurveQuality::ALL
            .iter()
            .map(|&q| Entry::new(q, q.label()))
            .collect();
        let mask_entries: Vec<Entry<SoldermaskPreset>> = SoldermaskPreset::ALL
            .iter()
            .map(|&p| Entry::new(p, p.label()))
            .collect();
        let finish_entries: Vec<Entry<SurfaceFinish>> = SurfaceFinish::ALL
            .iter()
            .map(|&f| Entry::new(f, f.label()))
            .collect();
        let res_entries: Vec<Entry<MapResolution>> = MapResolution::ALL
            .iter()
            .map(|&r| Entry::new(r, r.label()))
            .collect();
        let orbit_entries: Vec<Entry<OrbitMode>> = OrbitMode::ALL
            .iter()
            .map(|&m| Entry::new(m, m.label()))
            .collect();
        let proj_entries: Vec<Entry<ProjectionMode>> = ProjectionMode::ALL
            .iter()
            .map(|&p| Entry::new(p, p.label()))
            .collect();

        let prev_mode = mode_3d;
        let prev_curve = curve_quality;
        let prev_t = thickness;
        let prev_mask = mask_preset;
        let prev_finish = finish;
        let prev_res = map_res;
        let prev_orbit = orbit_mode;
        let prev_proj = projection;

        FieldGroup::new("3D Board Appearance")
            .labels(LabelScheme::Inspector)
            .show(ui, |ui, _| {
                Field::new("3D Mode").show(ui, |ui, _| {
                    Select::new("3D Mode", Bind::bound(&mut mode_3d), &mode_entries).show(ui);
                });
                Field::new("Curve Quality").show(ui, |ui, _| {
                    Select::new("Curve Quality", Bind::bound(&mut curve_quality), &curve_entries)
                        .show(ui);
                });
                Field::new("Orbit Mode").show(ui, |ui, _| {
                    Select::new("Orbit Mode", Bind::bound(&mut orbit_mode), &orbit_entries)
                        .show(ui);
                });
                Field::new("Projection").show(ui, |ui, _| {
                    Select::new("Projection", Bind::bound(&mut projection), &proj_entries)
                        .show(ui);
                });
                if mode_3d == View3dMode::Render {
                    Field::new("Map Resolution").show(ui, |ui, _| {
                        Select::new("Map Resolution", Bind::bound(&mut map_res), &res_entries)
                            .show(ui);
                    });
                }
                Field::new("Thickness (mm)").show(ui, |ui, _| {
                    SliderField::new("Thickness", Bind::bound(&mut thickness), 0.4..=3.2)
                        .layout(SliderFieldLayout::Inline)
                        .step(0.2)
                        .show(ui);
                });
                Field::new("Soldermask").show(ui, |ui, _| {
                    Select::new("Soldermask", Bind::bound(&mut mask_preset), &mask_entries)
                        .show(ui);
                });
                Field::new("Finish").show(ui, |ui, _| {
                    Select::new("Finish", Bind::bound(&mut finish), &finish_entries).show(ui);
                });
                Field::new("Silkscreen").show(ui, |ui, _| {
                    craft_color_swatch(
                        ui,
                        "pcb3d_silk_color",
                        &mut silk_rgba,
                        false,
                        Vec2::new(28.0, 18.0),
                    );
                });
                Field::new("FR-4 Core").show(ui, |ui, _| {
                    craft_color_swatch(
                        ui,
                        "pcb3d_fr4_color",
                        &mut fr4_rgba,
                        false,
                        Vec2::new(28.0, 18.0),
                    );
                });
                Field::new("Solder Paste").show(ui, |ui, _| {
                    Checkbox::new(Bind::bound(&mut show_paste))
                        .label("Show paste")
                        .show(ui);
                });
                Field::new("Explode (mm)").show(ui, |ui, _| {
                    SliderField::new("Explode", Bind::bound(&mut explode), 0.0..=12.0)
                        .layout(SliderFieldLayout::Inline)
                        .step(0.2)
                        .show(ui);
                });
            });

        if mode_3d != prev_mode {
            state.dispatch(AppCommand::Set3dMode(mode_3d));
        }
        if curve_quality != prev_curve {
            state.dispatch(AppCommand::Set3dCurveQuality(curve_quality));
        }
        if (thickness - prev_t).abs() > 1e-3 {
            state.dispatch(AppCommand::Set3dThickness(thickness as f32));
        }
        if mask_preset != prev_mask {
            state.dispatch(AppCommand::Set3dSoldermask(mask_preset));
        }
        if finish != prev_finish {
            state.dispatch(AppCommand::Set3dFinish(finish));
        }
        if map_res != prev_res {
            state.dispatch(AppCommand::Set3dMapResolution(map_res));
        }
        if orbit_mode != prev_orbit {
            state.dispatch(AppCommand::Set3dOrbitMode(orbit_mode));
        }
        if projection != prev_proj {
            state.dispatch(AppCommand::Set3dProjection(projection));
        }
        state.view3d.settings.show_paste = show_paste;
        state.view3d.settings.explode_mm = explode as f32;
        state.view3d.settings.silkscreen_color = [silk_rgba[0], silk_rgba[1], silk_rgba[2]];
        state.view3d.settings.substrate_color = [fr4_rgba[0], fr4_rgba[1], fr4_rgba[2]];

        ui.add_space(8.0);
        Divider::horizontal().show(ui);
        ui.add_space(6.0);
    } else {
        // Recessed Cursor + Measurement Card in crisp craft-ui typography
        egui::Frame::NONE
            .fill(sunken)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                Text::new(i18n.tr_owned("info.cursor"))
                    .role(TypeRole::Caption)
                    .shade(Shade::Muted)
                    .show(ui);
                ui.add_space(2.0);
                let board_pos = state.camera.board_pos_from_viewport_pos(state.mouse_pos);
                let cx = board_pos.x * unit_scale;
                let cy = board_pos.y * unit_scale;
                Text::new(format!("X: {cx:.4} {unit_suffix}"))
                    .role(TypeRole::Mono)
                    .show(ui);
                Text::new(format!("Y: {cy:.4} {unit_suffix}"))
                    .role(TypeRole::Mono)
                    .show(ui);

                if state.measure.line_visible {
                    ui.add_space(4.0);
                    let d = state.measure.end_world.subtract(state.measure.start_world);
                    let dx = d.x * unit_scale;
                    let dy = d.y * unit_scale;
                    let dist = d.length() * unit_scale;
                    Text::new(i18n.tr_fmt(
                        "info.dist",
                        &[FmtArg::Float(dist), FmtArg::Str(unit_suffix)],
                    ))
                    .role(TypeRole::Label)
                    .tone(craft_theme::variant::Tone::Info)
                    .show(ui);
                    Text::new(format!("dX: {dx:.4}   dY: {dy:.4}"))
                        .role(TypeRole::Mono)
                        .shade(Shade::Muted)
                        .show(ui);
                }
            });

        ui.add_space(8.0);
        Divider::horizontal().show(ui);
        ui.add_space(6.0);
    }

    egui::ScrollArea::vertical()
        .id_salt("info_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if !state.view3d.enabled
                && let Some(ent) = state.active_entity()
            {
                Text::new(i18n.tr_owned("info.selected_entity"))
                    .role(TypeRole::BodyStrong)
                    .show(ui);
                ui.add_space(4.0);
                render_entity_info(ui, state, ent, units, i18n);
            } else if let Some(layer) = state.selected_layer() {
                Text::new(i18n.tr_owned("info.selected_layer"))
                    .role(TypeRole::BodyStrong)
                    .show(ui);
                ui.add_space(4.0);
                let sz = layer.file.image.info.extent.size();
                FieldGroup::new(i18n.tr_owned("info.selected_layer"))
                    .labels(LabelScheme::Inspector)
                    .show(ui, |ui, _| {
                        kv(ui, i18n.tr("info.layer.file"), &layer.name);
                        kv(
                            ui,
                            i18n.tr("info.layer.type"),
                            i18n.tr(layer_type_i18n_key(layer.layer_type())),
                        );
                        kv(
                            ui,
                            i18n.tr("info.layer.entities"),
                            &layer.geom.entities.len().to_string(),
                        );
                        kv(
                            ui,
                            i18n.tr("info.layer.size"),
                            &format!(
                                "{:.3} x {:.3} {unit_suffix}",
                                sz.x * unit_scale,
                                sz.y * unit_scale
                            ),
                        );
                    });
            } else if !state.view3d.enabled {
                Text::new(i18n.tr_owned("info.empty_hint_select"))
                    .role(TypeRole::Label)
                    .shade(Shade::Muted)
                    .show(ui);
                ui.add_space(4.0);
                Text::new(i18n.tr_owned("info.empty_hint_measure"))
                    .role(TypeRole::Label)
                    .shade(Shade::Muted)
                    .show(ui);
            }
        });
}

fn kv(ui: &mut Ui, key: &str, value: &str) {
    Field::new(key.to_owned()).value(value).show(ui, |ui, _| {
        Text::new(value.to_string())
            .role(TypeRole::Label)
            .show(ui);
    });
}

fn render_entity_info(
    ui: &mut Ui,
    state: &AppState,
    ent: &gerber_geom::LayerEntity,
    units: Units,
    i18n: &I18n,
) {
    let net = &ent.net;
    let s = units.scale();
    let u = units.suffix();

    let line_num = state
        .selected_layer()
        .and_then(|layer| {
            let idx = (net.entity_id - 1).max(0) as usize;
            layer
                .file
                .entities
                .get(idx)
                .map(|e| e.line_number_begin)
        })
        .unwrap_or(0);

    let id_val = i18n.tr_fmt(
        "info.entity.id_with_line",
        &[FmtArg::Int(net.entity_id as i64), FmtArg::Usize(line_num)],
    );

    let is_region = net.interpolation_method == GerberInterpolation::RegionStart;
    let is_cw = net.interpolation_method == GerberInterpolation::ClockwiseCircular;
    let is_ccw = net.interpolation_method == GerberInterpolation::CounterclockwiseCircular;
    let is_flash = net.aperture_state == GerberApertureState::Flash;
    let is_linear = net.interpolation_method == GerberInterpolation::Linear
        && net.aperture_state == GerberApertureState::On;

    let type_val = if is_region {
        i18n.tr_fmt(
            "info.entity.type.region",
            &[
                FmtArg::Int(net.num_region_points.max(0) as i64),
                FmtArg::Usize(ent.num_contours),
            ],
        )
    } else if is_flash {
        i18n.tr("info.entity.type.flash").to_string()
    } else if is_cw {
        i18n.tr("info.entity.type.arc_cw").to_string()
    } else if is_ccw {
        i18n.tr("info.entity.type.arc_ccw").to_string()
    } else if is_linear {
        i18n.tr("info.entity.type.linear").to_string()
    } else if net.aperture_state == GerberApertureState::On {
        i18n.tr("info.entity.type.draw").to_string()
    } else {
        i18n.tr("info.entity.type.move").to_string()
    };

    let aperture_val = format_aperture(state, net.aperture, units, i18n);

    let polarity = state
        .selected_layer()
        .and_then(|l| l.file.image.levels.get(net.level_idx))
        .map(|lvl| lvl.polarity)
        .unwrap_or(GerberPolarity::Dark);

    FieldGroup::new(i18n.tr_owned("info.selected_entity"))
        .labels(LabelScheme::Inspector)
        .show(ui, |ui, _| {
            kv(ui, i18n.tr("info.entity.entity"), &id_val);
            kv(ui, i18n.tr("info.entity.type"), &type_val);
            if net.aperture > 0 && !is_region {
                kv(ui, i18n.tr("info.entity.aperture"), &aperture_val);
            }
            if is_flash {
                kv(
                    ui,
                    i18n.tr("info.entity.position"),
                    &format!("({:.4}, {:.4}) {u}", net.end.x * s, net.end.y * s),
                );
            } else if is_linear {
                kv(
                    ui,
                    i18n.tr("info.entity.from"),
                    &format!("({:.4}, {:.4}) {u}", net.start.x * s, net.start.y * s),
                );
                kv(
                    ui,
                    i18n.tr("info.entity.to"),
                    &format!("({:.4}, {:.4}) {u}", net.end.x * s, net.end.y * s),
                );
                let len = net.end.subtract(net.start).length() * s;
                kv(ui, i18n.tr("info.entity.length"), &format!("{len:.4} {u}"));
            } else if is_cw || is_ccw {
                let cs = &net.circle_segment;
                kv(
                    ui,
                    i18n.tr("info.entity.center"),
                    &format!("({:.4}, {:.4}) {u}", cs.pos.x * s, cs.pos.y * s),
                );
                kv(
                    ui,
                    i18n.tr("info.entity.radius"),
                    &format!("{:.4} {u}", (cs.size.x * 0.5) * s),
                );
                let sweep = (cs.end_angle - cs.start_angle).abs();
                let ang = i18n.tr_fmt(
                    "info.entity.angles_fmt",
                    &[
                        FmtArg::Float(cs.start_angle),
                        FmtArg::Float(cs.end_angle),
                        FmtArg::Float(sweep),
                    ],
                );
                kv(ui, i18n.tr("info.entity.angles"), &ang);
            }

            let pol = match polarity {
                GerberPolarity::Clear => i18n.tr("info.entity.polarity.clear"),
                _ => i18n.tr("info.entity.polarity.dark"),
            };
            kv(ui, i18n.tr("info.entity.polarity"), pol);
            let b = ent.bounds;
            kv(
                ui,
                i18n.tr("info.entity.bounds"),
                &format!(
                    "({:.3}, {:.3}) - ({:.3}, {:.3}) {u}",
                    b.min_pos.x * s,
                    b.min_pos.y * s,
                    b.max_pos.x * s,
                    b.max_pos.y * s
                ),
            );
        });
}

fn format_aperture(state: &AppState, ap_num: i32, units: Units, i18n: &I18n) -> String {
    let Some(layer) = state.selected_layer() else {
        return format!("D{ap_num}");
    };
    let Some(ap) = layer.file.image.apertures.get(&ap_num) else {
        return format!("D{ap_num}");
    };
    let s = units.scale();
    let u = units.suffix();
    match ap.aperture_type {
        GerberApertureType::Circle => format!(
            "D{ap_num} {}",
            i18n.tr_fmt(
                "info.aperture.circle_diameter",
                &[FmtArg::Float(ap.parameters[0] * s), FmtArg::Str(u)]
            )
        ),
        GerberApertureType::Rectangle => format!(
            "D{ap_num} {}",
            i18n.tr_fmt(
                "info.aperture.rect_size",
                &[
                    FmtArg::Float(ap.parameters[0] * s),
                    FmtArg::Float(ap.parameters[1] * s),
                    FmtArg::Str(u)
                ]
            )
        ),
        GerberApertureType::Oval => format!(
            "D{ap_num} {}",
            i18n.tr_fmt(
                "info.aperture.oval_size",
                &[
                    FmtArg::Float(ap.parameters[0] * s),
                    FmtArg::Float(ap.parameters[1] * s),
                    FmtArg::Str(u)
                ]
            )
        ),
        GerberApertureType::Polygon => format!("D{ap_num} {}", i18n.tr("info.aperture.polygon")),
        GerberApertureType::Macro => {
            if let Some(m) = ap.macro_name.as_deref()
                && !m.is_empty()
            {
                i18n.tr_fmt(
                    "info.aperture.macro",
                    &[FmtArg::Int(ap_num as i64), FmtArg::Str(m)],
                )
            } else {
                format!("D{ap_num} {}", i18n.tr("info.aperture.macro_short"))
            }
        }
        GerberApertureType::Block => format!("D{ap_num} {}", i18n.tr("info.aperture.block")),
        GerberApertureType::None => i18n.tr("info.aperture.none").to_string(),
        _ => format!("D{ap_num} {}", i18n.tr("info.aperture.macro_short")),
    }
}

fn layer_type_i18n_key(lt: LayerType) -> &'static str {
    if lt.is_band(LayerType::UNKNOWN) {
        "layer_type.unknown"
    } else if lt.is_band(LayerType::OTHER) {
        "layer_type.other"
    } else if lt.is_band(LayerType::VCUT) {
        "layer_type.vcut"
    } else if lt.is_band(LayerType::BOARD) {
        "layer_type.board"
    } else if lt.is_band(LayerType::OUTLINE) {
        "layer_type.outline"
    } else if lt.is_band(LayerType::MECHANICAL) {
        "layer_type.mechanical"
    } else if lt.is_band(LayerType::INFO) {
        "layer_type.info"
    } else if lt.is_band(LayerType::KEEPOUT) {
        "layer_type.keepout"
    } else if lt.is_band(LayerType::PADS) {
        "layer_type.pads"
    } else if lt.is_band(LayerType::DRILL) {
        "layer_type.drill"
    } else if lt.is_band(LayerType::PASTE_TOP) {
        "layer_type.paste_top"
    } else if lt.is_band(LayerType::PADS_TOP) {
        "layer_type.pads_top"
    } else if lt.is_band(LayerType::OVERLAY_TOP) {
        "layer_type.overlay_top"
    } else if lt.is_band(LayerType::SOLDERMASK_TOP) {
        "layer_type.soldermask_top"
    } else if lt.is_band(LayerType::DRILL_TOP) {
        "layer_type.drill_top"
    } else if lt.is_band(LayerType::COPPER_TOP) {
        "layer_type.copper_top"
    } else if lt.is_band(LayerType::COPPER_INNER) {
        "layer_type.copper_inner"
    } else if lt.is_band(LayerType::COPPER_BOTTOM) {
        "layer_type.copper_bottom"
    } else if lt.is_band(LayerType::DRILL_BOTTOM) {
        "layer_type.drill_bottom"
    } else if lt.is_band(LayerType::SOLDERMASK_BOTTOM) {
        "layer_type.soldermask_bottom"
    } else if lt.is_band(LayerType::OVERLAY_BOTTOM) {
        "layer_type.overlay_bottom"
    } else if lt.is_band(LayerType::PADS_BOTTOM) {
        "layer_type.pads_bottom"
    } else if lt.is_band(LayerType::PASTE_BOTTOM) {
        "layer_type.paste_bottom"
    } else {
        "layer_type.unclassified"
    }
}
