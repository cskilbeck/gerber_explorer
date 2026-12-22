use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use gerber_3d::{
    Gerber3dDrawer, PcbMeshData, PcbModelData, PcbModelInput, StepExportColors, TesselationQuality,
    build_pcb_mesh_with_options, build_pcb_model, export_glb, export_glb_bytes, export_model_glb,
    export_model_glb_bytes, export_model_step, export_model_step_bytes, export_stackup_glb,
    export_stackup_glb_bytes,
};
use gerber_geom::LayerGeometry;
use gerber_lib::{GerberFile, GerberPolarity, LayerType, Rect};

use crate::layer::{GerberLayer, color_from_string, defaults_for_layer_type};
use crate::settings::LayerSetting;

pub enum JobResult {
    LayerLoaded(Box<GerberLayer>),
    MaskBuilt {
        layer_id: u64,
        geom: Arc<LayerGeometry>,
    },
    StlExported {
        path: PathBuf,
        result: Result<usize, String>,
    },
    Pcb3dMeshBuilt {
        mesh: Arc<PcbMeshData>,
    },
    Pcb3dModelBuilt {
        model: Arc<PcbModelData>,
    },
    Pcb3dModelLodBuilt {
        generation: u64,
        model: Arc<PcbModelData>,
        mm_per_px: f32,
        roi_rect: Rect,
    },
    GlbExported {
        path: PathBuf,
        result: Result<usize, String>,
    },
    StepExported {
        path: PathBuf,
        result: Result<usize, String>,
    },
    DownloadReady {
        filename: String,
        mime: &'static str,
        bytes: Vec<u8>,
        summary: String,
    },
}

#[cfg(not(target_arch = "wasm32"))]
fn spawn_task(f: impl FnOnce() + Send + 'static) {
    rayon::spawn(f);
}

#[cfg(target_arch = "wasm32")]
fn spawn_task(f: impl FnOnce() + Send + 'static) {
    f();
}

fn build_layer_from_file(layer_id: u64, file: GerberFile, setting: &LayerSetting) -> GerberLayer {
    let layer_type = file.layer_type;
    let defaults = defaults_for_layer_type(layer_type);
    let is_outline_candidate =
        layer_type.is_band(LayerType::BOARD) || layer_type.is_band(LayerType::OUTLINE);

    let geom = Arc::new(LayerGeometry::build(&file, is_outline_candidate));

    let (index, invert, fill_color) = if setting.index == -1 {
        let inv = if file.image.info.polarity == GerberPolarity::Unspecified {
            defaults.is_inverted
        } else {
            file.image.info.polarity == GerberPolarity::Negative
        };
        (layer_type.0, inv, defaults.color)
    } else {
        (
            setting.index,
            setting.inverted,
            color_from_string(&setting.color),
        )
    };

    let name = GerberLayer::display_name(&file.filename);
    GerberLayer {
        id: layer_id,
        file: Arc::new(file),
        geom,
        index,
        visible: setting.visible,
        invert,
        is_outline_layer: false,
        name,
        layer_order: defaults.layer_order,
        fill_color,
        gpu_dirty: true,
        flags_dirty: false,
        geom_rev: 1,
        flags_rev: 1,
    }
}

pub type WakeFn = Arc<dyn Fn() + Send + Sync>;

pub struct JobRunner {
    tx: mpsc::Sender<JobResult>,
    rx: mpsc::Receiver<JobResult>,
    active_jobs: Arc<AtomicUsize>,
    active_loads: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    wake: Arc<Mutex<Option<WakeFn>>>,
    #[cfg(target_arch = "wasm32")]
    worker: Option<crate::web_worker::WebWorkerBridge>,
}

impl Default for JobRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl JobRunner {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let active_jobs = Arc::new(AtomicUsize::new(0));
        let wake = Arc::new(Mutex::new(None));
        #[cfg(target_arch = "wasm32")]
        let worker = crate::web_worker::WebWorkerBridge::try_start(
            tx.clone(),
            Arc::clone(&active_jobs),
            Arc::clone(&wake),
        );
        Self {
            tx,
            rx,
            active_jobs,
            active_loads: Arc::new(AtomicUsize::new(0)),
            cancelled: Arc::new(AtomicBool::new(false)),
            wake,
            #[cfg(target_arch = "wasm32")]
            worker,
        }
    }

    pub fn set_wake(&mut self, wake: WakeFn) {
        if let Ok(mut guard) = self.wake.lock() {
            *guard = Some(wake);
        }
    }

    fn current_wake(&self) -> Option<WakeFn> {
        self.wake.lock().ok().and_then(|g| g.clone())
    }

    pub fn notify_layer_removed(&self, layer_id: u64) {
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &self.worker {
            w.remove_layer(layer_id);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = layer_id;
    }

    pub fn notify_layers_cleared(&self) {
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &self.worker {
            w.clear_layers();
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub fn try_worker_build_mesh(
        &self,
        outline_id: Option<u64>,
        drill_ids: Vec<u64>,
        fallback_extent: Rect,
        thickness_mm: f32,
        quality: TesselationQuality,
    ) -> bool {
        let Some(w) = &self.worker else {
            return false;
        };
        w.build_mesh(
            outline_id,
            drill_ids,
            fallback_extent,
            thickness_mm,
            quality.max_deviation_mm(),
            quality.max_angle_deg(),
        );
        true
    }

    #[cfg(target_arch = "wasm32")]
    pub fn try_worker_build_model(&self, spec: crate::web_worker::WorkerModelSpec) -> bool {
        let Some(w) = &self.worker else {
            return false;
        };
        w.build_model(spec);
        true
    }

    pub fn active_jobs(&self) -> usize {
        self.active_jobs.load(Ordering::Acquire)
    }

    pub fn active_loads(&self) -> usize {
        self.active_loads.load(Ordering::Acquire)
    }

    pub fn cancel_all(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn poll_results(&self) -> Vec<JobResult> {
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            out.push(item);
        }
        out
    }

    pub fn spawn_load_gerber(&self, layer_id: u64, setting: LayerSetting) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let active_loads = self.active_loads.clone();
        let cancelled = self.cancelled.clone();
        let wake = self.current_wake();

        active_jobs.fetch_add(1, Ordering::AcqRel);
        active_loads.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    self.1.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.2 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, active_loads, wake);

            if cancelled.load(Ordering::Acquire) {
                return;
            }

            let path = PathBuf::from(&setting.filename);
            let mut file = GerberFile::new();
            if let Err(err) = file.parse_file(&path) {
                log::error!("Error loading {}: {}", setting.filename, err);
                return;
            }

            if cancelled.load(Ordering::Acquire) {
                return;
            }

            let layer = build_layer_from_file(layer_id, file, &setting);
            let _ = tx.send(JobResult::LayerLoaded(Box::new(layer)));
        });
    }

    pub fn spawn_load_gerber_bytes(
        &self,
        layer_id: u64,
        filename: String,
        bytes: Vec<u8>,
        setting: LayerSetting,
    ) {
        #[cfg(target_arch = "wasm32")]
        if let Some(w) = &self.worker {
            w.sync_layer(layer_id, &filename, &bytes);
        }

        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let active_loads = self.active_loads.clone();
        let cancelled = self.cancelled.clone();
        let wake = self.current_wake();

        active_jobs.fetch_add(1, Ordering::AcqRel);
        active_loads.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    self.1.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.2 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, active_loads, wake);

            if cancelled.load(Ordering::Acquire) {
                return;
            }

            let mut file = GerberFile::new();
            if let Err(err) = file.parse_memory_named(&filename, &bytes) {
                log::error!("Error loading {}: {}", filename, err);
                return;
            }

            if cancelled.load(Ordering::Acquire) {
                return;
            }

            let layer = build_layer_from_file(layer_id, file, &setting);
            let _ = tx.send(JobResult::LayerLoaded(Box::new(layer)));
        });
    }

    pub fn spawn_build_mask(&self, layer_id: u64, geom: Arc<LayerGeometry>) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let cancelled = self.cancelled.clone();
        let wake = self.current_wake();

        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);

            if cancelled.load(Ordering::Acquire) {
                return;
            }

            let mut cloned = (*geom).clone();
            cloned.create_mask();
            let _ = tx.send(JobResult::MaskBuilt {
                layer_id,
                geom: Arc::new(cloned),
            });
        });
    }

    pub fn spawn_export_stl(
        &self,
        out_path: PathBuf,
        source_filename: String,
        quality: TesselationQuality,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);

            let res = (|| -> Result<usize, String> {
                let mut file = GerberFile::new();
                file.parse_file(std::path::Path::new(&source_filename))
                    .map_err(|e| format!("parse failed: {}", e))?;
                let mut drawer = Gerber3dDrawer::new(quality);
                drawer.set_gerber(&file);
                drawer.extrude(0.0, 0.035);
                drawer
                    .export_stl(&out_path)
                    .map_err(|e| format!("STL write failed: {}", e))?;
                Ok(drawer.mesh_indices.len() / 3)
            })();

            let _ = tx.send(JobResult::StlExported {
                path: out_path,
                result: res,
            });
        });
    }

    pub fn spawn_build_pcb3d_mesh(
        &self,
        outline_geom: Option<Arc<LayerGeometry>>,
        drill_geoms: Vec<Arc<LayerGeometry>>,
        fallback_extent: Rect,
        thickness_mm: f32,
        quality: TesselationQuality,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let cancelled = self.cancelled.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let drill_refs: Vec<&LayerGeometry> = drill_geoms.iter().map(|g| g.as_ref()).collect();
            let mesh = build_pcb_mesh_with_options(
                outline_geom.as_deref(),
                &drill_refs,
                fallback_extent,
                thickness_mm,
                quality.max_deviation_mm(),
                quality.max_angle_deg(),
                None,
            );
            let _ = tx.send(JobResult::Pcb3dMeshBuilt {
                mesh: Arc::new(mesh),
            });
        });
    }

    pub fn spawn_export_glb(
        &self,
        out_path: PathBuf,
        mesh: Arc<PcbMeshData>,
        soldermask_rgb: [f32; 3],
        finish_rgb: [f32; 3],
        substrate_rgb: [f32; 3],
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            let res = export_glb(&out_path, &mesh, soldermask_rgb, finish_rgb, substrate_rgb)
                .map_err(|e| format!("GLB write failed: {e}"));
            let _ = tx.send(JobResult::GlbExported {
                path: out_path,
                result: res,
            });
        });
    }

    pub fn spawn_build_pcb3d_model(&self, input: PcbModelInput) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let cancelled = self.cancelled.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let model = build_pcb_model(&input);
            let _ = tx.send(JobResult::Pcb3dModelBuilt {
                model: Arc::new(model),
            });
        });
    }

    pub fn spawn_build_pcb3d_model_lod(
        &self,
        generation: u64,
        input: PcbModelInput,
        mm_per_px: f32,
        roi_rect: Rect,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let cancelled = self.cancelled.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            let model = build_pcb_model(&input);
            let _ = tx.send(JobResult::Pcb3dModelLodBuilt {
                generation,
                model: Arc::new(model),
                mm_per_px,
                roi_rect,
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_export_model_glb(
        &self,
        out_path: PathBuf,
        model: Arc<PcbModelData>,
        top_mask_rgba: [f32; 4],
        bot_mask_rgba: [f32; 4],
        finish_rgb: [f32; 3],
        silk_rgb: [f32; 3],
        substrate_rgb: [f32; 3],
        show_paste: bool,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            let res = export_model_glb(
                &out_path,
                &model,
                top_mask_rgba,
                bot_mask_rgba,
                finish_rgb,
                silk_rgb,
                substrate_rgb,
                show_paste,
            )
            .map_err(|e| format!("GLB write failed: {e}"));
            let _ = tx.send(JobResult::GlbExported {
                path: out_path,
                result: res,
            });
        });
    }

    pub fn spawn_export_stl_download(
        &self,
        filename: String,
        file: Arc<GerberFile>,
        quality: TesselationQuality,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            let mut drawer = Gerber3dDrawer::new(quality);
            drawer.set_gerber(&file);
            drawer.extrude(0.0, 0.035);
            if let Ok(bytes) = drawer.export_stl_bytes() {
                let tris = drawer.mesh_indices.len() / 3;
                let summary = format!("Exported {tris} triangles to {filename}");
                let _ = tx.send(JobResult::DownloadReady {
                    filename,
                    mime: "model/stl",
                    bytes,
                    summary,
                });
            }
        });
    }

    pub fn spawn_export_glb_download(
        &self,
        filename: String,
        mesh: Arc<PcbMeshData>,
        soldermask_rgb: [f32; 3],
        finish_rgb: [f32; 3],
        substrate_rgb: [f32; 3],
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            if let Ok((bytes, tris)) =
                export_glb_bytes(&mesh, soldermask_rgb, finish_rgb, substrate_rgb)
            {
                let summary = format!("Exported 3D board ({tris} triangles) to {filename}");
                let _ = tx.send(JobResult::DownloadReady {
                    filename,
                    mime: "model/gltf-binary",
                    bytes,
                    summary,
                });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_export_model_glb_download(
        &self,
        filename: String,
        model: Arc<PcbModelData>,
        top_mask_rgba: [f32; 4],
        bot_mask_rgba: [f32; 4],
        finish_rgb: [f32; 3],
        silk_rgb: [f32; 3],
        substrate_rgb: [f32; 3],
        show_paste: bool,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            if let Ok((bytes, tris)) = export_model_glb_bytes(
                &model,
                top_mask_rgba,
                bot_mask_rgba,
                finish_rgb,
                silk_rgb,
                substrate_rgb,
                show_paste,
            ) {
                let summary = format!("Exported 3D board ({tris} triangles) to {filename}");
                let _ = tx.send(JobResult::DownloadReady {
                    filename,
                    mime: "model/gltf-binary",
                    bytes,
                    summary,
                });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_export_stackup_glb(
        &self,
        out_path: PathBuf,
        input: PcbModelInput,
        top_mask_rgba: [f32; 4],
        bot_mask_rgba: [f32; 4],
        finish_rgb: [f32; 3],
        silk_rgb: [f32; 3],
        substrate_rgb: [f32; 3],
        show_paste: bool,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            let res = export_stackup_glb(
                &out_path,
                &input,
                top_mask_rgba,
                bot_mask_rgba,
                finish_rgb,
                silk_rgb,
                substrate_rgb,
                show_paste,
            )
            .map_err(|e| format!("GLB write failed: {e}"));
            let _ = tx.send(JobResult::GlbExported {
                path: out_path,
                result: res,
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_export_stackup_glb_download(
        &self,
        filename: String,
        input: PcbModelInput,
        top_mask_rgba: [f32; 4],
        bot_mask_rgba: [f32; 4],
        finish_rgb: [f32; 3],
        silk_rgb: [f32; 3],
        substrate_rgb: [f32; 3],
        show_paste: bool,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            if let Ok((bytes, tris)) = export_stackup_glb_bytes(
                &input,
                top_mask_rgba,
                bot_mask_rgba,
                finish_rgb,
                silk_rgb,
                substrate_rgb,
                show_paste,
            ) {
                let summary = format!("Exported 3D board ({tris} triangles) to {filename}");
                let _ = tx.send(JobResult::DownloadReady {
                    filename,
                    mime: "model/gltf-binary",
                    bytes,
                    summary,
                });
            }
        });
    }

    pub fn spawn_export_model_step(
        &self,
        out_path: PathBuf,
        input: PcbModelInput,
        colors: StepExportColors,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            let res = export_model_step(&out_path, &input, colors)
                .map_err(|e| format!("STEP write failed: {e}"));
            let _ = tx.send(JobResult::StepExported {
                path: out_path,
                result: res,
            });
        });
    }

    pub fn spawn_export_model_step_download(
        &self,
        filename: String,
        input: PcbModelInput,
        colors: StepExportColors,
    ) {
        let tx = self.tx.clone();
        let active_jobs = self.active_jobs.clone();
        let wake = self.current_wake();
        active_jobs.fetch_add(1, Ordering::AcqRel);

        spawn_task(move || {
            struct Guard(Arc<AtomicUsize>, Option<WakeFn>);
            impl Drop for Guard {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::Release);
                    if let Some(w) = &self.1 {
                        w();
                    }
                }
            }
            let _guard = Guard(active_jobs, wake);
            if let Ok((bytes, solids)) = export_model_step_bytes(&input, colors) {
                let summary = format!("Exported 3D STEP ({solids} solids) to {filename}");
                let _ = tx.send(JobResult::DownloadReady {
                    filename,
                    mime: "application/step",
                    bytes,
                    summary,
                });
            }
        });
    }
}
