//! Cross-platform file dialogs, async web file picking (`rfd::AsyncFileDialog`), browser file
//! downloads, and embedded sample PCB loader.

#[cfg(target_arch = "wasm32")]
use std::sync::{Arc, Mutex};
use std::sync::mpsc;

use egui::Context;
use gerber_app::{AppCommand, AppState};

pub enum UiIoAction {
    OpenMemoryFiles(Vec<(String, Vec<u8>)>),
    LoadSettingsJson(String),
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone)]
pub struct UiIoHub {
    tx: Arc<Mutex<mpsc::Sender<UiIoAction>>>,
    ctx: Context,
}

#[cfg(target_arch = "wasm32")]
impl UiIoHub {
    pub fn send(&self, action: UiIoAction) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(action);
        }
        self.ctx.request_repaint();
    }
}

#[cfg(target_arch = "wasm32")]
fn io_hub_id() -> egui::Id {
    egui::Id::unique("gerber_ui_io_hub")
}

pub fn install_io_hub(ctx: &Context) -> mpsc::Receiver<UiIoAction> {
    let (tx, rx) = mpsc::channel();
    #[cfg(target_arch = "wasm32")]
    {
        let hub = UiIoHub {
            tx: Arc::new(Mutex::new(tx)),
            ctx: ctx.clone(),
        };
        ctx.data_mut(|d| d.insert_temp(io_hub_id(), hub));
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = (ctx, tx);
    }
    rx
}

#[cfg(target_arch = "wasm32")]
fn get_hub(ctx: &Context) -> Option<UiIoHub> {
    ctx.data(|d| d.get_temp::<UiIoHub>(io_hub_id()))
}

#[cfg(target_arch = "wasm32")]
pub fn open_dropped_web_files(ctx: &Context, handles: Vec<egui::DroppedFileHandle>) {
    let Some(hub) = get_hub(ctx) else {
        return;
    };
    wasm_bindgen_futures::spawn_local(async move {
        let mut loaded = Vec::with_capacity(handles.len());
        for h in handles {
            let name = h
                .path()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "dropped.gbr".to_owned());
            if let Ok(bytes) = h.bytes_async().await {
                loaded.push((name, bytes));
            }
        }
        if !loaded.is_empty() {
            hub.send(UiIoAction::OpenMemoryFiles(loaded));
        }
    });
}

const GERBER_EXTS: &[&str] = &[
    "gbr", "ger", "gtl", "gbl", "gts", "gbs", "gto", "gbo", "gtp", "gbp", "gko", "gm1", "gm2",
    "g1", "g2", "g3", "g4", "drl", "xln", "exc", "txt", "pho",
];

/// Triggers the native or browser file picker to open one or more Gerber/Excellon files.
pub fn request_open_gerber_files(ctx: &Context, state: &mut AppState) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = ctx;
        if let Some(paths) = rfd::FileDialog::new()
            .add_filter("Gerber / Excellon", GERBER_EXTS)
            .add_filter("All Files", &["*"])
            .pick_files()
        {
            state.dispatch(AppCommand::OpenFiles(paths));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = state;
        let Some(hub) = get_hub(ctx) else {
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            let dialog = rfd::AsyncFileDialog::new()
                .add_filter("Gerber / Excellon", GERBER_EXTS)
                .add_filter("All Files", &["*"]);
            if let Some(handles) = dialog.pick_files().await {
                let mut loaded = Vec::with_capacity(handles.len());
                for h in handles {
                    let name = h.file_name();
                    let bytes = h.read().await;
                    loaded.push((name, bytes));
                }
                if !loaded.is_empty() {
                    hub.send(UiIoAction::OpenMemoryFiles(loaded));
                }
            }
        });
    }
}

/// Triggers Save Settings (native file dialog on desktop, instant JSON download on web).
pub fn request_save_settings(ctx: &Context, state: &mut AppState) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = ctx;
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON Settings", &["json"])
            .set_file_name("settings.json")
            .save_file()
        {
            state.dispatch(AppCommand::SaveSettingsTo(path));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        if let Ok(json) = state.export_settings_json() {
            trigger_browser_download("settings.json", "application/json", json.as_bytes());
            state.status_message = Some("Downloaded settings.json".to_owned());
        }
    }
}

/// Triggers Load Settings (native file dialog on desktop, async browser picker on web).
pub fn request_load_settings(ctx: &Context, state: &mut AppState) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = ctx;
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON Settings", &["json"])
            .pick_file()
        {
            state.dispatch(AppCommand::LoadSettingsFrom(path));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = state;
        let Some(hub) = get_hub(ctx) else {
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            if let Some(h) = rfd::AsyncFileDialog::new()
                .add_filter("JSON Settings", &["json"])
                .pick_file()
                .await
            {
                let bytes = h.read().await;
                if let Ok(json) = String::from_utf8(bytes) {
                    hub.send(UiIoAction::LoadSettingsJson(json));
                }
            }
        });
    }
}

/// Triggers 3D GLB export (native save dialog on desktop, browser download on web).
pub fn request_export_glb(state: &mut AppState) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(out_path) = rfd::FileDialog::new()
            .add_filter("glTF 2.0 Binary", &["glb"])
            .set_file_name("board.glb")
            .save_file()
        {
            state.dispatch(AppCommand::ExportGlb { out_path });
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.dispatch(AppCommand::ExportGlbDownload);
    }
}

/// Triggers 3D STEP AP214 export in 3D Model mode (native save dialog on desktop, browser download on web).
pub fn request_export_step(state: &mut AppState) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(out_path) = rfd::FileDialog::new()
            .add_filter("STEP AP214 CAD", &["step", "stp"])
            .set_file_name("board.step")
            .save_file()
        {
            state.dispatch(AppCommand::ExportStep { out_path });
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        state.dispatch(AppCommand::ExportStepDownload);
    }
}

/// Triggers single-layer STL export (native save dialog on desktop, browser download on web).
pub fn request_export_stl(state: &mut AppState, layer_id: u64, layer_name: &str) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let default_name = format!("{layer_name}.stl");
        if let Some(out_path) = rfd::FileDialog::new()
            .add_filter("STL Mesh", &["stl"])
            .set_file_name(&default_name)
            .save_file()
        {
            state.dispatch(AppCommand::ExportStl { layer_id, out_path });
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = layer_name;
        state.dispatch(AppCommand::ExportStlDownload { layer_id });
    }
}

/// Loads a tiny embedded sample PCB (`wch554g`: outline, copper, soldermask) so users can explore
/// 2D, 3D Render, and 3D Model immediately without local files.
pub fn sample_pcb_files() -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "wch554g_Profile.gbr".to_owned(),
            include_bytes!("../../../../gerber_test_files/wch554g_Profile.gbr").to_vec(),
        ),
        (
            "wch554g_Copper_Signal_Bot.gbr".to_owned(),
            include_bytes!("../../../../gerber_test_files/wch554g_Copper_Signal_Bot.gbr").to_vec(),
        ),
        (
            "wch554g_Soldermask_Bot.gbr".to_owned(),
            include_bytes!("../../../../gerber_test_files/wch554g_Soldermask_Bot.gbr").to_vec(),
        ),
    ]
}

#[cfg(target_arch = "wasm32")]
pub fn trigger_browser_download(filename: &str, mime: &str, bytes: &[u8]) {
    use wasm_bindgen::JsCast;

    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(doc) = window.document() else {
        return;
    };
    let arr = js_sys::Array::new();
    arr.push(&js_sys::Uint8Array::from(bytes));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&arr, &opts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    if let Ok(el) = doc.create_element("a")
        && let Ok(anchor) = el.dyn_into::<web_sys::HtmlAnchorElement>()
    {
        anchor.set_href(&url);
        anchor.set_download(filename);
        let _ = anchor.set_attribute("style", "display:none");
        if let Some(body) = doc.body() {
            let _ = body.append_child(&anchor);
            anchor.click();
            let _ = body.remove_child(&anchor);
        }
    }
    let _ = web_sys::Url::revoke_object_url(&url);
}
