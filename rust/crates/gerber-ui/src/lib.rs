//! Gerber Viewer desktop & WebGPU UI built on `craft-ui` / `craft-theme` (the SolidCraft / PhotoCraft UI stack).

pub mod chrome;
pub mod dock;
pub mod i18n;
pub mod icons;
pub mod panels;
pub mod viewport;
pub mod web_io;

use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;
use web_time::Instant;

use craft_behavior::dock::Workspace as DockWorkspace;
#[cfg(not(target_arch = "wasm32"))]
use craft_behavior::placement::Defaults;
use craft_host::target::{Backend, ShellInfo};
use craft_theme::{ModeChoice, RadiusSeed, ShapeSeed, Size, ThemeDef, builtins};
use craft_ui::contract::{Bind, BodyCx, Tracked};
use craft_ui::docking::{DockConfig, DockPanels};
use craft_ui::runtime::InstallSpec;
use craft_ui::runtime::env::{RootEnv, SystemReader, WindowKey};
use craft_ui::runtime::frame::{FrameInput, FrameOutput};
use craft_ui::shell::AppShell;
#[cfg(not(target_arch = "wasm32"))]
use craft_ui::shell::app::{AppSpec, native_options};
use craft_ui::shell::embed::{self, CloseDecision};
use craft_ui_patterns::patterns::dock::DockArea;
use craft_window::Prefix;
use craft_window::policy::{Decision as FrameDecision, TitleBarPref, decide_for};
use egui::{Context, Ui};
use egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
use gerber_app::{AppCommand, AppState, ThemePreference};
use gerber_gpu::{GerberGpuRenderer, query_supported_msaa_counts};

use crate::chrome::{dialogs_ui, status_bar_ui, title_bar_ui, toolbar_ui};
use crate::dock::{
    GerberPanelId, GerberPanelSpecs, layout_path_for_settings, load_dock_layout, save_dock_layout,
};
use crate::i18n::I18n;
use crate::icons::{build_ui_fonts, install_app_fonts};
use crate::panels::{info_panel_ui, layers_panel_ui};
use crate::viewport::viewport_ui;
use crate::web_io::{UiIoAction, install_io_hub};

const APP_ID: &str = "gerber-viewer";
const APP_TITLE: &str = "Gerber Viewer";
#[cfg(not(target_arch = "wasm32"))]
const ICON_PNG_BYTES: &[u8] = include_bytes!("../../../../gerber_viewer/assets/icon.png");

struct GerberDockContent<'a> {
    state: &'a mut AppState,
    i18n: &'a I18n,
    surface_format: wgpu::TextureFormat,
    request_save_settings: &'a mut bool,
    request_load_settings: &'a mut bool,
}

impl DockPanels<GerberPanelId> for GerberDockContent<'_> {
    fn body(&mut self, panel: &GerberPanelId, ui: &mut Ui, _: &mut BodyCx<'_>) {
        match panel {
            GerberPanelId::Layers => layers_panel_ui(ui, self.state, self.i18n),
            GerberPanelId::Info => info_panel_ui(ui, self.state, self.i18n),
            GerberPanelId::Viewport => viewport_ui(
                ui,
                self.state,
                self.surface_format,
                self.request_save_settings,
                self.request_load_settings,
            ),
        }
    }
}

/// Builds our customized Craft theme based on PhotoCraft's `craft.pro` palette
/// (`#323232` panels, `#242424` sunken fields, `#1e1e1e` crisp borders, `#dedede` text,
/// `#378ef0` accent), overriding capsule button corners to crisp slightly-rounded rectangles.
fn build_app_theme() -> Arc<ThemeDef> {
    let base = builtins()
        .iter()
        .find(|t| t.id.as_str() == "craft.pro")
        .unwrap_or(&builtins()[0]);
    let mut theme = base.clone();
    let rounded_buttons = ShapeSeed {
        radius: Some(RadiusSeed {
            button: Some(4.0),
            control: Some(3.0),
            ..Default::default()
        }),
        radius_offset: None,
        edge: None,
        knob: None,
        wells: None,
    };
    theme.shape = Some(match theme.shape {
        Some(existing) => rounded_buttons.over(existing),
        None => rounded_buttons,
    });
    Arc::new(theme)
}

fn app_frame_decision() -> FrameDecision {
    decide_for(
        Prefix::default(),
        Backend::from_env(),
        TitleBarPref::Integrated,
    )
}

pub struct GerberViewerApp {
    state: AppState,
    i18n: I18n,
    active_locale: String,
    dock: Arc<DockWorkspace<GerberPanelId>>,
    last_saved_dock: Arc<DockWorkspace<GerberPanelId>>,
    dock_dirty_since: Option<Instant>,
    layout_path: PathBuf,
    panel_specs: Tracked<GerberPanelSpecs>,
    root_env: RootEnv,
    surface_format: wgpu::TextureFormat,
    supported_msaa: Vec<u32>,
    io_rx: mpsc::Receiver<UiIoAction>,
    #[cfg(target_arch = "wasm32")]
    last_web_settings_save: Instant,
    last_frame: Instant,
    frame_ms: f32,
}

impl GerberViewerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_files: Vec<PathBuf>,
        frame_decision: FrameDecision,
    ) -> Result<Self, String> {
        let mut state = AppState::new();

        let wake_ctx = cc.egui_ctx.clone();
        state
            .jobs
            .set_wake(Arc::new(move || wake_ctx.request_repaint()));

        let i18n = I18n::new(&state.settings.language);
        let active_locale = i18n.current_locale().to_string();
        let panel_specs = Tracked::new(GerberPanelSpecs::from_i18n(&i18n));

        // Install craft-ui runtime with integrated title bar frame decision
        let io_rx = install_io_hub(&cc.egui_ctx);
        let repaint_ctx = cc.egui_ctx.clone();
        let system = SystemReader::start(move || repaint_ctx.request_repaint());
        let shell_info = ShellInfo::default()
            .backend(Backend::from_env())
            .double_click(craft_window::desktop::double_click());
        #[cfg(not(target_arch = "wasm32"))]
        let window_system = embed::listed_monitors(cc);
        #[cfg(target_arch = "wasm32")]
        let window_system: Arc<dyn craft_window::system::WindowSystem> =
            Arc::new(craft_window::system::SystemWindows);
        let install = InstallSpec::new(shell_info, window_system)
            .system(system)
            .frame(frame_decision)
            .app_id(APP_ID.to_string());
        #[cfg(not(target_arch = "wasm32"))]
        let install = install.open_links(craft_platform::open::open_external);

        let ui_fonts = build_ui_fonts(&active_locale);
        embed::install(&cc.egui_ctx, install, &ui_fonts)
            .map_err(|e| format!("craft-ui runtime install failed: {e}"))?;
        install_app_fonts(&cc.egui_ctx, &active_locale);

        // Initialize custom wgpu Gerber renderer and query GPU-supported MSAA counts (up to 8x)
        let (surface_format, supported_msaa) =
            if let Some(wgpu_state) = cc.wgpu_render_state.as_ref() {
                let fmt = wgpu_state.target_format;
                let msaa = query_supported_msaa_counts(&wgpu_state.adapter, &wgpu_state.device);
                log::info!("Supported MSAA sample counts: {:?}", msaa);
                let renderer =
                    GerberGpuRenderer::new_with_msaa(&wgpu_state.device, fmt, msaa.clone());
                wgpu_state
                    .renderer
                    .write()
                    .callback_resources
                    .insert(renderer);
                (fmt, msaa)
            } else {
                (wgpu::TextureFormat::Bgra8Unorm, vec![1, 4])
            };

        // Clamp saved multisamples to the highest supported count on this GPU
        let req_msaa = state.settings.multisamples.max(1) as u32;
        let clamped_msaa = supported_msaa
            .iter()
            .copied()
            .filter(|&c| c <= req_msaa)
            .max()
            .unwrap_or(1);
        state.settings.multisamples = clamped_msaa as i32;

        if !initial_files.is_empty() {
            state.open_paths(initial_files);
        }

        let mut root_env = RootEnv::new().library_theme(build_app_theme());
        root_env.density = Size::Compact;
        sync_theme_to_root(
            &mut root_env,
            ThemePreference::from_i32(state.settings.theme),
        );

        let layout_path = layout_path_for_settings(&state.settings_path);
        let dock = Arc::new(load_dock_layout(&layout_path));
        let last_saved_dock = Arc::clone(&dock);

        Ok(Self {
            state,
            i18n,
            active_locale,
            dock,
            last_saved_dock,
            dock_dirty_since: None,
            layout_path,
            panel_specs,
            root_env,
            surface_format,
            supported_msaa,
            io_rx,
            #[cfg(target_arch = "wasm32")]
            last_web_settings_save: Instant::now(),
            last_frame: Instant::now(),
            frame_ms: 0.0,
        })
    }

    fn sync_locale(&mut self, ctx: &Context) {
        if self.i18n.set_locale(&self.state.settings.language) {
            let new_loc = self.i18n.current_locale().to_string();
            if new_loc != self.active_locale {
                self.active_locale = new_loc.clone();
                *self.panel_specs = GerberPanelSpecs::from_i18n(&self.i18n);
                install_app_fonts(ctx, &new_loc);
            }
        }
    }
}

fn sync_theme_to_root(root: &mut RootEnv, pref: ThemePreference) {
    root.mode = match pref {
        ThemePreference::System => ModeChoice::System,
        ThemePreference::Dark => ModeChoice::Dark,
        ThemePreference::Light => ModeChoice::Light,
    };
}

type ShellBundle<'a> = (
    &'a mut AppState,
    &'a I18n,
    &'a mut Arc<DockWorkspace<GerberPanelId>>,
    &'a Tracked<GerberPanelSpecs>,
    &'a [u32],
    &'a mut bool,
    &'a mut bool,
);

impl eframe::App for GerberViewerApp {
    fn raw_input_hook(&mut self, ctx: &Context, _raw_input: &mut egui::RawInput) {
        sync_theme_to_root(
            &mut self.root_env,
            ThemePreference::from_i32(self.state.settings.theme),
        );
        let root = self.root_env.clone();
        embed::before_input(ctx, |_output: FrameOutput| FrameInput::new(root));
    }

    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        while let Ok(action) = self.io_rx.try_recv() {
            match action {
                UiIoAction::OpenMemoryFiles(files) => {
                    self.state.dispatch(AppCommand::OpenMemoryFiles(files));
                }
                UiIoAction::LoadSettingsJson(json) => {
                    self.state.dispatch(AppCommand::LoadSettingsJson(json));
                }
            }
            ctx.request_repaint();
        }
        if self.state.poll_jobs() {
            ctx.request_repaint();
        }
        #[cfg(target_arch = "wasm32")]
        {
            for (filename, mime, bytes) in self.state.pending_downloads.drain(..) {
                crate::web_io::trigger_browser_download(&filename, mime, &bytes);
            }
            let now = Instant::now();
            if now.duration_since(self.last_web_settings_save) >= Duration::from_secs(2) {
                self.state.save_settings_default();
                self.last_web_settings_save = now;
            }
        }
        if self.state.jobs.active_jobs() > 0 {
            ctx.request_repaint();
        }
        self.sync_locale(ctx);
        embed::logic(ctx, || CloseDecision::Close);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        #[cfg(not(target_arch = "wasm32"))]
        embed::before_ui(ui.ctx(), frame);
        #[cfg(target_arch = "wasm32")]
        let _ = frame;

        // Capture live window geometry & maximized state on desktop so they persist on exit
        #[cfg(not(target_arch = "wasm32"))]
        ui.ctx().input(|i| {
            let vp = i.viewport();
            let minimized = vp.minimized.unwrap_or(false);
            if !minimized {
                let maximized = vp.maximized.unwrap_or(false);
                self.state.settings.window_maximized = maximized;
                if !maximized {
                    if let Some(inner) = vp.inner_rect {
                        let w = inner.width().round() as i32;
                        let h = inner.height().round() as i32;
                        if w >= 320 && h >= 240 {
                            self.state.settings.window_width = w;
                            self.state.settings.window_height = h;
                        }
                    }
                    if let Some(outer) = vp.outer_rect {
                        self.state.settings.window_xpos = outer.min.x.round() as i32;
                        self.state.settings.window_ypos = outer.min.y.round() as i32;
                    }
                }
            }
        });

        let now = Instant::now();
        let dt_ms = now.duration_since(self.last_frame).as_secs_f32() * 1000.0;
        self.frame_ms = if self.frame_ms == 0.0 {
            dt_ms
        } else {
            self.frame_ms * 0.9 + dt_ms * 0.1
        };
        self.last_frame = now;

        // Handle OS file drag-and-drop (paths on desktop, async browser file reads on web)
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dropped: Vec<PathBuf> = ui.ctx().input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect()
            });
            if !dropped.is_empty() {
                self.state.dispatch(AppCommand::OpenFiles(dropped));
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let dropped: Vec<egui::DroppedFileHandle> =
                ui.ctx().input(|i| i.raw.dropped_files.clone());
            if !dropped.is_empty() {
                crate::web_io::open_dropped_web_files(ui.ctx(), dropped);
            }
        }

        let show_toolbar = self.state.settings.view_toolbar;
        let surface_format = self.surface_format;
        let frame_ms = self.frame_ms;
        let mut request_save_settings = false;
        let mut request_load_settings = false;

        let mut bundle: ShellBundle<'_> = (
            &mut self.state,
            &self.i18n,
            &mut self.dock,
            &self.panel_specs,
            &self.supported_msaa,
            &mut request_save_settings,
            &mut request_load_settings,
        );

        AppShell::new(WindowKey::main())
            .title_bar(|_| None, |ui, _, b: &mut ShellBundle<'_>| {
                title_bar_ui(ui, APP_TITLE, b.0, b.1, b.4);
            })
            .options_bar(show_toolbar, |_| None, |ui, _, b: &mut ShellBundle<'_>| {
                toolbar_ui(ui, b.0, b.1);
            })
            .status(true, |_| None, |ui, _, b: &mut ShellBundle<'_>| {
                status_bar_ui(ui, b.0, b.1, frame_ms);
            })
            .body_label(APP_TITLE)
            .body(move |ui, _, b: &mut ShellBundle<'_>| {
                let mut content = GerberDockContent {
                    state: b.0,
                    i18n: b.1,
                    surface_format,
                    request_save_settings: b.5,
                    request_load_settings: b.6,
                };
                let config = DockConfig::default().native_windows(false);
                DockArea::new(
                    "Gerber Workspace",
                    Bind::bound(b.2),
                    b.3,
                    &mut content,
                    config,
                )
                .show(ui);
            })
            .show(ui, &mut bundle);

        if request_save_settings {
            crate::web_io::request_save_settings(ui.ctx(), &mut self.state);
        }
        if request_load_settings {
            crate::web_io::request_load_settings(ui.ctx(), &mut self.state);
        }

        dialogs_ui(ui, &mut self.state, &self.i18n, &self.supported_msaa);

        // Persist dock layout automatically shortly after panel drags/resizes finish,
        // and persist both settings & layout immediately when the window is closing.
        let pointer_down = ui.ctx().input(|i| i.pointer.any_down());
        let close_requested = ui.ctx().input(|i| i.viewport().close_requested());
        if !Arc::ptr_eq(&self.dock, &self.last_saved_dock) {
            let dirty_since = *self.dock_dirty_since.get_or_insert(now);
            if close_requested
                || (!pointer_down && now.duration_since(dirty_since) >= Duration::from_millis(250))
            {
                save_dock_layout(&self.layout_path, &self.dock);
                self.last_saved_dock = Arc::clone(&self.dock);
                self.dock_dirty_since = None;
            }
        }
        if close_requested {
            self.state.save_settings_default();
            save_dock_layout(&self.layout_path, &self.dock);
            self.last_saved_dock = Arc::clone(&self.dock);
            self.dock_dirty_since = None;
        }
    }

    fn on_exit(&mut self) {
        self.state.save_settings_default();
        save_dock_layout(&self.layout_path, &self.dock);
        self.last_saved_dock = Arc::clone(&self.dock);
        self.state.jobs.cancel_all();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn run_desktop_app(initial_files: Vec<PathBuf>) -> eframe::Result {
    let temp_state = AppState::new();
    let w = temp_state.settings.window_width.max(640) as f32;
    let h = temp_state.settings.window_height.max(480) as f32;
    let frame_decision = app_frame_decision();

    let spec = AppSpec::new(APP_ID, APP_TITLE, Defaults::new([w, h], [640.0, 480.0]))
        .frame(frame_decision.clone())
        .icon(ICON_PNG_BYTES);
    let mut options = native_options(&spec);
    options.renderer = eframe::Renderer::Wgpu;

    // Request TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES when supported so 2x/8x MSAA work natively
    let mut wgpu_create = WgpuSetupCreateNew::without_display_handle();
    wgpu_create.device_descriptor = Arc::new(|adapter| {
        let base_limits = if adapter.get_info().backend == wgpu::Backend::Gl {
            wgpu::Limits::downlevel_webgl2_defaults()
        } else {
            wgpu::Limits::default()
        };
        let extra = adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let max_tex = adapter.limits().max_texture_dimension_2d.min(8192);
        wgpu::DeviceDescriptor {
            label: Some("gerber-viewer wgpu device"),
            required_features: extra,
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: max_tex,
                ..base_limits
            },
            ..Default::default()
        }
    });
    options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(wgpu_create);

    if (-16384..=16384).contains(&temp_state.settings.window_xpos)
        && (-16384..=16384).contains(&temp_state.settings.window_ypos)
    {
        options.viewport = options.viewport.with_position(egui::pos2(
            temp_state.settings.window_xpos as f32,
            temp_state.settings.window_ypos as f32,
        ));
    }
    if temp_state.settings.window_maximized {
        options.viewport = options.viewport.with_maximized(true);
    }

    eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            let app = GerberViewerApp::new(cc, initial_files, frame_decision)
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
            Ok(Box::new(app))
        }),
    )
}

#[cfg(target_arch = "wasm32")]
pub async fn run_web_app(canvas_id: &str) -> Result<(), eframe::wasm_bindgen::JsValue> {
    use wasm_bindgen::JsCast;

    let document = web_sys::window()
        .ok_or_else(|| eframe::wasm_bindgen::JsValue::from_str("No browser window"))?
        .document()
        .ok_or_else(|| eframe::wasm_bindgen::JsValue::from_str("No browser document"))?;
    let canvas = document
        .get_element_by_id(canvas_id)
        .ok_or_else(|| {
            eframe::wasm_bindgen::JsValue::from_str(&format!("Missing canvas #{canvas_id}"))
        })?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;

    let frame_decision = app_frame_decision();
    let mut web_options = eframe::WebOptions::default();

    let mut wgpu_create = WgpuSetupCreateNew::without_display_handle();
    wgpu_create.instance_descriptor = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::BROWSER_WEBGPU,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    wgpu_create.device_descriptor = Arc::new(|adapter| {
        let extra = adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES;
        let max_tex = adapter.limits().max_texture_dimension_2d.min(8192);
        wgpu::DeviceDescriptor {
            label: Some("gerber-viewer webgpu device"),
            required_features: extra,
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: max_tex,
                ..wgpu::Limits::default()
            },
            ..Default::default()
        }
    });
    web_options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(wgpu_create);

    let res = eframe::WebRunner::new()
        .start(
            canvas,
            web_options,
            Box::new(move |cc| {
                let app = GerberViewerApp::new(cc, Vec::new(), frame_decision)
                    .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
                Ok(Box::new(app))
            }),
        )
        .await;

    match &res {
        Ok(()) => {
            if let Some(ov) = document.get_element_by_id("loading_overlay") {
                ov.remove();
            }
        }
        Err(err) => {
            if let Some(sp) = document.get_element_by_id("loading_spinner") {
                sp.remove();
            }
            if let Some(st) = document.get_element_by_id("loading_status") {
                st.set_text_content(Some(&format!("WebGPU startup failed: {err:?}")));
            }
        }
    }
    res
}
