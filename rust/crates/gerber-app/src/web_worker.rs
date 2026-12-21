//! Main-thread bridge to the dedicated `gerber-worker` Web Worker for non-blocking 3D mesh,
//! 3D Model stackup, and zoomed-in ROI LOD computation on `wasm32`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use gerber_3d::{decode_pcb_mesh, decode_pcb_model};
use gerber_lib::{Rect, Vec2d};
use serde::{Deserialize, Serialize};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::jobs::{JobResult, WakeFn};

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WorkerReq<'a> {
    SyncLayer {
        layer_id: u64,
        filename: &'a str,
    },
    RemoveLayer {
        layer_id: u64,
    },
    ClearLayers,
    BuildMesh {
        outline_id: Option<u64>,
        drill_ids: Vec<u64>,
        fallback_extent: [f64; 4],
        thickness_mm: f32,
        dev_mm: f64,
        max_angle_deg: f64,
    },
    BuildModel {
        is_lod: bool,
        generation: u64,
        mm_per_px: f32,
        outline_id: Option<u64>,
        drill_ids: Vec<u64>,
        fallback_extent: [f64; 4],
        thickness_mm: f32,
        quality_idx: i32,
        custom_limits: Option<[f64; 2]>,
        clip_rect: Option<[f64; 4]>,
        top_copper: Vec<u64>,
        top_mask: Vec<u64>,
        top_silk: Vec<u64>,
        top_paste: Vec<u64>,
        bottom_copper: Vec<u64>,
        bottom_mask: Vec<u64>,
        bottom_silk: Vec<u64>,
        bottom_paste: Vec<u64>,
        inner_copper: Vec<u64>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WorkerResp {
    Ready,
    MeshBuilt,
    ModelBuilt,
    ModelLodBuilt {
        generation: u64,
        mm_per_px: f32,
        roi_rect: [f64; 4],
    },
}

pub struct WorkerModelSpec {
    pub is_lod: bool,
    pub generation: u64,
    pub mm_per_px: f32,
    pub outline_id: Option<u64>,
    pub drill_ids: Vec<u64>,
    pub fallback_extent: Rect,
    pub thickness_mm: f32,
    pub quality_idx: i32,
    pub custom_limits: Option<(f64, f64)>,
    pub clip_rect: Option<Rect>,
    pub top_copper: Vec<u64>,
    pub top_mask: Vec<u64>,
    pub top_silk: Vec<u64>,
    pub top_paste: Vec<u64>,
    pub bottom_copper: Vec<u64>,
    pub bottom_mask: Vec<u64>,
    pub bottom_silk: Vec<u64>,
    pub bottom_paste: Vec<u64>,
    pub inner_copper: Vec<u64>,
}

fn rect_to_arr(r: Rect) -> [f64; 4] {
    [r.min_pos.x, r.min_pos.y, r.max_pos.x, r.max_pos.y]
}

fn arr_to_rect(a: [f64; 4]) -> Rect {
    Rect {
        min_pos: Vec2d::new(a[0], a[1]),
        max_pos: Vec2d::new(a[2], a[3]),
    }
}

fn post_raw(worker: &web_sys::Worker, meta: &str, payload: Option<&[u8]>) {
    let msg = js_sys::Array::new();
    msg.push(&JsValue::from_str(meta));
    if let Some(bytes) = payload {
        let u8a = js_sys::Uint8Array::from(bytes);
        let ab = u8a.buffer();
        msg.push(&ab);
        let transfer = js_sys::Array::new();
        transfer.push(&ab);
        let _ = worker.post_message_with_transfer(&msg, &transfer);
    } else {
        let _ = worker.post_message(&msg);
    }
}

type PendingQueue = Rc<RefCell<Vec<(String, Option<Vec<u8>>)>>>;

pub struct WebWorkerBridge {
    worker: web_sys::Worker,
    ready: Rc<Cell<bool>>,
    pending: PendingQueue,
    active_jobs: Arc<AtomicUsize>,
    _onmessage: Closure<dyn FnMut(web_sys::MessageEvent)>,
}

/// Extracts the content hash from Trunk's `<link rel="preload" as="fetch" href="./gerber-viewer-<hash>_bg.wasm">`
/// so the Web Worker scripts can be cache-busted in lockstep with the main bundle.
fn detect_build_hash() -> Option<String> {
    let doc = web_sys::window()?.document()?;
    let el = doc
        .query_selector("link[rel='preload'][as='fetch']")
        .ok()??;
    let href = el.get_attribute("href")?;
    let stem = href.rsplit('/').next()?.strip_suffix("_bg.wasm")?;
    let hash = stem.rsplit('-').next()?;
    if hash.len() >= 8 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hash.to_string())
    } else {
        None
    }
}

/// Spawns the `gerber-worker` Web Worker, appending `?v=<build_hash>` to both `gerber-worker.js`
/// and `gerber-worker_bg.wasm` via an inline Blob shim so CDN caches (e.g. Cloudflare) never serve
/// stale worker assets after a new deploy. Falls back to `./gerber-worker_loader.js`.
fn spawn_worker() -> Option<(web_sys::Worker, Option<String>)> {
    if let Some(hash) = detect_build_hash()
        && let Some(base_href) = web_sys::window().and_then(|w| w.location().href().ok())
        && let Ok(js_url) = web_sys::Url::new_with_base(&format!("./gerber-worker.js?v={hash}"), &base_href)
        && let Ok(wasm_url) =
            web_sys::Url::new_with_base(&format!("./gerber-worker_bg.wasm?v={hash}"), &base_href)
    {
        let script = format!(
            "importScripts({:?});wasm_bindgen({{ module_or_path: {:?} }});",
            js_url.href(),
            wasm_url.href()
        );
        let parts = js_sys::Array::of1(&JsValue::from_str(&script));
        let opts = web_sys::BlobPropertyBag::new();
        opts.set_type("application/javascript");
        if let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &opts)
            && let Ok(blob_url) = web_sys::Url::create_object_url_with_blob(&blob)
        {
            if let Ok(worker) = web_sys::Worker::new(&blob_url) {
                return Some((worker, Some(blob_url)));
            }
            let _ = web_sys::Url::revoke_object_url(&blob_url);
        }
    }
    web_sys::Worker::new("./gerber-worker_loader.js")
        .ok()
        .map(|w| (w, None))
}

impl WebWorkerBridge {
    pub fn try_start(
        tx: mpsc::Sender<JobResult>,
        active_jobs: Arc<AtomicUsize>,
        wake: Arc<Mutex<Option<WakeFn>>>,
    ) -> Option<Self> {
        let (worker, mut blob_url) = spawn_worker()?;
        let ready = Rc::new(Cell::new(false));
        let pending: PendingQueue = Rc::new(RefCell::new(Vec::new()));

        let ready_cb = Rc::clone(&ready);
        let pending_cb = Rc::clone(&pending);
        let worker_cb = worker.clone();
        let active_cb = Arc::clone(&active_jobs);

        let onmessage = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(
            move |ev: web_sys::MessageEvent| {
                let Ok(arr) = ev.data().dyn_into::<js_sys::Array>() else {
                    return;
                };
                let Some(meta_str) = arr.get(0).as_string() else {
                    return;
                };
                let Ok(resp) = serde_json::from_str::<WorkerResp>(&meta_str) else {
                    return;
                };

                let wake_ui = || {
                    if let Ok(guard) = wake.lock()
                        && let Some(w) = guard.as_ref()
                    {
                        w();
                    }
                };

                match resp {
                    WorkerResp::Ready => {
                        if let Some(url) = blob_url.take() {
                            let _ = web_sys::Url::revoke_object_url(&url);
                        }
                        ready_cb.set(true);
                        let queued: Vec<_> = pending_cb.borrow_mut().drain(..).collect();
                        for (m, p) in queued {
                            post_raw(&worker_cb, &m, p.as_deref());
                        }
                    }
                    WorkerResp::MeshBuilt => {
                        active_cb.fetch_sub(1, Ordering::Release);
                        if let Ok(ab) = arr.get(1).dyn_into::<js_sys::ArrayBuffer>() {
                            let bytes = js_sys::Uint8Array::new(&ab).to_vec();
                            if let Some(mesh) = decode_pcb_mesh(&bytes) {
                                let _ = tx.send(JobResult::Pcb3dMeshBuilt {
                                    mesh: Arc::new(mesh),
                                });
                            }
                        }
                        wake_ui();
                    }
                    WorkerResp::ModelBuilt => {
                        active_cb.fetch_sub(1, Ordering::Release);
                        if let Ok(ab) = arr.get(1).dyn_into::<js_sys::ArrayBuffer>() {
                            let bytes = js_sys::Uint8Array::new(&ab).to_vec();
                            if let Some(model) = decode_pcb_model(&bytes) {
                                let _ = tx.send(JobResult::Pcb3dModelBuilt {
                                    model: Arc::new(model),
                                });
                            }
                        }
                        wake_ui();
                    }
                    WorkerResp::ModelLodBuilt {
                        generation,
                        mm_per_px,
                        roi_rect,
                    } => {
                        active_cb.fetch_sub(1, Ordering::Release);
                        if let Ok(ab) = arr.get(1).dyn_into::<js_sys::ArrayBuffer>() {
                            let bytes = js_sys::Uint8Array::new(&ab).to_vec();
                            if let Some(model) = decode_pcb_model(&bytes) {
                                let _ = tx.send(JobResult::Pcb3dModelLodBuilt {
                                    generation,
                                    model: Arc::new(model),
                                    mm_per_px,
                                    roi_rect: arr_to_rect(roi_rect),
                                });
                            }
                        }
                        wake_ui();
                    }
                }
            },
        );

        worker.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
        Some(Self {
            worker,
            ready,
            pending,
            active_jobs,
            _onmessage: onmessage,
        })
    }

    fn send(&self, req: &WorkerReq<'_>, payload: Option<&[u8]>) {
        let Ok(meta) = serde_json::to_string(req) else {
            return;
        };
        if self.ready.get() {
            post_raw(&self.worker, &meta, payload);
        } else {
            self.pending
                .borrow_mut()
                .push((meta, payload.map(|b| b.to_vec())));
        }
    }

    pub fn sync_layer(&self, layer_id: u64, filename: &str, bytes: &[u8]) {
        self.send(
            &WorkerReq::SyncLayer { layer_id, filename },
            Some(bytes),
        );
    }

    pub fn remove_layer(&self, layer_id: u64) {
        self.send(&WorkerReq::RemoveLayer { layer_id }, None);
    }

    pub fn clear_layers(&self) {
        self.send(&WorkerReq::ClearLayers, None);
    }

    pub fn build_mesh(
        &self,
        outline_id: Option<u64>,
        drill_ids: Vec<u64>,
        fallback_extent: Rect,
        thickness_mm: f32,
        dev_mm: f64,
        max_angle_deg: f64,
    ) {
        self.active_jobs.fetch_add(1, Ordering::AcqRel);
        self.send(
            &WorkerReq::BuildMesh {
                outline_id,
                drill_ids,
                fallback_extent: rect_to_arr(fallback_extent),
                thickness_mm,
                dev_mm,
                max_angle_deg,
            },
            None,
        );
    }

    pub fn build_model(&self, spec: WorkerModelSpec) {
        self.active_jobs.fetch_add(1, Ordering::AcqRel);
        self.send(
            &WorkerReq::BuildModel {
                is_lod: spec.is_lod,
                generation: spec.generation,
                mm_per_px: spec.mm_per_px,
                outline_id: spec.outline_id,
                drill_ids: spec.drill_ids,
                fallback_extent: rect_to_arr(spec.fallback_extent),
                thickness_mm: spec.thickness_mm,
                quality_idx: spec.quality_idx,
                custom_limits: spec.custom_limits.map(|(d, a)| [d, a]),
                clip_rect: spec.clip_rect.map(rect_to_arr),
                top_copper: spec.top_copper,
                top_mask: spec.top_mask,
                top_silk: spec.top_silk,
                top_paste: spec.top_paste,
                bottom_copper: spec.bottom_copper,
                bottom_mask: spec.bottom_mask,
                bottom_silk: spec.bottom_silk,
                bottom_paste: spec.bottom_paste,
                inner_copper: spec.inner_copper,
            },
            None,
        );
    }
}

impl Drop for WebWorkerBridge {
    fn drop(&mut self) {
        self.worker.set_onmessage(None);
        self.worker.terminate();
    }
}
