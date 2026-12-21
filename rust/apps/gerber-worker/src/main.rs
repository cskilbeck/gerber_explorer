//! Dedicated Web Worker binary for off-main-thread 3D PCB mesh, physical 3D Model stackup,
//! and zoomed-in ultra-high-res ROI LOD geometry generation.

#[cfg(not(target_arch = "wasm32"))]
fn main() {}

#[cfg(target_arch = "wasm32")]
fn main() {
    worker_impl::run();
}

#[cfg(target_arch = "wasm32")]
mod worker_impl {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;
    use std::sync::Arc;

    use gerber_3d::{
        PcbModelInput, TesselationQuality, build_pcb_mesh_with_options, build_pcb_model,
        encode_pcb_mesh, encode_pcb_model,
    };
    use gerber_geom::LayerGeometry;
    use gerber_lib::{GerberFile, LayerType, Rect, Vec2d};
    use serde::{Deserialize, Serialize};
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::*;

    struct CachedLayer {
        file: Arc<GerberFile>,
        geom: Arc<LayerGeometry>,
    }

    #[derive(Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    enum WorkerReq {
        SyncLayer {
            layer_id: u64,
            filename: String,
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

    #[derive(Serialize)]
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

    fn rect_from_arr(a: [f64; 4]) -> Rect {
        Rect {
            min_pos: Vec2d::new(a[0], a[1]),
            max_pos: Vec2d::new(a[2], a[3]),
        }
    }

    fn post_response(
        scope: &web_sys::DedicatedWorkerGlobalScope,
        resp: &WorkerResp,
        payload: Option<&[u8]>,
    ) {
        let Ok(meta) = serde_json::to_string(resp) else {
            return;
        };
        let msg = js_sys::Array::new();
        msg.push(&JsValue::from_str(&meta));
        if let Some(bytes) = payload {
            let u8a = js_sys::Uint8Array::from(bytes);
            let ab = u8a.buffer();
            msg.push(&ab);
            let transfer = js_sys::Array::new();
            transfer.push(&ab);
            let _ = scope.post_message_with_transfer(&msg, &transfer);
        } else {
            let _ = scope.post_message(&msg);
        }
    }

    pub fn run() {
        console_error_panic_hook::set_once();
        let _ = console_log::init_with_level(log::Level::Info);

        let Ok(scope) = js_sys::global().dyn_into::<web_sys::DedicatedWorkerGlobalScope>() else {
            return;
        };

        let cache: Rc<RefCell<HashMap<u64, CachedLayer>>> = Rc::new(RefCell::new(HashMap::new()));
        let scope_cb = scope.clone();

        let onmessage = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
            let Ok(arr) = ev.data().dyn_into::<js_sys::Array>() else {
                return;
            };
            let Some(meta_str) = arr.get(0).as_string() else {
                return;
            };
            let Ok(req) = serde_json::from_str::<WorkerReq>(&meta_str) else {
                return;
            };

            match req {
                WorkerReq::SyncLayer { layer_id, filename } => {
                    let buf_val = arr.get(1);
                    let Ok(ab) = buf_val.dyn_into::<js_sys::ArrayBuffer>() else {
                        return;
                    };
                    let bytes = js_sys::Uint8Array::new(&ab).to_vec();
                    let mut file = GerberFile::new();
                    if let Err(e) = file.parse_memory_named(&filename, &bytes) {
                        log::warn!("worker failed to parse {filename}: {e}");
                        return;
                    }
                    let lt = file.layer_type;
                    let is_outline_cand =
                        lt.is_band(LayerType::BOARD) || lt.is_band(LayerType::OUTLINE);
                    let geom = Arc::new(LayerGeometry::build(&file, is_outline_cand));
                    cache.borrow_mut().insert(
                        layer_id,
                        CachedLayer {
                            file: Arc::new(file),
                            geom,
                        },
                    );
                }
                WorkerReq::RemoveLayer { layer_id } => {
                    cache.borrow_mut().remove(&layer_id);
                }
                WorkerReq::ClearLayers => {
                    cache.borrow_mut().clear();
                }
                WorkerReq::BuildMesh {
                    outline_id,
                    drill_ids,
                    fallback_extent,
                    thickness_mm,
                    dev_mm,
                    max_angle_deg,
                } => {
                    let map = cache.borrow();
                    let outline = outline_id.and_then(|id| map.get(&id)).map(|c| c.geom.as_ref());
                    let drills: Vec<&LayerGeometry> = drill_ids
                        .iter()
                        .filter_map(|id| map.get(id))
                        .map(|c| c.geom.as_ref())
                        .collect();
                    let mesh = build_pcb_mesh_with_options(
                        outline,
                        &drills,
                        rect_from_arr(fallback_extent),
                        thickness_mm,
                        dev_mm,
                        max_angle_deg,
                        None,
                    );
                    let bytes = encode_pcb_mesh(&mesh);
                    post_response(&scope_cb, &WorkerResp::MeshBuilt, Some(&bytes));
                }
                WorkerReq::BuildModel {
                    is_lod,
                    generation,
                    mm_per_px,
                    outline_id,
                    drill_ids,
                    fallback_extent,
                    thickness_mm,
                    quality_idx,
                    custom_limits,
                    clip_rect,
                    top_copper,
                    top_mask,
                    top_silk,
                    top_paste,
                    bottom_copper,
                    bottom_mask,
                    bottom_silk,
                    bottom_paste,
                    inner_copper,
                } => {
                    let map = cache.borrow();
                    let get_files = |ids: &[u64]| -> Vec<Arc<GerberFile>> {
                        ids.iter()
                            .filter_map(|id| map.get(id))
                            .map(|c| Arc::clone(&c.file))
                            .collect()
                    };
                    let outline_geom = outline_id
                        .and_then(|id| map.get(&id))
                        .map(|c| Arc::clone(&c.geom));
                    let drill_geoms: Vec<Arc<LayerGeometry>> = drill_ids
                        .iter()
                        .filter_map(|id| map.get(id))
                        .map(|c| Arc::clone(&c.geom))
                        .collect();
                    let input = PcbModelInput {
                        outline_geom,
                        drill_geoms,
                        fallback_extent: rect_from_arr(fallback_extent),
                        thickness_mm,
                        quality: TesselationQuality::from_index(quality_idx),
                        custom_limits: custom_limits.map(|l| (l[0], l[1])),
                        clip_rect: clip_rect.map(rect_from_arr),
                        top_copper: get_files(&top_copper),
                        top_mask: get_files(&top_mask),
                        top_silk: get_files(&top_silk),
                        top_paste: get_files(&top_paste),
                        bottom_copper: get_files(&bottom_copper),
                        bottom_mask: get_files(&bottom_mask),
                        bottom_silk: get_files(&bottom_silk),
                        bottom_paste: get_files(&bottom_paste),
                        inner_copper: get_files(&inner_copper),
                    };
                    let model = build_pcb_model(&input);
                    let bytes = encode_pcb_model(&model);
                    if is_lod {
                        post_response(
                            &scope_cb,
                            &WorkerResp::ModelLodBuilt {
                                generation,
                                mm_per_px,
                                roi_rect: clip_rect.unwrap_or([0.0; 4]),
                            },
                            Some(&bytes),
                        );
                    } else {
                        post_response(&scope_cb, &WorkerResp::ModelBuilt, Some(&bytes));
                    }
                }
            }
        });

        scope.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
        onmessage.forget();

        post_response(&scope, &WorkerResp::Ready, None);
    }
}
