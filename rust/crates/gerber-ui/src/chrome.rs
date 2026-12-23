use craft_theme::Variant;
use craft_ui::bars::{Bar, BarKind};
use craft_ui::buttons::{Button, ToggleButton};
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _, Sizing};
use craft_ui::dialog::Dialog;
use craft_ui::display::{Divider, Shade, Text};
use craft_ui::form::{Field, FieldGroup, SliderField, SliderFieldLayout};
use craft_ui::menu::{Menu, MenuBar, MenuItem, MenuTitle};
use craft_ui::pickers::Select;
use craft_ui::runtime::env::Env;
use craft_ui::sections::{DialogRole, FooterButton};
use craft_ui::shell::{Title, TitleBar};
use craft_ui::style::{TypeRole, rgba_color};
use egui::{
    Color32, CornerRadius, Popup, PopupCloseBehavior, Sense, Stroke, Ui, Vec2, ViewportCommand,
    pos2,
};
use gerber_app::{
    AppCommand, AppState, BoardView, Camera3dPreset, OrbitMode, ProjectionMode, SoldermaskPreset,
    SurfaceFinish, ThemePreference, Units, View3dMode,
};

use crate::i18n::{FmtArg, I18n, SUPPORTED_LOCALES};
use crate::icons::{
    ICON_CLEAR, ICON_EXPORT, ICON_FIT, ICON_FLIP_X, ICON_FLIP_Y, ICON_OPEN, ICON_SETTINGS,
    ICON_WIREFRAME, svg_icon,
};
use crate::web_io::{
    request_export_glb, request_export_step, request_load_settings, request_open_gerber_files,
    request_save_settings, sample_pcb_files,
};

/// Integrated PhotoCraft-style dark title bar containing the menu bar on the left,
/// document/app title in the center, and native-styled window captions on the right.
pub fn title_bar_ui(
    ui: &mut Ui,
    app_title: &str,
    state: &mut AppState,
    i18n: &I18n,
    supported_msaa: &[u32],
) {
    let title_str = match state.selected_layer() {
        Some(layer) => format!("{app_title} — {}", layer.name),
        None => app_title.to_string(),
    };

    let out = TitleBar::new().show_titled(
        ui,
        Title::new(title_str),
        |ui, _| {
            menu_bar_ui(ui, state, i18n, supported_msaa);
        },
        |_, _| {},
    );

    if out.close_requested {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
}

pub fn menu_bar_ui(ui: &mut Ui, state: &mut AppState, i18n: &I18n, supported_msaa: &[u32]) {
    let mut file_cmds: Vec<AppCommand> = Vec::new();
    let mut view_cmds: Vec<AppCommand> = Vec::new();
    let mut want_open_files = false;
    let mut want_save_settings = false;
    let mut want_load_settings = false;
    let mut want_export_glb = false;
    let mut want_export_step = false;
    let mut want_close_all_confirm = false;
    #[cfg(not(target_arch = "wasm32"))]
    let mut want_exit = false;

    let has_layers = !state.layers.is_empty();
    let is_3d_model = state.view3d.enabled && state.view3d.settings.mode == View3dMode::Model;
    let board_view = state.settings.board_view_enum();
    let units = state.settings.units_enum();
    let theme = ThemePreference::from_i32(state.settings.theme);
    let msaa = state.settings.multisamples;
    let cur_lang = state.settings.language.clone();
    let flip_x = state.camera.flip_xy.x < 0.0;
    let flip_y = state.camera.flip_xy.y < 0.0;
    let wireframe = state.settings.wireframe;
    let show_axes = state.settings.show_axes;
    let show_extent = state.settings.show_extent;
    let show_toolbar = state.settings.view_toolbar;

    let file_label = format!("&{}", i18n.tr("menu.file"));
    let view_label = format!("&{}", i18n.tr("menu.view"));

    let titles = vec![
        MenuTitle::new(file_label, |ui| {
            if MenuItem::new(i18n.tr_owned("menu.file.open"))
                .shortcut("Ctrl+O")
                .show(ui)
                .ran
            {
                want_open_files = true;
            }
            if MenuItem::new("Load Sample PCB").show(ui).ran {
                file_cmds.push(AppCommand::OpenMemoryFiles(sample_pcb_files()));
            }
            Divider::horizontal().show(ui);
            if MenuItem::new(i18n.tr_owned("menu.file.save_settings"))
                .shortcut("Ctrl+S")
                .show(ui)
                .ran
            {
                want_save_settings = true;
            }
            if MenuItem::new(i18n.tr_owned("menu.file.load_settings"))
                .shortcut("Ctrl+L")
                .show(ui)
                .ran
            {
                want_load_settings = true;
            }
            Divider::horizontal().show(ui);
            if MenuItem::new("Export 3D Board (GLB)...")
                .enabled(has_layers)
                .show(ui)
                .ran
            {
                want_export_glb = true;
            }
            if MenuItem::new("Export 3D Model (STEP)...")
                .enabled(has_layers && is_3d_model)
                .show(ui)
                .ran
            {
                want_export_step = true;
            }
            Divider::horizontal().show(ui);
            if MenuItem::new(i18n.tr_owned("menu.file.close_all"))
                .enabled(has_layers)
                .show(ui)
                .ran
            {
                want_close_all_confirm = true;
            }
            Divider::horizontal().show(ui);
            if MenuItem::new(i18n.tr_owned("menu.file.preferences"))
                .shortcut("Ctrl+,")
                .show(ui)
                .ran
            {
                file_cmds.push(AppCommand::TogglePreferences);
            }
            #[cfg(not(target_arch = "wasm32"))]
            {
                Divider::horizontal().show(ui);
                if MenuItem::new(i18n.tr_owned("menu.file.exit"))
                    .shortcut("Alt+F4")
                    .show(ui)
                    .ran
                {
                    want_exit = true;
                }
            }
        }),
        MenuTitle::new(view_label, |ui| {
            if MenuItem::new(i18n.tr_owned("menu.view.fit"))
                .shortcut("F")
                .enabled(has_layers)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::FitToViewport);
            }
            Divider::horizontal().show(ui);

            Menu::submenu_row(ui, i18n.tr_owned("menu.view.board_side"), |ui, _| {
                if MenuItem::new(i18n.tr_owned("menu.view.board_side.all"))
                    .check(board_view == BoardView::All)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetBoardView(BoardView::All));
                }
                if MenuItem::new(i18n.tr_owned("menu.view.board_side.front"))
                    .check(board_view == BoardView::Top)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetBoardView(BoardView::Top));
                }
                if MenuItem::new(i18n.tr_owned("menu.view.board_side.back"))
                    .check(board_view == BoardView::Bottom)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetBoardView(BoardView::Bottom));
                }
            });

            if MenuItem::new(i18n.tr_owned("menu.view.flip_x"))
                .shortcut("X")
                .check(flip_x)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::ToggleFlipX);
            }
            if MenuItem::new(i18n.tr_owned("menu.view.flip_y"))
                .shortcut("Y")
                .check(flip_y)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::ToggleFlipY);
            }
            if MenuItem::new(i18n.tr_owned("menu.view.wireframe"))
                .shortcut("W")
                .check(wireframe)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::ToggleWireframe);
            }
            if MenuItem::new("3D Board View")
                .shortcut("3")
                .check(state.view3d.enabled)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::Toggle3dView);
            }
            if state.view3d.enabled {
                Menu::submenu_row(ui, "3D Camera", |ui, _| {
                    if MenuItem::new("3D Render (PBR Textures)")
                        .check(state.view3d.settings.mode == View3dMode::Render)
                        .show(ui)
                        .ran
                    {
                        view_cmds.push(AppCommand::Set3dMode(View3dMode::Render));
                    }
                    if MenuItem::new("3D Model (Physical Geometry)")
                        .check(state.view3d.settings.mode == View3dMode::Model)
                        .show(ui)
                        .ran
                    {
                        view_cmds.push(AppCommand::Set3dMode(View3dMode::Model));
                    }
                    Divider::horizontal().show(ui);
                    if MenuItem::new("Isometric").shortcut("0").show(ui).ran {
                        view_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::Isometric));
                    }
                    if MenuItem::new("Top").shortcut("1").show(ui).ran {
                        view_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::Top));
                    }
                    if MenuItem::new("Bottom").shortcut("2").show(ui).ran {
                        view_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::Bottom));
                    }
                    if MenuItem::new("Front Edge").show(ui).ran {
                        view_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::FrontEdge));
                    }
                    Divider::horizontal().show(ui);
                    if MenuItem::new("Turntable Orbit")
                        .check(state.view3d.settings.orbit_mode == OrbitMode::Turntable)
                        .show(ui)
                        .ran
                    {
                        view_cmds.push(AppCommand::Set3dOrbitMode(OrbitMode::Turntable));
                    }
                    if MenuItem::new("Freeform Orbit")
                        .check(state.view3d.settings.orbit_mode == OrbitMode::Freeform)
                        .show(ui)
                        .ran
                    {
                        view_cmds.push(AppCommand::Set3dOrbitMode(OrbitMode::Freeform));
                    }
                    Divider::horizontal().show(ui);
                    if MenuItem::new("Perspective")
                        .shortcut("P")
                        .check(state.view3d.settings.projection == ProjectionMode::Perspective)
                        .show(ui)
                        .ran
                    {
                        view_cmds.push(AppCommand::Set3dProjection(ProjectionMode::Perspective));
                    }
                    if MenuItem::new("Orthographic")
                        .shortcut("P")
                        .check(state.view3d.settings.projection == ProjectionMode::Orthographic)
                        .show(ui)
                        .ran
                    {
                        view_cmds.push(AppCommand::Set3dProjection(ProjectionMode::Orthographic));
                    }
                });
            }
            Divider::horizontal().show(ui);
            if MenuItem::new(i18n.tr_owned("menu.view.show_axes"))
                .shortcut("A")
                .check(show_axes)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::ToggleShowAxes);
            }
            if MenuItem::new(i18n.tr_owned("menu.view.show_extent"))
                .shortcut("E")
                .check(show_extent)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::ToggleShowExtent);
            }
            if MenuItem::new(i18n.tr_owned("menu.view.toolbar"))
                .check(show_toolbar)
                .show(ui)
                .ran
            {
                view_cmds.push(AppCommand::ToggleToolbar);
            }
            Divider::horizontal().show(ui);

            Menu::submenu_row(ui, i18n.tr_owned("menu.view.units"), |ui, _| {
                if MenuItem::new(i18n.tr_owned("menu.view.units.mm"))
                    .check(units == Units::Mm)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetUnits(Units::Mm));
                }
                if MenuItem::new(i18n.tr_owned("menu.view.units.inch"))
                    .check(units == Units::Inch)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetUnits(Units::Inch));
                }
            });

            Menu::submenu_row(ui, i18n.tr_owned("menu.view.anti_aliasing"), |ui, _| {
                for &s in supported_msaa {
                    let s_i32 = s as i32;
                    let lbl = i18n.tr_fmt("prefs.msaa_fmt", &[FmtArg::Int(s as i64)]);
                    if MenuItem::new(lbl).check(msaa == s_i32).show(ui).ran {
                        view_cmds.push(AppCommand::SetMsaa(s_i32));
                    }
                }
            });

            Menu::submenu_row(ui, i18n.tr_owned("menu.view.theme"), |ui, _| {
                if MenuItem::new(i18n.tr_owned("menu.view.theme.system"))
                    .check(theme == ThemePreference::System)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetTheme(ThemePreference::System));
                }
                if MenuItem::new(i18n.tr_owned("menu.view.theme.dark"))
                    .check(theme == ThemePreference::Dark)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetTheme(ThemePreference::Dark));
                }
                if MenuItem::new(i18n.tr_owned("menu.view.theme.light"))
                    .check(theme == ThemePreference::Light)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetTheme(ThemePreference::Light));
                }
            });

            Menu::submenu_row(ui, i18n.tr_owned("menu.view.language"), |ui, _| {
                let is_sys = cur_lang.is_empty() || cur_lang.eq_ignore_ascii_case("system");
                if MenuItem::new(i18n.tr_owned("menu.view.language.system"))
                    .check(is_sys)
                    .show(ui)
                    .ran
                {
                    view_cmds.push(AppCommand::SetLanguage("system".to_string()));
                }
                Divider::horizontal().show(ui);
                for loc in SUPPORTED_LOCALES {
                    if MenuItem::new(loc.native_name)
                        .check(cur_lang == loc.code)
                        .show(ui)
                        .ran
                    {
                        view_cmds.push(AppCommand::SetLanguage(loc.code.to_string()));
                    }
                }
            });
        }),
    ];
    MenuBar::new("Main menu", titles).show(ui);

    if want_close_all_confirm {
        state.show_close_all_confirm = true;
    }
    for cmd in file_cmds.into_iter().chain(view_cmds) {
        state.dispatch(cmd);
    }
    if want_open_files {
        request_open_gerber_files(ui.ctx(), state);
    }
    if want_save_settings {
        request_save_settings(ui.ctx(), state);
    }
    if want_load_settings {
        request_load_settings(ui.ctx(), state);
    }
    if want_export_glb {
        request_export_glb(state);
    }
    if want_export_step {
        request_export_step(state);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if want_exit {
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
}

/// Sleek PhotoCraft-style flat/ghost options bar with thin-stroke SVG icons and recessed dropdowns.
pub fn toolbar_ui(ui: &mut Ui, state: &mut AppState, i18n: &I18n) {
    let mut pending_cmds: Vec<AppCommand> = Vec::new();
    let mut want_open_files = false;
    let mut want_export_glb = false;
    let mut want_export_step = false;
    let mut want_close_all_confirm = false;

    let has_layers = !state.layers.is_empty();
    let mut flip_x = state.camera.flip_xy.x < 0.0;
    let mut flip_y = state.camera.flip_xy.y < 0.0;
    let mut wireframe = state.settings.wireframe;
    let view_3d = state.view3d.enabled;
    let view_3d_mode = state.view3d.settings.mode;
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ToolbarViewMode {
        View2d,
        Render3d,
        Model3d,
    }
    let mut view_mode = if !view_3d {
        ToolbarViewMode::View2d
    } else {
        match view_3d_mode {
            View3dMode::Render => ToolbarViewMode::Render3d,
            View3dMode::Model => ToolbarViewMode::Model3d,
        }
    };
    let mut board_view = state.settings.board_view_enum();
    let mut units = state.settings.units_enum();
    let mut mask_preset = state.view3d.settings.soldermask;
    let mut finish_preset = state.view3d.settings.finish;
    let mut is_freeform = state.view3d.settings.orbit_mode == OrbitMode::Freeform;
    let mut is_ortho = state.view3d.settings.projection == ProjectionMode::Orthographic;
    let mut prefs_open = state.show_preferences;

    let view_mode_entries = [
        Entry::new(ToolbarViewMode::View2d, "2D"),
        Entry::new(ToolbarViewMode::Render3d, View3dMode::Render.label()),
        Entry::new(ToolbarViewMode::Model3d, View3dMode::Model.label()),
    ];
    let side_entries = [
        Entry::new(BoardView::All, i18n.tr_owned("toolbar.side.all")),
        Entry::new(BoardView::Top, i18n.tr_owned("toolbar.side.front")),
        Entry::new(BoardView::Bottom, i18n.tr_owned("toolbar.side.back")),
    ];
    let unit_entries = [
        Entry::new(Units::Mm, i18n.tr_owned("toolbar.units.mm")),
        Entry::new(Units::Inch, i18n.tr_owned("toolbar.units.inches")),
    ];
    let mask_entries: Vec<Entry<SoldermaskPreset>> = SoldermaskPreset::ALL
        .iter()
        .map(|&p| Entry::new(p, p.label()))
        .collect();
    let finish_entries: Vec<Entry<SurfaceFinish>> = SurfaceFinish::ALL
        .iter()
        .map(|&f| Entry::new(f, f.label()))
        .collect();

    Bar::new("Toolbar", BarKind::Options)
        .trailing(|ui, _| {
            let _ = ToggleButton::new(i18n.tr_owned("prefs.title"), Bind::bound(&mut prefs_open))
                .icon(svg_icon(ICON_SETTINGS))
                .icon_only()
                .tooltip(i18n.tr_owned("toolbar.preferences.tooltip"))
                .show(ui);
        })
        .show(ui, |ui, _| {
            if Button::new(i18n.tr_owned("toolbar.open"))
                .variant(Variant::GHOST)
                .icon(svg_icon(ICON_OPEN))
                .tooltip(i18n.tr_owned("toolbar.open.tooltip"))
                .show(ui)
                .clicked()
            {
                want_open_files = true;
            }
            if Button::new(i18n.tr_owned("toolbar.clear"))
                .variant(Variant::GHOST)
                .icon(svg_icon(ICON_CLEAR))
                .enabled(has_layers)
                .tooltip(i18n.tr_owned("toolbar.clear.tooltip"))
                .show(ui)
                .clicked()
            {
                want_close_all_confirm = true;
            }
            Divider::vertical().show(ui);

            if Button::new(i18n.tr_owned("toolbar.fit"))
                .variant(Variant::GHOST)
                .icon(svg_icon(ICON_FIT))
                .enabled(has_layers)
                .tooltip(i18n.tr_owned("toolbar.fit.tooltip"))
                .show(ui)
                .clicked()
            {
                pending_cmds.push(AppCommand::FitToViewport);
            }
            let prev_view_mode = view_mode;
            Select::new("View Mode", Bind::bound(&mut view_mode), &view_mode_entries)
                .sizing(Sizing::Content)
                .show(ui);
            if view_mode != prev_view_mode {
                match view_mode {
                    ToolbarViewMode::View2d => pending_cmds.push(AppCommand::Set3dView(false)),
                    ToolbarViewMode::Render3d => {
                        pending_cmds.push(AppCommand::Set3dView(true));
                        pending_cmds.push(AppCommand::Set3dMode(View3dMode::Render));
                    }
                    ToolbarViewMode::Model3d => {
                        pending_cmds.push(AppCommand::Set3dView(true));
                        pending_cmds.push(AppCommand::Set3dMode(View3dMode::Model));
                    }
                }
            }

            if view_3d {
                Divider::vertical().show(ui);
                if Button::new("Iso")
                    .variant(Variant::GHOST)
                    .tooltip("Isometric 3D view (0)")
                    .show(ui)
                    .clicked()
                {
                    pending_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::Isometric));
                }
                if Button::new("Top")
                    .variant(Variant::GHOST)
                    .tooltip("Top view (1)")
                    .show(ui)
                    .clicked()
                {
                    pending_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::Top));
                }
                if Button::new("Bottom")
                    .variant(Variant::GHOST)
                    .tooltip("Bottom view (2)")
                    .show(ui)
                    .clicked()
                {
                    pending_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::Bottom));
                }
                if Button::new("Edge")
                    .variant(Variant::GHOST)
                    .tooltip("Edge-on view")
                    .show(ui)
                    .clicked()
                {
                    pending_cmds.push(AppCommand::Set3dCameraPreset(Camera3dPreset::FrontEdge));
                }

                Divider::vertical().show(ui);
                let prev_free = is_freeform;
                ToggleButton::new("Freeform", Bind::bound(&mut is_freeform))
                    .variant(Variant::GHOST)
                    .tooltip("Toggle Turntable (Z-up) vs Freeform (trackball) orbit")
                    .show(ui);
                if is_freeform != prev_free {
                    pending_cmds.push(AppCommand::Set3dOrbitMode(if is_freeform {
                        OrbitMode::Freeform
                    } else {
                        OrbitMode::Turntable
                    }));
                }
                let prev_ortho = is_ortho;
                ToggleButton::new("Ortho", Bind::bound(&mut is_ortho))
                    .variant(Variant::GHOST)
                    .tooltip("Toggle Perspective vs Orthographic projection (P)")
                    .show(ui);
                if is_ortho != prev_ortho {
                    pending_cmds.push(AppCommand::Set3dProjection(if is_ortho {
                        ProjectionMode::Orthographic
                    } else {
                        ProjectionMode::Perspective
                    }));
                }

                Divider::vertical().show(ui);
                Text::new("Mask:")
                    .role(TypeRole::Label)
                    .shade(Shade::Muted)
                    .show(ui);
                let prev_mask = mask_preset;
                Select::new("Soldermask", Bind::bound(&mut mask_preset), &mask_entries)
                    .sizing(Sizing::Content)
                    .show(ui);
                if mask_preset != prev_mask {
                    pending_cmds.push(AppCommand::Set3dSoldermask(mask_preset));
                }

                Text::new("Finish:")
                    .role(TypeRole::Label)
                    .shade(Shade::Muted)
                    .show(ui);
                let prev_finish = finish_preset;
                Select::new("Surface Finish", Bind::bound(&mut finish_preset), &finish_entries)
                    .sizing(Sizing::Content)
                    .show(ui);
                if finish_preset != prev_finish {
                    pending_cmds.push(AppCommand::Set3dFinish(finish_preset));
                }

                Divider::vertical().show(ui);
                if Button::new("GLB")
                    .variant(Variant::GHOST)
                    .icon(svg_icon(ICON_EXPORT))
                    .enabled(has_layers)
                    .tooltip("Export 3D board to glTF Binary (.glb)")
                    .show(ui)
                    .clicked()
                {
                    want_export_glb = true;
                }
                if view_3d_mode == View3dMode::Model
                    && Button::new("STEP")
                        .variant(Variant::GHOST)
                        .icon(svg_icon(ICON_EXPORT))
                        .enabled(has_layers)
                        .tooltip("Export all classified layers to STEP AP214 (.step)")
                        .show(ui)
                        .clicked()
                {
                    want_export_step = true;
                }
            } else {
                let prev_fx = flip_x;
                ToggleButton::new(i18n.tr_owned("toolbar.flip_x"), Bind::bound(&mut flip_x))
                    .variant(Variant::GHOST)
                    .icon(svg_icon(ICON_FLIP_X))
                    .tooltip(i18n.tr_owned("toolbar.flip_x.tooltip"))
                    .show(ui);
                if flip_x != prev_fx {
                    pending_cmds.push(AppCommand::ToggleFlipX);
                }
                let prev_fy = flip_y;
                ToggleButton::new(i18n.tr_owned("toolbar.flip_y"), Bind::bound(&mut flip_y))
                    .variant(Variant::GHOST)
                    .icon(svg_icon(ICON_FLIP_Y))
                    .tooltip(i18n.tr_owned("toolbar.flip_y.tooltip"))
                    .show(ui);
                if flip_y != prev_fy {
                    pending_cmds.push(AppCommand::ToggleFlipY);
                }
                let prev_wire = wireframe;
                ToggleButton::new(
                    i18n.tr_owned("menu.view.wireframe"),
                    Bind::bound(&mut wireframe),
                )
                .variant(Variant::GHOST)
                .icon(svg_icon(ICON_WIREFRAME))
                .show(ui);
                if wireframe != prev_wire {
                    pending_cmds.push(AppCommand::ToggleWireframe);
                }

                Divider::vertical().show(ui);
                Text::new(format!("{}:", i18n.tr("toolbar.side")))
                    .role(TypeRole::Label)
                    .shade(Shade::Muted)
                    .show(ui);
                let prev_side = board_view;
                Select::new(
                    i18n.tr_owned("toolbar.side"),
                    Bind::bound(&mut board_view),
                    &side_entries,
                )
                .sizing(Sizing::Content)
                .show(ui);
                if board_view != prev_side {
                    pending_cmds.push(AppCommand::SetBoardView(board_view));
                }

                Divider::vertical().show(ui);
                Text::new(format!("{}:", i18n.tr("toolbar.units")))
                    .role(TypeRole::Label)
                    .shade(Shade::Muted)
                    .show(ui);
                let prev_units = units;
                Select::new(
                    i18n.tr_owned("toolbar.units"),
                    Bind::bound(&mut units),
                    &unit_entries,
                )
                .sizing(Sizing::Content)
                .show(ui);
                if units != prev_units {
                    pending_cmds.push(AppCommand::SetUnits(units));
                }
            }
        });

    state.show_preferences = prefs_open;
    if want_close_all_confirm {
        state.show_close_all_confirm = true;
    }
    for cmd in pending_cmds {
        state.dispatch(cmd);
    }
    if want_open_files {
        request_open_gerber_files(ui.ctx(), state);
    }
    if want_export_glb {
        request_export_glb(state);
    }
    if want_export_step {
        request_export_step(state);
    }
}

/// Thin 24 px bottom status bar matching PhotoCraft's chrome (live cursor coordinates,
/// measurement readout, job status, layer count, and frame time).
pub fn status_bar_ui(ui: &mut Ui, state: &AppState, i18n: &I18n, frame_ms: f32) {
    let units = state.settings.units_enum();
    let unit_scale = units.scale();
    let unit_suffix = units.suffix();
    let board_pos = state.camera.board_pos_from_viewport_pos(state.mouse_pos);
    let cx = board_pos.x * unit_scale;
    let cy = board_pos.y * unit_scale;

    let active_jobs = state.jobs.active_jobs();
    let active_loads = state.jobs.active_loads();
    let layer_count_str = i18n.tr_plural("layers.count", state.layers.len());

    Bar::new("Status bar", BarKind::Status)
        .trailing(|ui, _| {
            if active_jobs > 0 {
                let job_txt = i18n.tr_fmt(
                    "job_pool.status",
                    &[FmtArg::Usize(active_jobs), FmtArg::Usize(active_loads)],
                );
                Text::new(job_txt)
                    .role(TypeRole::Caption)
                    .shade(Shade::Normal)
                    .show(ui);
                Divider::vertical().show(ui);
            }
            Text::new(layer_count_str.clone())
                .role(TypeRole::Caption)
                .shade(Shade::Muted)
                .show(ui);
            Divider::vertical().show(ui);
            Text::new(format!("{frame_ms:.1} ms"))
                .role(TypeRole::Caption)
                .shade(Shade::Muted)
                .show(ui);
        })
        .show(ui, |ui, _| {
            if state.view3d.enabled {
                let t = state.view3d.settings.thickness_mm;
                let status_str = match state.view3d.settings.mode {
                    View3dMode::Model => {
                        if state.view3d.model_building {
                            format!(
                                "3D Model  ·  {t:.1} mm  ·  Building physical 3D geometry..."
                            )
                        } else {
                            let drills = state.view3d.model.drill_count;
                            let tris = state.view3d.model.total_triangles();
                            let lod_tag = if state.view3d.model_lod_building {
                                "  ·  Refining curves..."
                            } else if state.view3d.model_lod.is_some() {
                                "  ·  HD Zoom"
                            } else {
                                ""
                            };
                            format!(
                                "3D Model  ·  {t:.1} mm  ·  {drills} holes  ·  {tris} tris{lod_tag}  ·  L-drag: Orbit  ·  R-drag: Pan"
                            )
                        }
                    }
                    View3dMode::Render => {
                        let drills = state.view3d.mesh.drill_count;
                        let tris = state.view3d.mesh.indices.len() / 3;
                        format!(
                            "3D Render  ·  {t:.1} mm  ·  {drills} holes  ·  {tris} tris  ·  L-drag: Orbit  ·  R-drag: Pan"
                        )
                    }
                };
                Text::new(status_str)
                    .role(TypeRole::Caption)
                    .shade(Shade::Muted)
                    .show(ui);
            } else {
                Text::new(format!("X: {cx:.4} {unit_suffix}    Y: {cy:.4} {unit_suffix}"))
                    .role(TypeRole::Caption)
                    .shade(Shade::Muted)
                    .show(ui);

                if state.measure.line_visible {
                    Divider::vertical().show(ui);
                    let d = state.measure.end_world.subtract(state.measure.start_world);
                    let dx = d.x * unit_scale;
                    let dy = d.y * unit_scale;
                    let dist = d.length() * unit_scale;
                    let dist_str = i18n.tr_fmt(
                        "info.dist",
                        &[FmtArg::Float(dist), FmtArg::Str(unit_suffix)],
                    );
                    Text::new(format!("{dist_str}  (dX: {dx:.4}, dY: {dy:.4})"))
                        .role(TypeRole::Caption)
                        .show(ui);
                }
            }

            if let Some(msg) = &state.status_message {
                Divider::vertical().show(ui);
                Text::new(msg.clone())
                    .role(TypeRole::Caption)
                    .shade(Shade::Muted)
                    .show(ui);
            }
        });
}

/// Crisp `craft.pro`-styled color swatch button with a 1 px themed border and checkerboard
/// behind translucent colors; clicking opens an `egui` color picker popup.
pub fn craft_color_swatch(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    rgba: &mut [f32; 4],
    with_alpha: bool,
    size: Vec2,
) -> bool {
    let env = Env::of(ui);
    let colors = &env.tokens.color;
    let border_rest = rgba_color(colors.line.control_edge);
    let border_hover = rgba_color(colors.line.focus);
    let popup_fill = rgba_color(colors.surface.panel);
    let popup_border = rgba_color(colors.line.border);

    let mut color32 = Color32::from_rgba_unmultiplied(
        (rgba[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgba[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        if with_alpha {
            (rgba[3].clamp(0.0, 1.0) * 255.0).round() as u8
        } else {
            255
        },
    );

    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let radius = CornerRadius::same(3);
    let p = ui.painter();

    // Draw subtle dark/light checkerboard if alpha < 255
    if with_alpha && color32.a() < 255 {
        let clip = p.with_clip_rect(rect);
        let cell = 4.0;
        let cols = (rect.width() / cell).ceil() as i32;
        let rows = (rect.height() / cell).ceil() as i32;
        for r in 0..rows {
            for c in 0..cols {
                let c0 = if (r + c) % 2 == 0 {
                    Color32::from_gray(88)
                } else {
                    Color32::from_gray(52)
                };
                let cr = egui::Rect::from_min_size(
                    pos2(rect.min.x + c as f32 * cell, rect.min.y + r as f32 * cell),
                    Vec2::splat(cell),
                );
                clip.rect_filled(cr, CornerRadius::ZERO, c0);
            }
        }
    }

    p.rect_filled(rect, radius, color32);
    let popup_id = ui.make_persistent_id(id_salt);
    let is_open = Popup::is_id_open(ui.ctx(), popup_id);
    let stroke_col = if resp.hovered() || is_open {
        border_hover
    } else {
        border_rest
    };
    p.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, stroke_col),
        egui::StrokeKind::Inside,
    );

    let mut changed = false;
    Popup::menu(&resp)
        .id(popup_id)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(
            egui::Frame::popup(ui.style())
                .fill(popup_fill)
                .stroke(Stroke::new(1.0, popup_border))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(egui::Margin::same(8)),
        )
        .show(|ui| {
            ui.spacing_mut().slider_width = 220.0;
            let alpha_mode = if with_alpha {
                egui::color_picker::Alpha::OnlyBlend
            } else {
                egui::color_picker::Alpha::Opaque
            };
            if egui::color_picker::color_picker_color32(ui, &mut color32, alpha_mode) {
                let arr = color32.to_srgba_unmultiplied();
                rgba[0] = arr[0] as f32 / 255.0;
                rgba[1] = arr[1] as f32 / 255.0;
                rgba[2] = arr[2] as f32 / 255.0;
                if with_alpha {
                    rgba[3] = arr[3] as f32 / 255.0;
                }
                changed = true;
            }
        });

    changed
}

pub fn dialogs_ui(ui: &mut Ui, state: &mut AppState, i18n: &I18n, supported_msaa: &[u32]) {
    // 1. Preferences dialog (modeless craft-ui Dialog with FieldGroup aligned form rows)
    if state.show_preferences {
        let mut open = state.show_preferences;
        let mut pending_cmds: Vec<AppCommand> = Vec::new();

        let mut theme = ThemePreference::from_i32(state.settings.theme);
        let mut units = state.settings.units_enum();
        let mut msaa = state.settings.multisamples;
        let mut stl_quality = state.settings.tesselation_quality;
        let mut outline_width = state.settings.outline_width as f64;
        let mut show_axes = state.settings.show_axes;
        let mut show_extent = state.settings.show_extent;
        let mut show_toolbar = state.settings.view_toolbar;
        let mut lang = if state.settings.language.is_empty() {
            "system".to_string()
        } else {
            state.settings.language.clone()
        };

        let mut bg = [
            state.settings.background_color.r,
            state.settings.background_color.g,
            state.settings.background_color.b,
            1.0,
        ];
        let mut sel_col = [
            state.settings.outline_color.r,
            state.settings.outline_color.g,
            state.settings.outline_color.b,
            state.settings.outline_color.a,
        ];

        let theme_entries = [
            Entry::new(
                ThemePreference::System,
                i18n.tr_owned("menu.view.theme.system"),
            ),
            Entry::new(
                ThemePreference::Dark,
                i18n.tr_owned("menu.view.theme.dark"),
            ),
            Entry::new(
                ThemePreference::Light,
                i18n.tr_owned("menu.view.theme.light"),
            ),
        ];
        let unit_entries = [
            Entry::new(Units::Mm, i18n.tr_owned("menu.view.units.mm")),
            Entry::new(Units::Inch, i18n.tr_owned("menu.view.units.inch")),
        ];
        let msaa_entries: Vec<Entry<i32>> = supported_msaa
            .iter()
            .map(|&s| {
                Entry::new(
                    s as i32,
                    i18n.tr_fmt("prefs.msaa_fmt", &[FmtArg::Int(s as i64)]),
                )
            })
            .collect();
        let quality_entries = [
            Entry::new(0i32, i18n.tr_owned("prefs.stl_quality.low")),
            Entry::new(1i32, i18n.tr_owned("prefs.stl_quality.medium")),
            Entry::new(2i32, i18n.tr_owned("prefs.stl_quality.high")),
        ];
        let mut lang_entries = vec![Entry::new(
            "system".to_string(),
            i18n.tr_owned("menu.view.language.system"),
        )];
        for loc in SUPPORTED_LOCALES {
            lang_entries.push(Entry::new(loc.code.to_string(), loc.native_name));
        }

        let prev_theme = theme;
        let prev_units = units;
        let prev_msaa = msaa;
        let prev_stl = stl_quality;
        let prev_lang = lang.clone();

        // Disable craft-ui's automatic body scroll when the viewport easily fits the dialog
        // (~480 pt tall), avoiding a zero-epsilon fractional-DPI rounding scrollbar at e.g. 110% zoom.
        let needs_scroll = ui.ctx().content_rect().height() < 560.0;
        Dialog::new(i18n.tr_owned("prefs.title"))
            .modeless()
            .overlay(|o| o.body_scroll(needs_scroll))
            .opened(Bind::bound(&mut open))
            .buttons(vec![FooterButton::new(
                i18n.tr_owned("prefs.close"),
                DialogRole::Cancel,
            )])
            .show(ui, |ui, _| {
                // Outer FieldGroup so every section shares one crisp aligned label column
                FieldGroup::new(i18n.tr_owned("prefs.title")).show(ui, |ui, _| {
                    Text::new(i18n.tr_owned("prefs.section.appearance"))
                        .role(TypeRole::BodyStrong)
                        .show(ui);
                    FieldGroup::new(i18n.tr_owned("prefs.section.appearance"))
                        .joined(true)
                        .show(ui, |ui, _| {
                            Field::new(i18n.tr_owned("prefs.language")).show(ui, |ui, _| {
                                Select::new(
                                    i18n.tr_owned("prefs.language"),
                                    Bind::bound(&mut lang),
                                    &lang_entries,
                                )
                                .show(ui);
                            });
                            Field::new(i18n.tr_owned("prefs.theme")).show(ui, |ui, _| {
                                Select::new(
                                    i18n.tr_owned("prefs.theme"),
                                    Bind::bound(&mut theme),
                                    &theme_entries,
                                )
                                .show(ui);
                            });
                            Field::new(i18n.tr_owned("prefs.canvas_background")).show(
                                ui,
                                |ui, _| {
                                    craft_color_swatch(
                                        ui,
                                        "prefs_bg_color",
                                        &mut bg,
                                        false,
                                        Vec2::new(34.0, 20.0),
                                    );
                                },
                            );
                            Field::new(i18n.tr_owned("prefs.selection_outline")).show(
                                ui,
                                |ui, _| {
                                    craft_color_swatch(
                                        ui,
                                        "prefs_sel_color",
                                        &mut sel_col,
                                        true,
                                        Vec2::new(34.0, 20.0),
                                    );
                                },
                            );
                            Field::new(i18n.tr_owned("prefs.outline_width")).show(ui, |ui, _| {
                                SliderField::new(
                                    i18n.tr_owned("prefs.outline_width"),
                                    Bind::bound(&mut outline_width),
                                    0.5..=6.0,
                                )
                                .layout(SliderFieldLayout::Inline)
                                .step(0.25)
                                .show(ui);
                            });
                        });

                    ui.add_space(6.0);
                    Divider::horizontal().show(ui);
                    ui.add_space(4.0);

                    Text::new(i18n.tr_owned("prefs.section.display"))
                        .role(TypeRole::BodyStrong)
                        .show(ui);
                    FieldGroup::new(i18n.tr_owned("prefs.section.display"))
                        .joined(true)
                        .show(ui, |ui, _| {
                            Field::new(i18n.tr_owned("prefs.units")).show(ui, |ui, _| {
                                Select::new(
                                    i18n.tr_owned("prefs.units"),
                                    Bind::bound(&mut units),
                                    &unit_entries,
                                )
                                .show(ui);
                            });
                            Field::new(i18n.tr_owned("prefs.anti_aliasing")).show(ui, |ui, _| {
                                Select::new(
                                    i18n.tr_owned("prefs.anti_aliasing"),
                                    Bind::bound(&mut msaa),
                                    &msaa_entries,
                                )
                                .show(ui);
                            });
                            Field::new(i18n.tr_owned("prefs.overlays")).show(ui, |ui, _| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    let mut checkbox_row = |val: &mut bool, label: String| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            Checkbox::new(Bind::bound(val))
                                                .label(label.clone())
                                                .show(ui);
                                            let r = ui
                                                .scope(|ui| {
                                                    Text::new(label)
                                                        .role(TypeRole::Label)
                                                        .show(ui);
                                                })
                                                .response;
                                            if ui
                                                .interact(
                                                    r.rect,
                                                    r.id.with("toggle"),
                                                    Sense::click(),
                                                )
                                                .clicked()
                                            {
                                                *val = !*val;
                                            }
                                        });
                                    };
                                    checkbox_row(
                                        &mut show_axes,
                                        i18n.tr_owned("prefs.overlay.axes"),
                                    );
                                    checkbox_row(
                                        &mut show_extent,
                                        i18n.tr_owned("prefs.overlay.extent"),
                                    );
                                    checkbox_row(
                                        &mut show_toolbar,
                                        i18n.tr_owned("prefs.overlay.toolbar"),
                                    );
                                });
                            });
                        });

                    ui.add_space(6.0);
                    Divider::horizontal().show(ui);
                    ui.add_space(4.0);

                    Text::new(i18n.tr_owned("prefs.section.export"))
                        .role(TypeRole::BodyStrong)
                        .show(ui);
                    FieldGroup::new(i18n.tr_owned("prefs.section.export"))
                        .joined(true)
                        .show(ui, |ui, _| {
                            Field::new(i18n.tr_owned("prefs.stl_quality")).show(ui, |ui, _| {
                                Select::new(
                                    i18n.tr_owned("prefs.stl_quality"),
                                    Bind::bound(&mut stl_quality),
                                    &quality_entries,
                                )
                                .show(ui);
                            });
                        });
                });
            });

        state.show_preferences = open;
        if theme != prev_theme {
            pending_cmds.push(AppCommand::SetTheme(theme));
        }
        if units != prev_units {
            pending_cmds.push(AppCommand::SetUnits(units));
        }
        if msaa != prev_msaa {
            pending_cmds.push(AppCommand::SetMsaa(msaa));
        }
        if stl_quality != prev_stl {
            pending_cmds.push(AppCommand::SetStlQuality(stl_quality));
        }
        if lang != prev_lang {
            pending_cmds.push(AppCommand::SetLanguage(lang));
        }
        state.settings.outline_width = outline_width as f32;
        state.settings.show_axes = show_axes;
        state.settings.show_extent = show_extent;
        state.settings.view_toolbar = show_toolbar;
        state.settings.background_color.r = bg[0];
        state.settings.background_color.g = bg[1];
        state.settings.background_color.b = bg[2];
        state.settings.outline_color.r = sel_col[0];
        state.settings.outline_color.g = sel_col[1];
        state.settings.outline_color.b = sel_col[2];
        state.settings.outline_color.a = sel_col[3];

        for cmd in pending_cmds {
            state.dispatch(cmd);
        }
    }

    // 2. Close All Confirmation Modal (craft-ui Dialog::prompt)
    if state.show_close_all_confirm {
        let mut open = state.show_close_all_confirm;
        let out = Dialog::prompt(i18n.tr_owned("dialog.close_all.title"))
            .overlay(|o| o.body_scroll(false))
            .opened(Bind::bound(&mut open))
            .buttons(vec![
                FooterButton::new(i18n.tr_owned("dialog.no"), DialogRole::Cancel),
                FooterButton::new(i18n.tr_owned("dialog.yes"), DialogRole::Destructive),
            ])
            .show(ui, |ui, _| {
                Text::new(i18n.tr_owned("dialog.close_all.message")).show(ui);
            });
        state.show_close_all_confirm = open;
        if out.output.picked == Some(1) {
            state.dispatch(AppCommand::CloseAllLayers);
        }
    }
}
