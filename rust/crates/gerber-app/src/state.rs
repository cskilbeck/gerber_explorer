use std::path::{Path, PathBuf};

use gerber_3d::{PcbModelInput, TesselationQuality};
use gerber_geom::{LayerEntity, entity_flags};
use gerber_lib::{LayerType, Rect, Vec2d};

use crate::camera::{AspectCorrection, CameraState, correct_aspect_ratio};
use crate::jobs::{JobResult, JobRunner, WakeFn};
use crate::layer::{FALLBACK_LAYER_COLORS, GerberLayer, color_to_string};
use crate::settings::{
    BoardView, ColorSetting, LayerSetting, Settings, ThemePreference, Units, default_settings_path,
};
use crate::view3d::{
    Camera3dPreset, CurveQuality, MapResolution, OrbitMode, Pcb3dState, ProjectionMode,
    SoldermaskPreset, SurfaceFinish, View3dMode,
};

const DRAG_SELECT_OFFSET_START_DIST: f64 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseDragAction {
    #[default]
    None,
    Pan,
    Zoom,
    ZoomSelect,
    MaybeSelect,
    Select,
}

#[derive(Clone, Debug, Default)]
pub struct MeasureState {
    pub active_mode: bool,
    pub dragging: bool,
    pub line_visible: bool,
    pub start_world: Vec2d,
    pub end_world: Vec2d,
}

#[derive(Clone, Debug)]
pub enum AppCommand {
    OpenFiles(Vec<PathBuf>),
    OpenMemoryFiles(Vec<(String, Vec<u8>)>),
    SaveSettingsTo(PathBuf),
    LoadSettingsFrom(PathBuf),
    LoadSettingsJson(String),
    CloseAllLayers,
    TogglePreferences,
    FitToViewport,
    ToggleFlipX,
    ToggleFlipY,
    ToggleToolbar,
    ToggleWireframe,
    ToggleShowAxes,
    ToggleShowExtent,
    SetBoardView(BoardView),
    NextBoardView,
    SetUnits(Units),
    SetMsaa(i32),
    SetTheme(ThemePreference),
    SetLanguage(String),
    SetStlQuality(i32),
    SelectLayer(Option<u64>),
    ToggleLayerVisible(u64),
    SetLayerColor(u64, [f32; 4]),
    ToggleLayerInvert(u64),
    ToggleIsolateSelected,
    SetOutlineLayer(Option<u64>),
    DeleteLayer(u64),
    ReorderLayer { dragged_id: u64, target_id: u64, before: bool },
    ExportStl { layer_id: u64, out_path: PathBuf },
    ExportStlDownload { layer_id: u64 },
    Toggle3dView,
    Set3dView(bool),
    Set3dMode(View3dMode),
    Set3dCurveQuality(CurveQuality),
    Set3dCameraPreset(Camera3dPreset),
    Set3dSoldermask(SoldermaskPreset),
    Set3dFinish(SurfaceFinish),
    Set3dMapResolution(MapResolution),
    Set3dOrbitMode(OrbitMode),
    Set3dProjection(ProjectionMode),
    Set3dThickness(f32),
    ExportGlb { out_path: PathBuf },
    ExportGlbDownload,
}

pub struct AppState {
    pub settings: Settings,
    pub settings_path: PathBuf,
    pub camera: CameraState,
    pub layers: Vec<GerberLayer>,
    pub selected_layer_id: Option<u64>,
    pub isolate_selected_layer: bool,

    pub active_entities: Vec<usize>,
    pub active_entity_cycle: usize,
    pub active_entity_idx: Option<usize>,

    pub mouse_mode: MouseDragAction,
    pub mouse_pos: Vec2d,
    pub prev_mouse_pos: Vec2d,
    pub world_mouse_pos: Vec2d,
    pub drag_start_pos: Vec2d,
    pub drag_cur_pos: Vec2d,
    pub drag_rect: Rect,
    pub zoom_anchor_world: Vec2d,

    pub measure: MeasureState,

    pub show_preferences: bool,
    pub show_close_all_confirm: bool,
    pub status_message: Option<String>,

    pub view3d: Pcb3dState,

    pub removed_gpu_layers: Vec<u64>,
    /// Completed in-memory exports `(filename, mime, bytes)` queued for browser download on web.
    pub pending_downloads: Vec<(String, &'static str, Vec<u8>)>,

    next_layer_id: u64,
    next_fallback_color: usize,
    pub jobs: JobRunner,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new_empty() -> Self {
        let settings_path = default_settings_path();
        Self {
            settings: Settings::default(),
            settings_path,
            camera: CameraState::default(),
            layers: Vec::new(),
            selected_layer_id: None,
            isolate_selected_layer: false,
            active_entities: Vec::new(),
            active_entity_cycle: 0,
            active_entity_idx: None,
            mouse_mode: MouseDragAction::None,
            mouse_pos: Vec2d::ZERO,
            prev_mouse_pos: Vec2d::ZERO,
            world_mouse_pos: Vec2d::ZERO,
            drag_start_pos: Vec2d::ZERO,
            drag_cur_pos: Vec2d::ZERO,
            drag_rect: Rect::default(),
            zoom_anchor_world: Vec2d::ZERO,
            measure: MeasureState::default(),
            show_preferences: false,
            show_close_all_confirm: false,
            status_message: None,
            view3d: Pcb3dState::default(),
            removed_gpu_layers: Vec::new(),
            pending_downloads: Vec::new(),
            next_layer_id: 1,
            next_fallback_color: 0,
            jobs: JobRunner::new(),
        }
    }

    pub fn new() -> Self {
        let mut state = Self::new_empty();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let settings_path = state.settings_path.clone();
            if let Some(loaded) = Settings::load_from_path(&settings_path) {
                state.apply_loaded_settings(loaded);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(loaded) = Settings::load_web_storage() {
            state.apply_loaded_settings(loaded);
        }
        state
    }

    pub fn set_wake(&mut self, wake: WakeFn) {
        self.jobs.set_wake(wake);
    }

    fn apply_loaded_settings(&mut self, mut loaded: Settings) {
        loaded.clamp_valid();
        let files = loaded.files.clone();
        self.settings = loaded;
        self.sync_flip();
        self.sync_3d_from_settings();
        for f in files {
            if !f.filename.is_empty() && Path::new(&f.filename).exists() {
                self.add_gerber(f);
            }
        }
    }

    fn sync_3d_from_settings(&mut self) {
        let s = &self.settings;
        self.view3d.enabled = s.view_3d;
        self.view3d.settings.mode = View3dMode::from_key(&s.pcb3d_mode);
        self.view3d.settings.curve_quality = CurveQuality::from_key(&s.pcb3d_curve_quality);
        self.view3d.settings.thickness_mm = s.pcb3d_thickness_mm;
        self.view3d.settings.soldermask = SoldermaskPreset::from_key(&s.pcb3d_soldermask);
        self.view3d.settings.finish = SurfaceFinish::from_key(&s.pcb3d_finish);
        self.view3d.settings.map_resolution = MapResolution::from_dim(s.pcb3d_map_resolution);
        let orbit = OrbitMode::from_key(&s.pcb3d_orbit_mode);
        let proj = ProjectionMode::from_key(&s.pcb3d_projection);
        self.view3d.settings.orbit_mode = orbit;
        self.view3d.settings.projection = proj;
        self.view3d.camera.set_orbit_mode(orbit);
        self.view3d.camera.set_projection(proj);
        self.view3d.settings.silkscreen_color = [
            s.pcb3d_silkscreen_color.r,
            s.pcb3d_silkscreen_color.g,
            s.pcb3d_silkscreen_color.b,
        ];
        self.view3d.settings.substrate_color = [
            s.pcb3d_substrate_color.r,
            s.pcb3d_substrate_color.g,
            s.pcb3d_substrate_color.b,
        ];
        self.view3d.settings.show_paste = s.pcb3d_show_paste;
        self.view3d.settings.explode_mm = s.pcb3d_explode_mm;
        self.view3d.mesh_dirty = true;
        self.view3d.model_dirty = true;
        self.view3d.invalidate_model_lod();
    }

    fn sync_3d_to_settings(&mut self) {
        let v = &self.view3d;
        let s = &mut self.settings;
        s.view_3d = v.enabled;
        s.pcb3d_mode = v.settings.mode.as_key().to_owned();
        s.pcb3d_curve_quality = v.settings.curve_quality.as_key().to_owned();
        s.pcb3d_thickness_mm = v.settings.thickness_mm;
        s.pcb3d_soldermask = v.settings.soldermask.as_key().to_owned();
        s.pcb3d_finish = v.settings.finish.as_key().to_owned();
        s.pcb3d_map_resolution = v.settings.map_resolution.max_dim();
        s.pcb3d_orbit_mode = v.settings.orbit_mode.as_key().to_owned();
        s.pcb3d_projection = v.settings.projection.as_key().to_owned();
        s.pcb3d_silkscreen_color = ColorSetting::new(
            v.settings.silkscreen_color[0],
            v.settings.silkscreen_color[1],
            v.settings.silkscreen_color[2],
            1.0,
        );
        s.pcb3d_substrate_color = ColorSetting::new(
            v.settings.substrate_color[0],
            v.settings.substrate_color[1],
            v.settings.substrate_color[2],
            1.0,
        );
        s.pcb3d_show_paste = v.settings.show_paste;
        s.pcb3d_explode_mm = v.settings.explode_mm;
    }

    pub fn save_settings_default(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let save_files = self.jobs.active_loads() == 0;
            let path = self.settings_path.clone();
            self.save_settings_to(&path, save_files);
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.sync_3d_to_settings();
            self.settings.files.clear();
            self.settings.save_web_storage();
        }
    }

    pub fn export_settings_json(&mut self) -> Result<String, String> {
        self.sync_3d_to_settings();
        self.settings.to_json_string().map_err(|e| e.to_string())
    }

    pub fn save_settings_to(&mut self, path: &Path, save_files: bool) {
        self.sync_3d_to_settings();
        if save_files {
            self.settings.files.clear();
            for (idx, layer) in (1..).zip(self.layers.iter().rev()) {
                self.settings.files.push(LayerSetting {
                    filename: layer.filename().to_owned(),
                    color: color_to_string(layer.fill_color),
                    visible: layer.visible,
                    inverted: layer.invert,
                    index: idx,
                });
            }
        }
        if let Err(e) = self.settings.save_to_path(path) {
            log::error!("Failed to save settings to {:?}: {}", path, e);
        }
    }

    pub fn sync_flip(&mut self) {
        self.camera.flip_xy = Vec2d::new(
            if self.settings.flip_x { -1.0 } else { 1.0 },
            if self.settings.flip_y { -1.0 } else { 1.0 },
        );
    }

    pub fn add_gerber(&mut self, setting: LayerSetting) {
        let id = self.next_layer_id;
        self.next_layer_id += 1;
        self.jobs.spawn_load_gerber(id, setting);
    }

    pub fn open_memory_files(&mut self, files: Vec<(String, Vec<u8>)>) {
        for (name, bytes) in files {
            let color = FALLBACK_LAYER_COLORS[self.next_fallback_color % FALLBACK_LAYER_COLORS.len()];
            self.next_fallback_color += 1;
            let id = self.next_layer_id;
            self.next_layer_id += 1;
            self.jobs.spawn_load_gerber_bytes(
                id,
                name.clone(),
                bytes,
                LayerSetting {
                    filename: name,
                    color: color_to_string(color),
                    visible: true,
                    inverted: false,
                    index: -1,
                },
            );
        }
    }

    pub fn open_paths(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            let color = FALLBACK_LAYER_COLORS[self.next_fallback_color % FALLBACK_LAYER_COLORS.len()];
            self.next_fallback_color += 1;
            self.add_gerber(LayerSetting {
                filename: p.to_string_lossy().into_owned(),
                color: color_to_string(color),
                visible: true,
                inverted: false,
                index: -1,
            });
        }
    }

    pub fn poll_jobs(&mut self) -> bool {
        let results = self.jobs.poll_results();
        if results.is_empty() {
            return false;
        }
        let mut loaded_any = false;
        for res in results {
            match res {
                JobResult::LayerLoaded(mut layer) => {
                    let lt = layer.layer_type();
                    let is_outline_candidate =
                        lt.is_band(LayerType::BOARD) || lt.is_band(LayerType::OUTLINE);
                    let adopt_outline = is_outline_candidate && self.outline_layer_id().is_none();
                    if adopt_outline {
                        layer.is_outline_layer = true;
                    } else if layer.geom.got_mask {
                        layer.geom_mut().clear_mask();
                    }
                    layer.mark_geom_dirty();
                    self.layers.insert(0, *layer);
                    self.layers.sort_by_key(|l| std::cmp::Reverse(l.index));
                    loaded_any = true;
                }
                JobResult::MaskBuilt { layer_id, geom } => {
                    if let Some(l) = self.layer_by_id_mut(layer_id) {
                        l.geom = geom;
                        l.mark_geom_dirty();
                    }
                    self.view3d.mesh_dirty = true;
                    self.view3d.model_dirty = true;
                    self.view3d.invalidate_model_lod();
                }
                JobResult::StlExported { path, result } => match result {
                    Ok(tris) => {
                        self.status_message = Some(format!(
                            "Exported {} triangles to {}",
                            tris,
                            path.file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        ));
                    }
                    Err(e) => {
                        self.status_message = Some(format!("STL export failed: {}", e));
                    }
                },
                JobResult::Pcb3dMeshBuilt { mesh } => {
                    let br = mesh.board_rect;
                    self.view3d.mesh = mesh;
                    self.view3d.mesh_rev = self.view3d.mesh_rev.wrapping_add(1).max(1);
                    if !self.view3d.fitted_once && br.width() > 1e-3 && br.height() > 1e-3 {
                        self.view3d.camera.fit_board(br.width(), br.height());
                        self.view3d.fitted_once = true;
                    }
                }
                JobResult::Pcb3dModelBuilt { model } => {
                    let br = model.board_rect;
                    self.view3d.model = model;
                    self.view3d.model_rev = self.view3d.model_rev.wrapping_add(1).max(1);
                    self.view3d.model_building = false;
                    if !self.view3d.fitted_once && br.width() > 1e-3 && br.height() > 1e-3 {
                        self.view3d.camera.fit_board(br.width(), br.height());
                        self.view3d.fitted_once = true;
                    }
                }
                JobResult::Pcb3dModelLodBuilt {
                    generation,
                    model,
                    mm_per_px,
                    roi_rect,
                } => {
                    self.view3d.model_lod_building = false;
                    if generation == self.view3d.model_lod_gen
                        && !model.substrate.vertices.is_empty()
                    {
                        self.view3d.model_lod = Some(model);
                        self.view3d.model_lod_rev = self.view3d.model_lod_rev.wrapping_add(1).max(1);
                        self.view3d.model_lod_mm_per_px = mm_per_px;
                        self.view3d.model_lod_rect_board = Some(roi_rect);
                    }
                }
                JobResult::GlbExported { path, result } => match result {
                    Ok(tris) => {
                        self.status_message = Some(format!(
                            "Exported 3D board ({} triangles) to {}",
                            tris,
                            path.file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        ));
                    }
                    Err(e) => {
                        self.status_message = Some(format!("GLB export failed: {}", e));
                    }
                },
                JobResult::DownloadReady {
                    filename,
                    mime,
                    bytes,
                    summary,
                } => {
                    self.pending_downloads.push((filename, mime, bytes));
                    self.status_message = Some(summary);
                }
            }
        }
        if loaded_any {
            self.update_board_extent();
            self.view3d.mesh_dirty = true;
            self.view3d.model_dirty = true;
            self.view3d.invalidate_model_lod();
            if self.jobs.active_loads() == 0 {
                self.select_layer(None);
                self.fit_to_viewport();
            }
        }
        true
    }

    pub fn layer_by_id(&self, id: u64) -> Option<&GerberLayer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_by_id_mut(&mut self, id: u64) -> Option<&mut GerberLayer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    pub fn selected_layer(&self) -> Option<&GerberLayer> {
        self.selected_layer_id.and_then(|id| self.layer_by_id(id))
    }

    pub fn active_entity(&self) -> Option<&LayerEntity> {
        let idx = self.active_entity_idx?;
        self.selected_layer()?.geom.entities.get(idx)
    }

    pub fn outline_layer_id(&self) -> Option<u64> {
        self.layers
            .iter()
            .find(|l| l.is_outline_layer)
            .map(|l| l.id)
    }

    pub fn layer_is_visible(&self, layer: &GerberLayer) -> bool {
        if self.selected_layer_id.is_some() && self.isolate_selected_layer {
            return Some(layer.id) == self.selected_layer_id;
        }
        if !layer.visible {
            return false;
        }
        match self.settings.board_view_enum() {
            BoardView::Bottom => layer.layer_order.is_bottom_layer(),
            BoardView::Top => layer.layer_order.is_top_layer(),
            BoardView::All => true,
        }
    }

    pub fn ordered_visible_layer_indices(&self) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .layers
            .iter()
            .enumerate()
            .filter(|(_, l)| self.layer_is_visible(l))
            .map(|(i, _)| i)
            .collect();

        let bv = self.settings.board_view_enum();
        if bv != BoardView::All {
            indices.sort_by(|&ia, &ib| {
                let (a, b) = if bv == BoardView::Bottom {
                    (&self.layers[ib], &self.layers[ia])
                } else {
                    (&self.layers[ia], &self.layers[ib])
                };
                let drill_ordered = if bv == BoardView::Bottom {
                    LayerType::DRILL_BOTTOM.0
                } else {
                    LayerType::DRILL_TOP.0
                };
                let mut ta = a.layer_type().0;
                let mut tb = b.layer_type().0;
                if a.layer_type().is_band(LayerType::DRILL) {
                    ta = drill_ordered;
                }
                if b.layer_type().is_band(LayerType::DRILL) {
                    tb = drill_ordered;
                }
                tb.cmp(&ta)
            });
        }
        indices
    }

    pub fn update_board_extent(&mut self) {
        let mut all = Rect::INVERTED_SENTINEL;
        let mut vis = Rect::INVERTED_SENTINEL;
        let mut all_valid = false;
        let mut vis_valid = false;
        for layer in &self.layers {
            let ext = layer.extent();
            if ext.is_normalized() {
                all_valid = true;
                all = all.union_with(&ext);
                if self.layer_is_visible(layer) {
                    vis_valid = true;
                    vis = vis.union_with(&ext);
                }
            }
        }
        if all_valid {
            self.camera.board_extent = all;
            self.camera.board_center = all.center();
        }
        if vis_valid {
            self.camera.visible_board_extent = vis;
            self.camera.visible_board_center = vis.center();
        }
    }

    pub fn fit_to_viewport(&mut self) {
        self.sync_flip();
        if let Some(ent) = self.active_entity() {
            let r = self.camera.board_rect_from_world_rect(ent.bounds);
            self.camera.zoom_to_rect(r, 1.1);
            return;
        }
        if let Some(layer) = self.selected_layer()
            && layer.extent().is_normalized()
        {
            let mut ext = Rect::INVERTED_SENTINEL;
            let mut count = 0usize;
            for e in &layer.geom.entities {
                if (e.flags & entity_flags::SELECTED) != 0 {
                    ext = ext.union_with(&e.bounds);
                    count += 1;
                }
            }
            if count == 0 {
                ext = layer.extent();
            }
            let r = self.camera.board_rect_from_world_rect(ext);
            self.camera.zoom_to_rect(r, 1.1);
            return;
        }
        if !self.layers.is_empty() {
            self.camera.should_fit_to_viewport = true;
            self.update_board_extent();
            let ext = self.camera.visible_board_extent;
            self.camera.zoom_to_rect(ext, 1.1);
        }
    }

    pub fn select_layer(&mut self, new_id: Option<u64>) {
        if let Some(prev_id) = self.selected_layer_id
            && let Some(prev) = self.layer_by_id_mut(prev_id)
        {
            prev.geom_mut().clear_entity_flags(entity_flags::ALL_SELECT);
            prev.mark_flags_dirty();
        }
        if new_id != self.selected_layer_id {
            self.active_entity_idx = None;
            self.active_entities.clear();
            self.active_entity_cycle = 0;
            self.view3d.picked_uv = [0.0; 4];
        }
        self.selected_layer_id = new_id;
        if new_id.is_none() {
            self.isolate_selected_layer = false;
        }
    }

    pub fn set_active_entity(&mut self, idx: Option<usize>) {
        let old_idx = self.active_entity_idx;
        if let Some(sel_id) = self.selected_layer_id
            && let Some(layer) = self.layer_by_id_mut(sel_id)
        {
            let g = layer.geom_mut();
            if let Some(old) = old_idx
                && let Some(e) = g.entities.get_mut(old)
            {
                e.flags &= !entity_flags::ACTIVE;
            }
            if let Some(new_i) = idx
                && let Some(e) = g.entities.get_mut(new_i)
            {
                e.flags |= entity_flags::ACTIVE;
            }
            layer.mark_flags_dirty();
        }
        self.active_entity_idx = idx;
    }

    pub fn dispatch(&mut self, cmd: AppCommand) {
        match cmd {
            AppCommand::OpenFiles(paths) => self.open_paths(paths),
            AppCommand::OpenMemoryFiles(files) => self.open_memory_files(files),
            AppCommand::SaveSettingsTo(path) => self.save_settings_to(&path, true),
            AppCommand::LoadSettingsFrom(path) => {
                if let Some(s) = Settings::load_from_path(&path) {
                    self.apply_loaded_settings(s);
                }
            }
            AppCommand::LoadSettingsJson(json) => {
                if let Some(s) = Settings::load_from_json_str(&json) {
                    self.apply_loaded_settings(s);
                }
            }
            AppCommand::CloseAllLayers => {
                self.select_layer(None);
                for l in self.layers.drain(..) {
                    self.removed_gpu_layers.push(l.id);
                }
                self.jobs.notify_layers_cleared();
                self.view3d.mesh = std::sync::Arc::new(gerber_3d::PcbMeshData::default());
                self.view3d.mesh_rev = self.view3d.mesh_rev.wrapping_add(1).max(1);
                self.view3d.mesh_dirty = true;
                self.view3d.model = std::sync::Arc::new(gerber_3d::PcbModelData::default());
                self.view3d.model_rev = self.view3d.model_rev.wrapping_add(1).max(1);
                self.view3d.model_dirty = true;
                self.view3d.model_building = false;
                self.view3d.model_lod_building = false;
                self.view3d.invalidate_model_lod();
                self.view3d.fitted_once = false;
                self.view3d.picked_uv = [0.0; 4];
            }
            AppCommand::TogglePreferences => {
                self.show_preferences = !self.show_preferences;
            }
            AppCommand::FitToViewport => {
                if !self.layers.is_empty() {
                    if self.view3d.enabled {
                        let br = self.active_3d_board_rect();
                        if br.width() > 1e-3 && br.height() > 1e-3 {
                            self.view3d.camera.fit_board(br.width(), br.height());
                            self.view3d.orbit_pivot = None;
                        }
                    } else {
                        self.fit_to_viewport();
                    }
                }
            }
            AppCommand::ToggleFlipX => {
                self.settings.flip_x = !self.settings.flip_x;
                self.sync_flip();
            }
            AppCommand::ToggleFlipY => {
                self.settings.flip_y = !self.settings.flip_y;
                self.sync_flip();
            }
            AppCommand::ToggleToolbar => {
                self.settings.view_toolbar = !self.settings.view_toolbar;
            }
            AppCommand::ToggleWireframe => {
                self.settings.wireframe = !self.settings.wireframe;
            }
            AppCommand::ToggleShowAxes => {
                self.settings.show_axes = !self.settings.show_axes;
            }
            AppCommand::ToggleShowExtent => {
                self.settings.show_extent = !self.settings.show_extent;
            }
            AppCommand::SetBoardView(bv) => {
                self.settings.board_view = bv as i32;
                self.isolate_selected_layer = false;
                self.update_board_extent();
            }
            AppCommand::NextBoardView => {
                let next = self.settings.board_view_enum().next();
                self.settings.board_view = next as i32;
                self.isolate_selected_layer = false;
                self.update_board_extent();
            }
            AppCommand::SetUnits(u) => {
                self.settings.units = u as i32;
            }
            AppCommand::SetMsaa(m) => {
                self.settings.multisamples = m.clamp(1, 8);
            }
            AppCommand::SetTheme(t) => {
                self.settings.theme = t as i32;
            }
            AppCommand::SetLanguage(lang) => {
                self.settings.language = lang;
            }
            AppCommand::SetStlQuality(q) => {
                self.settings.tesselation_quality = q.clamp(0, 2);
            }
            AppCommand::SelectLayer(id) => self.select_layer(id),
            AppCommand::ToggleLayerVisible(id) => {
                let mut became_hidden = false;
                if let Some(l) = self.layer_by_id_mut(id) {
                    l.visible = !l.visible;
                    became_hidden = !l.visible;
                }
                if became_hidden && self.selected_layer_id == Some(id) {
                    self.view3d.picked_uv = [0.0; 4];
                }
                self.update_board_extent();
                self.view3d.model_dirty = true;
                self.view3d.invalidate_model_lod();
            }
            AppCommand::SetLayerColor(id, color) => {
                if let Some(l) = self.layer_by_id_mut(id) {
                    l.fill_color = color;
                }
            }
            AppCommand::ToggleLayerInvert(id) => {
                if let Some(l) = self.layer_by_id_mut(id) {
                    l.invert = !l.invert;
                }
            }
            AppCommand::ToggleIsolateSelected => {
                if self.selected_layer_id.is_some() {
                    self.isolate_selected_layer = !self.isolate_selected_layer;
                    self.update_board_extent();
                }
            }
            AppCommand::SetOutlineLayer(target) => {
                for l in &mut self.layers {
                    if l.is_outline_layer && Some(l.id) != target {
                        l.is_outline_layer = false;
                        l.geom_mut().clear_mask();
                        l.mark_geom_dirty();
                    }
                }
                if let Some(id) = target
                    && let Some(l) = self.layer_by_id_mut(id)
                {
                    l.is_outline_layer = true;
                    let geom = l.geom.clone();
                    self.jobs.spawn_build_mask(id, geom);
                }
                self.view3d.mesh_dirty = true;
                self.view3d.model_dirty = true;
                self.view3d.invalidate_model_lod();
            }
            AppCommand::DeleteLayer(id) => {
                if self.selected_layer_id == Some(id) {
                    self.select_layer(None);
                }
                if let Some(pos) = self.layers.iter().position(|l| l.id == id) {
                    self.layers.remove(pos);
                    self.removed_gpu_layers.push(id);
                    self.jobs.notify_layer_removed(id);
                }
                self.update_board_extent();
                self.view3d.mesh_dirty = true;
                self.view3d.model_dirty = true;
                self.view3d.invalidate_model_lod();
            }
            AppCommand::ReorderLayer {
                dragged_id,
                target_id,
                before,
            } => {
                if dragged_id == target_id {
                    return;
                }
                if let Some(from) = self.layers.iter().position(|l| l.id == dragged_id) {
                    let item = self.layers.remove(from);
                    if let Some(to) = self.layers.iter().position(|l| l.id == target_id) {
                        // Layers list is displayed in reverse order in UI (top of panel = last in vec)
                        let insert_idx = if before { to + 1 } else { to };
                        self.layers.insert(insert_idx.min(self.layers.len()), item);
                    } else {
                        self.layers.push(item);
                    }
                }
            }
            AppCommand::ExportStl { layer_id, out_path } => {
                if let Some(l) = self.layer_by_id(layer_id) {
                    let src = l.filename().to_owned();
                    let q = TesselationQuality::from_index(self.settings.tesselation_quality);
                    self.jobs.spawn_export_stl(out_path, src, q);
                }
            }
            AppCommand::ExportStlDownload { layer_id } => {
                if let Some(l) = self.layer_by_id(layer_id) {
                    let fname = format!("{}.stl", l.name);
                    let file = std::sync::Arc::clone(&l.file);
                    let q = TesselationQuality::from_index(self.settings.tesselation_quality);
                    self.jobs.spawn_export_stl_download(fname, file, q);
                }
            }
            AppCommand::Toggle3dView => {
                self.view3d.enabled = !self.view3d.enabled;
                if self.view3d.enabled {
                    self.ensure_active_3d_geometry();
                }
            }
            AppCommand::Set3dView(on) => {
                self.view3d.enabled = on;
                if on {
                    self.ensure_active_3d_geometry();
                }
            }
            AppCommand::Set3dMode(mode) => {
                if self.view3d.settings.mode != mode {
                    self.view3d.settings.mode = mode;
                    if self.view3d.enabled {
                        self.ensure_active_3d_geometry();
                    }
                }
            }
            AppCommand::Set3dCurveQuality(q) => {
                if self.view3d.settings.curve_quality != q {
                    self.view3d.settings.curve_quality = q;
                    self.view3d.mesh_dirty = true;
                    self.view3d.model_dirty = true;
                    self.view3d.invalidate_model_lod();
                    if self.view3d.enabled {
                        self.ensure_active_3d_geometry();
                    }
                }
            }
            AppCommand::Set3dCameraPreset(preset) => {
                let br = self.active_3d_board_rect();
                if br.width() > 1e-3 && br.height() > 1e-3 {
                    self.view3d
                        .camera
                        .apply_preset(preset, br.width(), br.height());
                } else {
                    let ext = self.camera.board_extent;
                    self.view3d
                        .camera
                        .apply_preset(preset, ext.width().max(20.0), ext.height().max(20.0));
                }
                self.view3d.orbit_pivot = None;
            }
            AppCommand::Set3dSoldermask(preset) => {
                self.view3d.settings.soldermask = preset;
            }
            AppCommand::Set3dFinish(finish) => {
                self.view3d.settings.finish = finish;
            }
            AppCommand::Set3dMapResolution(res) => {
                self.view3d.settings.map_resolution = res;
            }
            AppCommand::Set3dOrbitMode(mode) => {
                self.view3d.settings.orbit_mode = mode;
                self.view3d.camera.set_orbit_mode(mode);
            }
            AppCommand::Set3dProjection(proj) => {
                self.view3d.settings.projection = proj;
                self.view3d.camera.set_projection(proj);
            }
            AppCommand::Set3dThickness(mm) => {
                let clamped = mm.clamp(0.2, 6.0);
                if (self.view3d.settings.thickness_mm - clamped).abs() > 1e-3 {
                    self.view3d.settings.thickness_mm = clamped;
                    self.view3d.mesh_dirty = true;
                    self.view3d.model_dirty = true;
                    self.view3d.invalidate_model_lod();
                }
            }
            AppCommand::ExportGlb { out_path } => {
                if !self.layers.is_empty() {
                    let (finish_rgb, _) = self.view3d.settings.finish.material();
                    if self.view3d.settings.mode == View3dMode::Model {
                        if self.view3d.model.substrate.vertices.is_empty()
                            || self.view3d.model_dirty
                        {
                            let input = self.build_pcb3d_model_input();
                            let model = gerber_3d::build_pcb_model(&input);
                            self.view3d.model = std::sync::Arc::new(model);
                            self.view3d.model_rev = self.view3d.model_rev.wrapping_add(1).max(1);
                            self.view3d.model_dirty = false;
                            self.view3d.model_building = false;
                        }
                        let (mut top_mask, mut bot_mask) = self.effective_3d_soldermask_colors();
                        if self.view3d.settings.soldermask != SoldermaskPreset::FromLayer {
                            top_mask[3] = 0.78;
                            bot_mask[3] = 0.78;
                        }
                        self.jobs.spawn_export_model_glb(
                            out_path,
                            std::sync::Arc::clone(&self.view3d.model),
                            top_mask,
                            bot_mask,
                            finish_rgb,
                            self.view3d.settings.silkscreen_color,
                            self.view3d.settings.substrate_color,
                            self.view3d.settings.show_paste,
                        );
                    } else {
                        // Build synchronously if mesh isn't ready yet, then write GLB on worker thread
                        if self.view3d.mesh.vertices.is_empty() || self.view3d.mesh_dirty {
                            let outline = self
                                .outline_layer_id()
                                .and_then(|id| self.layer_by_id(id))
                                .map(|l| l.geom.as_ref());
                            let drills: Vec<&gerber_geom::LayerGeometry> = self
                                .layers
                                .iter()
                                .filter(|l| {
                                    let lt = l.layer_type();
                                    lt.is_band(LayerType::DRILL)
                                        || lt.is_band(LayerType::DRILL_TOP)
                                        || lt.is_band(LayerType::DRILL_BOTTOM)
                                })
                                .map(|l| l.geom.as_ref())
                                .collect();
                            let q = self.view3d.settings.curve_quality.to_tesselation_quality();
                            let mesh = gerber_3d::build_pcb_mesh_with_options(
                                outline,
                                &drills,
                                self.camera.board_extent,
                                self.view3d.settings.thickness_mm,
                                q.max_deviation_mm(),
                                q.max_angle_deg(),
                                None,
                            );
                            self.view3d.mesh = std::sync::Arc::new(mesh);
                            self.view3d.mesh_rev = self.view3d.mesh_rev.wrapping_add(1).max(1);
                            self.view3d.mesh_dirty = false;
                        }
                        let mask_rgb = self.effective_3d_soldermask_rgb();
                        self.jobs.spawn_export_glb(
                            out_path,
                            std::sync::Arc::clone(&self.view3d.mesh),
                            mask_rgb,
                            finish_rgb,
                            self.view3d.settings.substrate_color,
                        );
                    }
                }
            }
            AppCommand::ExportGlbDownload => {
                if !self.layers.is_empty() {
                    let (finish_rgb, _) = self.view3d.settings.finish.material();
                    if self.view3d.settings.mode == View3dMode::Model {
                        if self.view3d.model.substrate.vertices.is_empty()
                            || self.view3d.model_dirty
                        {
                            let input = self.build_pcb3d_model_input();
                            let model = gerber_3d::build_pcb_model(&input);
                            self.view3d.model = std::sync::Arc::new(model);
                            self.view3d.model_rev = self.view3d.model_rev.wrapping_add(1).max(1);
                            self.view3d.model_dirty = false;
                            self.view3d.model_building = false;
                        }
                        let (mut top_mask, mut bot_mask) = self.effective_3d_soldermask_colors();
                        if self.view3d.settings.soldermask != SoldermaskPreset::FromLayer {
                            top_mask[3] = 0.78;
                            bot_mask[3] = 0.78;
                        }
                        self.jobs.spawn_export_model_glb_download(
                            "board.glb".to_owned(),
                            std::sync::Arc::clone(&self.view3d.model),
                            top_mask,
                            bot_mask,
                            finish_rgb,
                            self.view3d.settings.silkscreen_color,
                            self.view3d.settings.substrate_color,
                            self.view3d.settings.show_paste,
                        );
                    } else {
                        if self.view3d.mesh.vertices.is_empty() || self.view3d.mesh_dirty {
                            let outline = self
                                .outline_layer_id()
                                .and_then(|id| self.layer_by_id(id))
                                .map(|l| l.geom.as_ref());
                            let drills: Vec<&gerber_geom::LayerGeometry> = self
                                .layers
                                .iter()
                                .filter(|l| {
                                    let lt = l.layer_type();
                                    lt.is_band(LayerType::DRILL)
                                        || lt.is_band(LayerType::DRILL_TOP)
                                        || lt.is_band(LayerType::DRILL_BOTTOM)
                                })
                                .map(|l| l.geom.as_ref())
                                .collect();
                            let q = self.view3d.settings.curve_quality.to_tesselation_quality();
                            let mesh = gerber_3d::build_pcb_mesh_with_options(
                                outline,
                                &drills,
                                self.camera.board_extent,
                                self.view3d.settings.thickness_mm,
                                q.max_deviation_mm(),
                                q.max_angle_deg(),
                                None,
                            );
                            self.view3d.mesh = std::sync::Arc::new(mesh);
                            self.view3d.mesh_rev = self.view3d.mesh_rev.wrapping_add(1).max(1);
                            self.view3d.mesh_dirty = false;
                        }
                        let mask_rgb = self.effective_3d_soldermask_rgb();
                        self.jobs.spawn_export_glb_download(
                            "board.glb".to_owned(),
                            std::sync::Arc::clone(&self.view3d.mesh),
                            mask_rgb,
                            finish_rgb,
                            self.view3d.settings.substrate_color,
                        );
                    }
                }
            }
        }
    }

    pub fn ensure_active_3d_geometry(&mut self) {
        match self.view3d.settings.mode {
            View3dMode::Render => self.ensure_pcb3d_mesh(),
            View3dMode::Model => self.ensure_pcb3d_model(),
        }
    }

    pub fn active_3d_board_rect(&self) -> Rect {
        match self.view3d.settings.mode {
            View3dMode::Model => {
                let r = self.view3d.model.board_rect;
                if r.width() > 1e-3 && r.height() > 1e-3 {
                    r
                } else {
                    self.view3d.mesh.board_rect
                }
            }
            View3dMode::Render => self.view3d.mesh.board_rect,
        }
    }

    pub fn active_3d_thickness_mm(&self) -> f32 {
        match self.view3d.settings.mode {
            View3dMode::Model if self.view3d.model.thickness_mm > 1e-3 => {
                self.view3d.model.thickness_mm
            }
            _ => self.view3d.mesh.thickness_mm.max(self.view3d.settings.thickness_mm),
        }
    }

    fn build_pcb3d_model_input(&self) -> PcbModelInput {
        let outline_geom = self
            .outline_layer_id()
            .and_then(|id| self.layer_by_id(id))
            .map(|l| std::sync::Arc::clone(&l.geom));
        let mut drill_geoms = Vec::new();
        let mut top_copper = Vec::new();
        let mut top_mask = Vec::new();
        let mut top_silk = Vec::new();
        let mut top_paste = Vec::new();
        let mut bottom_copper = Vec::new();
        let mut bottom_mask = Vec::new();
        let mut bottom_silk = Vec::new();
        let mut bottom_paste = Vec::new();
        let mut inner_copper = Vec::new();

        for layer in &self.layers {
            let lt = layer.layer_type();
            if lt.is_band(LayerType::DRILL)
                || lt.is_band(LayerType::DRILL_TOP)
                || lt.is_band(LayerType::DRILL_BOTTOM)
            {
                drill_geoms.push(std::sync::Arc::clone(&layer.geom));
                continue;
            }
            if !layer.visible {
                continue;
            }
            let f = std::sync::Arc::clone(&layer.file);
            if lt.is_band(LayerType::COPPER_TOP) || lt.is_band(LayerType::PADS_TOP) {
                top_copper.push(f);
            } else if lt.is_band(LayerType::SOLDERMASK_TOP) {
                top_mask.push(f);
            } else if lt.is_band(LayerType::OVERLAY_TOP) {
                top_silk.push(f);
            } else if lt.is_band(LayerType::PASTE_TOP) {
                top_paste.push(f);
            } else if lt.is_band(LayerType::COPPER_BOTTOM) || lt.is_band(LayerType::PADS_BOTTOM) {
                bottom_copper.push(f);
            } else if lt.is_band(LayerType::SOLDERMASK_BOTTOM) {
                bottom_mask.push(f);
            } else if lt.is_band(LayerType::OVERLAY_BOTTOM) {
                bottom_silk.push(f);
            } else if lt.is_band(LayerType::PASTE_BOTTOM) {
                bottom_paste.push(f);
            } else if lt.is_band(LayerType::COPPER_INNER) {
                inner_copper.push(f);
            }
        }

        PcbModelInput {
            outline_geom,
            drill_geoms,
            fallback_extent: self.camera.board_extent,
            thickness_mm: self.view3d.settings.thickness_mm,
            quality: self.view3d.settings.curve_quality.to_tesselation_quality(),
            custom_limits: None,
            clip_rect: None,
            top_copper,
            top_mask,
            top_silk,
            top_paste,
            bottom_copper,
            bottom_mask,
            bottom_silk,
            bottom_paste,
            inner_copper,
        }
    }

    /// Evaluates camera zoom & motion debounce in 3D Model mode; when zoomed in closely and
    /// settled for ~140 ms, spawns a fast viewport-clipped ultra-high-resolution ROI rebuild
    /// (`100–200` segments/circle, quarter-pixel chord accuracy) so curves & vias stay silky
    /// smooth at any zoom level. Returns `true` if the UI should schedule a short repaint timer.
    pub fn update_3d_zoom_lod(&mut self, vp_w: f32, vp_h: f32) -> bool {
        if !self.view3d.enabled
            || self.view3d.settings.mode != View3dMode::Model
            || self.layers.is_empty()
            || self.view3d.model_building
            || self.view3d.model.substrate.vertices.is_empty()
        {
            return false;
        }

        let br = self.active_3d_board_rect();
        if br.width() <= 1e-3 || br.height() <= 1e-3 {
            return false;
        }
        let board_diag = br.width().hypot(br.height()) as f32;
        let half_fov = (self.view3d.camera.fov_y_deg * 0.5).to_radians();
        let visible_h = (2.0 * self.view3d.camera.distance * half_fov.tan()).max(0.05);
        let aspect = (vp_w / vp_h.max(1.0)).max(0.2);
        let visible_w = visible_h * aspect;

        // Zoomed back out: discard LOD patch cleanly with zero rebuild cost
        if visible_h > board_diag * 0.55 {
            if self.view3d.model_lod.is_some() {
                self.view3d.model_lod = None;
                self.view3d.model_lod_rect_board = None;
                self.view3d.model_lod_mm_per_px = f32::INFINITY;
            }
            return false;
        }

        // Camera motion debounce (wait ~140 ms after last orbit/pan/zoom before refining)
        let cam = &self.view3d.camera;
        let sig = [
            cam.target[0],
            cam.target[1],
            cam.target[2],
            cam.distance,
            cam.yaw,
            cam.pitch,
            cam.orientation[0],
            cam.orientation[1],
        ];
        let moved = sig
            .iter()
            .zip(self.view3d.lod_camera_sig.iter())
            .any(|(a, b)| !b.is_finite() || (a - b).abs() > 1e-4);
        if moved {
            self.view3d.lod_camera_sig = sig;
            self.view3d.lod_last_moved = Some(web_time::Instant::now());
            return true;
        }
        if let Some(t) = self.view3d.lod_last_moved
            && t.elapsed() < std::time::Duration::from_millis(280)
        {
            return true;
        }

        if self.view3d.model_lod_building {
            return false;
        }

        // Compute visible board-space XY rectangle around the viewport rays hitting z = 0
        let cx = br.center().x;
        let cy = br.center().y;
        let mut vis = Rect::INVERTED_SENTINEL;
        let max_reach = (visible_w.max(visible_h) * 1.4) as f64;
        let tx = cam.target[0] as f64 + cx;
        let ty = cam.target[1] as f64 + cy;

        for (sx, sy) in [
            (0.0, 0.0),
            (vp_w, 0.0),
            (0.0, vp_h),
            (vp_w, vp_h),
            (vp_w * 0.5, vp_h * 0.5),
        ] {
            let (orig, dir) = cam.screen_ray(sx, sy, vp_w, vp_h);
            if dir[2].abs() > 0.05 {
                let t = -orig[2] / dir[2];
                if t > 0.0 {
                    let hx = (orig[0] + dir[0] * t) as f64 + cx;
                    let hy = (orig[1] + dir[1] * t) as f64 + cy;
                    if (hx - tx).hypot(hy - ty) <= max_reach {
                        vis.min_pos.x = vis.min_pos.x.min(hx);
                        vis.min_pos.y = vis.min_pos.y.min(hy);
                        vis.max_pos.x = vis.max_pos.x.max(hx);
                        vis.max_pos.y = vis.max_pos.y.max(hy);
                    }
                }
            }
        }
        // Always guarantee a sane minimum window around camera target (handles edge-on views)
        let hw = (visible_w * 0.55) as f64;
        let hh = (visible_h * 0.55) as f64;
        vis.min_pos.x = vis.min_pos.x.min(tx - hw);
        vis.min_pos.y = vis.min_pos.y.min(ty - hh);
        vis.max_pos.x = vis.max_pos.x.max(tx + hw);
        vis.max_pos.y = vis.max_pos.y.max(ty + hh);

        // Intersect required inner window with board_rect
        let inner = Rect::new(
            vis.min_pos.x.max(br.min_pos.x),
            vis.min_pos.y.max(br.min_pos.y),
            vis.max_pos.x.min(br.max_pos.x),
            vis.max_pos.y.min(br.max_pos.y),
        );
        if !inner.is_normalized() || inner.width() <= 1e-4 || inner.height() <= 1e-4 {
            return false;
        }

        let mm_per_px = visible_h / vp_h.max(1.0);
        // Check whether existing LOD patch already covers `inner` at sufficient resolution
        if let Some(cached) = self.view3d.model_lod_rect_board
            && cached.min_pos.x <= inner.min_pos.x + 1e-3
            && cached.min_pos.y <= inner.min_pos.y + 1e-3
            && cached.max_pos.x >= inner.max_pos.x - 1e-3
            && cached.max_pos.y >= inner.max_pos.y - 1e-3
            && mm_per_px >= self.view3d.model_lod_mm_per_px * 0.62
        {
            return false;
        }

        // Pad ROI generously (1.35x) so light panning stays inside the refined patch;
        // if an edge reaches within 0.5 mm of the board edge, extend past it so real FR-4
        // perimeter walls are never suppressed as interior cut edges.
        let pad_x = (vis.width() * 0.25).clamp(0.4, 8.0);
        let pad_y = (vis.height() * 0.25).clamp(0.4, 8.0);
        let mut roi = Rect::new(
            (inner.min_pos.x - pad_x).max(br.min_pos.x - 0.5),
            (inner.min_pos.y - pad_y).max(br.min_pos.y - 0.5),
            (inner.max_pos.x + pad_x).min(br.max_pos.x + 0.5),
            (inner.max_pos.y + pad_y).min(br.max_pos.y + 0.5),
        );
        if roi.min_pos.x <= br.min_pos.x + 0.5 {
            roi.min_pos.x = br.min_pos.x - 0.5;
        }
        if roi.min_pos.y <= br.min_pos.y + 0.5 {
            roi.min_pos.y = br.min_pos.y - 0.5;
        }
        if roi.max_pos.x >= br.max_pos.x - 0.5 {
            roi.max_pos.x = br.max_pos.x + 0.5;
        }
        if roi.max_pos.y >= br.max_pos.y - 0.5 {
            roi.max_pos.y = br.max_pos.y + 0.5;
        }

        // Sub-pixel chord error + ultra-fine angular step (100–200 segments/circle)
        let zoom_ratio = (visible_h / (board_diag * 0.45)).clamp(0.02, 1.0);
        let dev_mm = (mm_per_px as f64 * 0.25).clamp(0.00005, 0.0006);
        let max_angle_deg = (1.8 + 1.8 * zoom_ratio.sqrt() as f64).clamp(1.8, 3.6);

        self.view3d.model_lod_building = true;
        let generation = self.view3d.model_lod_gen;
        #[cfg(target_arch = "wasm32")]
        {
            let mut spec = self.build_worker_model_spec(true, generation, mm_per_px);
            spec.custom_limits = Some((dev_mm, max_angle_deg));
            spec.clip_rect = Some(roi);
            if self.jobs.try_worker_build_model(spec) {
                return false;
            }
        }
        let mut input = self.build_pcb3d_model_input();
        input.custom_limits = Some((dev_mm, max_angle_deg));
        input.clip_rect = Some(roi);
        self.jobs
            .spawn_build_pcb3d_model_lod(generation, input, mm_per_px, roi);
        false
    }

    #[cfg(target_arch = "wasm32")]
    fn build_worker_model_spec(
        &self,
        is_lod: bool,
        generation: u64,
        mm_per_px: f32,
    ) -> crate::web_worker::WorkerModelSpec {
        let outline_id = self.outline_layer_id();
        let mut drill_ids = Vec::new();
        let mut top_copper = Vec::new();
        let mut top_mask = Vec::new();
        let mut top_silk = Vec::new();
        let mut top_paste = Vec::new();
        let mut bottom_copper = Vec::new();
        let mut bottom_mask = Vec::new();
        let mut bottom_silk = Vec::new();
        let mut bottom_paste = Vec::new();
        let mut inner_copper = Vec::new();

        for layer in &self.layers {
            let lt = layer.layer_type();
            if lt.is_band(LayerType::DRILL)
                || lt.is_band(LayerType::DRILL_TOP)
                || lt.is_band(LayerType::DRILL_BOTTOM)
            {
                drill_ids.push(layer.id);
                continue;
            }
            if !layer.visible {
                continue;
            }
            let id = layer.id;
            if lt.is_band(LayerType::COPPER_TOP) || lt.is_band(LayerType::PADS_TOP) {
                top_copper.push(id);
            } else if lt.is_band(LayerType::SOLDERMASK_TOP) {
                top_mask.push(id);
            } else if lt.is_band(LayerType::OVERLAY_TOP) {
                top_silk.push(id);
            } else if lt.is_band(LayerType::PASTE_TOP) {
                top_paste.push(id);
            } else if lt.is_band(LayerType::COPPER_BOTTOM) || lt.is_band(LayerType::PADS_BOTTOM) {
                bottom_copper.push(id);
            } else if lt.is_band(LayerType::SOLDERMASK_BOTTOM) {
                bottom_mask.push(id);
            } else if lt.is_band(LayerType::OVERLAY_BOTTOM) {
                bottom_silk.push(id);
            } else if lt.is_band(LayerType::PASTE_BOTTOM) {
                bottom_paste.push(id);
            } else if lt.is_band(LayerType::COPPER_INNER) {
                inner_copper.push(id);
            }
        }

        crate::web_worker::WorkerModelSpec {
            is_lod,
            generation,
            mm_per_px,
            outline_id,
            drill_ids,
            fallback_extent: self.camera.board_extent,
            thickness_mm: self.view3d.settings.thickness_mm,
            quality_idx: self.view3d.settings.curve_quality.to_tesselation_quality() as i32,
            custom_limits: None,
            clip_rect: None,
            top_copper,
            top_mask,
            top_silk,
            top_paste,
            bottom_copper,
            bottom_mask,
            bottom_silk,
            bottom_paste,
            inner_copper,
        }
    }

    /// Triggers an asynchronous rebuild of the Altium-style physical 3D vector model when dirty.
    pub fn ensure_pcb3d_model(&mut self) {
        if !self.view3d.model_dirty || self.view3d.model_building || self.layers.is_empty() {
            return;
        }
        self.view3d.model_dirty = false;
        self.view3d.model_building = true;
        #[cfg(target_arch = "wasm32")]
        {
            let spec = self.build_worker_model_spec(false, 0, 0.0);
            if self.jobs.try_worker_build_model(spec) {
                return;
            }
        }
        let input = self.build_pcb3d_model_input();
        self.jobs.spawn_build_pcb3d_model(input);
    }

    /// Triggers an asynchronous rebuild of the 3D PCB substrate mesh when layers or thickness changed.
    pub fn ensure_pcb3d_mesh(&mut self) {
        if !self.view3d.mesh_dirty || self.layers.is_empty() {
            return;
        }
        self.view3d.mesh_dirty = false;
        #[cfg(target_arch = "wasm32")]
        {
            let outline_id = self.outline_layer_id();
            let drill_ids: Vec<u64> = self
                .layers
                .iter()
                .filter(|l| {
                    let lt = l.layer_type();
                    lt.is_band(LayerType::DRILL)
                        || lt.is_band(LayerType::DRILL_TOP)
                        || lt.is_band(LayerType::DRILL_BOTTOM)
                })
                .map(|l| l.id)
                .collect();
            if self.jobs.try_worker_build_mesh(
                outline_id,
                drill_ids,
                self.camera.board_extent,
                self.view3d.settings.thickness_mm,
                self.view3d.settings.curve_quality.to_tesselation_quality(),
            ) {
                return;
            }
        }
        let outline_geom = self
            .outline_layer_id()
            .and_then(|id| self.layer_by_id(id))
            .map(|l| std::sync::Arc::clone(&l.geom));
        let drill_geoms: Vec<std::sync::Arc<gerber_geom::LayerGeometry>> = self
            .layers
            .iter()
            .filter(|l| {
                let lt = l.layer_type();
                lt.is_band(LayerType::DRILL)
                    || lt.is_band(LayerType::DRILL_TOP)
                    || lt.is_band(LayerType::DRILL_BOTTOM)
            })
            .map(|l| std::sync::Arc::clone(&l.geom))
            .collect();
        self.jobs.spawn_build_pcb3d_mesh(
            outline_geom,
            drill_geoms,
            self.camera.board_extent,
            self.view3d.settings.thickness_mm,
            self.view3d.settings.curve_quality.to_tesselation_quality(),
        );
    }

    /// Returns `(top_mask_linear_rgba, bottom_mask_linear_rgba)`.
    /// When `SoldermaskPreset::FromLayer` is active, Top and Bottom each sample their own
    /// respective `SOLDERMASK_TOP` / `SOLDERMASK_BOTTOM` layer color AND alpha (preferring visible
    /// layers, falling back to the opposite side if only one exists).
    pub fn effective_3d_soldermask_colors(&self) -> ([f32; 4], [f32; 4]) {
        let find_band = |band: LayerType| -> Option<[f32; 4]> {
            self.layers
                .iter()
                .rev()
                .find(|l| l.visible && l.layer_type().is_band(band))
                .or_else(|| self.layers.iter().rev().find(|l| l.layer_type().is_band(band)))
                .map(|l| l.fill_color)
        };
        let top_layer = find_band(LayerType::SOLDERMASK_TOP);
        let bot_layer = find_band(LayerType::SOLDERMASK_BOTTOM);
        let top_rgba = self.view3d.settings.soldermask.rgba(top_layer.or(bot_layer));
        let bot_rgba = self.view3d.settings.soldermask.rgba(bot_layer.or(top_layer));
        (top_rgba, bot_rgba)
    }

    pub fn effective_3d_soldermask_rgb(&self) -> [f32; 3] {
        let c = self.effective_3d_soldermask_colors().0;
        [c[0], c[1], c[2]]
    }

    /// Returns the 3D world-space orbit pivot under viewport pixel `(vp_x, vp_y)` (top-left origin):
    /// the hit point on the PCB if the cursor is over the board, or the nearest point on the PCB
    /// if the cursor is off in space.
    pub fn pick_3d_orbit_pivot(&self, vp_x: f32, vp_y: f32, vp_w: f32, vp_h: f32) -> [f32; 3] {
        let br = self.active_3d_board_rect();
        if br.width() <= 1e-4 || br.height() <= 1e-4 {
            return self.view3d.camera.target;
        }
        let half_extents = [
            (br.width() * 0.5) as f32,
            (br.height() * 0.5) as f32,
            (self.active_3d_thickness_mm() * 0.5).max(0.05),
        ];
        self.view3d
            .camera
            .pick_orbit_pivot(vp_x, vp_y, vp_w, vp_h, half_extents)
    }

    /// Ray-casts through `(vp_x, vp_y)` (top-left origin) onto the top (`+t/2`) or bottom (`-t/2`)
    /// face of the 3D PCB, runs exact 2D `gerber-geom` entity picking on the hit side's layers,
    /// populates the Info panel, and highlights the picked entity on the 3D board!
    pub fn pick_3d_at(&mut self, vp_x: f32, vp_y: f32, vp_w: f32, vp_h: f32) {
        let br = self.active_3d_board_rect();
        if br.width() <= 1e-4 || br.height() <= 1e-4 || self.layers.is_empty() {
            return;
        }
        let half_z = self.active_3d_thickness_mm() * 0.5;
        let (orig, dir) = self.view3d.camera.screen_ray(vp_x, vp_y, vp_w, vp_h);
        if dir[2].abs() < 1e-5 {
            return;
        }

        // Intersect both top and bottom planes and pick the nearest hit in front of the camera
        let mut best: Option<(f32, bool, [f32; 2])> = None;
        for (is_bottom, plane_z) in [(false, half_z), (true, -half_z)] {
            let t = (plane_z - orig[2]) / dir[2];
            if t <= 0.0 {
                continue;
            }
            let hx = orig[0] + dir[0] * t;
            let hy = orig[1] + dir[1] * t;
            let bx = hx as f64 + br.center().x;
            let by = hy as f64 + br.center().y;
            if bx >= br.min_pos.x
                && bx <= br.max_pos.x
                && by >= br.min_pos.y
                && by <= br.max_pos.y
                && best.is_none_or(|b| t < b.0)
            {
                best = Some((t, is_bottom, [bx as f32, by as f32]));
            }
        }

        let Some((_, is_bottom, hit_xy)) = best else {
            self.set_active_entity(None);
            self.view3d.picked_uv = [0.0; 4];
            return;
        };

        let board_pt = Vec2d::new(hit_xy[0] as f64, hit_xy[1] as f64);
        // Priority order on hit side: copper -> pads -> overlay -> soldermask -> any visible layer on side
        let mut candidate_ids: Vec<u64> = Vec::new();
        for want_copper in [true, false] {
            for layer in self.layers.iter().rev() {
                if !layer.visible {
                    continue;
                }
                let lt = layer.layer_type();
                let on_side = if is_bottom {
                    lt.is_band(LayerType::COPPER_BOTTOM)
                        || lt.is_band(LayerType::PADS_BOTTOM)
                        || lt.is_band(LayerType::OVERLAY_BOTTOM)
                        || lt.is_band(LayerType::SOLDERMASK_BOTTOM)
                        || lt.is_band(LayerType::PASTE_BOTTOM)
                } else {
                    lt.is_band(LayerType::COPPER_TOP)
                        || lt.is_band(LayerType::PADS_TOP)
                        || lt.is_band(LayerType::OVERLAY_TOP)
                        || lt.is_band(LayerType::SOLDERMASK_TOP)
                        || lt.is_band(LayerType::PASTE_TOP)
                };
                if !on_side {
                    continue;
                }
                let is_cu = lt.is_band(LayerType::COPPER_TOP)
                    || lt.is_band(LayerType::COPPER_BOTTOM)
                    || lt.is_band(LayerType::PADS_TOP)
                    || lt.is_band(LayerType::PADS_BOTTOM);
                if is_cu == want_copper {
                    candidate_ids.push(layer.id);
                }
            }
        }

        let hit_found = candidate_ids.into_iter().find_map(|lid| {
            let layer = self.layer_by_id(lid)?;
            let hits = layer.geom.find_entities_at_point(board_pt);
            let idx = *hits.first()?;
            let bounds = layer.geom.entities.get(idx)?.bounds;
            Some((lid, idx, bounds))
        });

        if let Some((lid, ent_idx, bounds)) = hit_found {
            self.select_layer(Some(lid));
            self.set_active_entity(Some(ent_idx));
            let bw = br.width().max(1e-4);
            let bh = br.height().max(1e-4);
            self.view3d.picked_uv = [
                ((bounds.min_pos.x - br.min_pos.x) / bw) as f32,
                ((bounds.min_pos.y - br.min_pos.y) / bh) as f32,
                ((bounds.max_pos.x - br.min_pos.x) / bw) as f32,
                ((bounds.max_pos.y - br.min_pos.y) / bh) as f32,
            ];
        } else {
            self.set_active_entity(None);
            self.view3d.picked_uv = [0.0; 4];
        }
    }

    // ------------------------------------------------------------------
    // Viewport pointer interaction (viewport coordinates: origin bottom-left, Y-up)

    pub fn on_viewport_pointer_move(&mut self, vp_pos: Vec2d) {
        self.mouse_pos = vp_pos;
        if (self.prev_mouse_pos.x - vp_pos.x).abs() < 1e-9
            && (self.prev_mouse_pos.y - vp_pos.y).abs() < 1e-9
        {
            return;
        }
        self.world_mouse_pos = self.camera.world_pos_from_viewport_pos(vp_pos);
        self.prev_mouse_pos = vp_pos;

        match self.mouse_mode {
            MouseDragAction::Pan => {
                let new_w = self.camera.world_pos_from_viewport_pos(self.mouse_pos);
                let old_w = self.camera.world_pos_from_viewport_pos(self.drag_start_pos);
                let diff = new_w.subtract(old_w).negate();
                self.camera.view_rect = self.camera.view_rect.offset(diff);
                self.drag_start_pos = self.mouse_pos;
                self.camera.should_fit_to_viewport = false;
            }
            MouseDragAction::Zoom => {
                let d = self.mouse_pos.subtract(self.drag_cur_pos);
                let factor = (d.y * 0.01).clamp(-0.25, 0.25);
                self.camera
                    .zoom_at_point(self.zoom_anchor_world, 1.0 - factor);
                self.drag_cur_pos = self.mouse_pos;
            }
            MouseDragAction::ZoomSelect => {
                self.drag_cur_pos = self.mouse_pos;
                if self.drag_cur_pos.subtract(self.drag_start_pos).length() > 4.0 {
                    self.drag_rect = Rect::from_points(self.drag_start_pos, self.drag_cur_pos).normalize();
                }
            }
            MouseDragAction::MaybeSelect => {
                if self.mouse_pos.subtract(self.drag_start_pos).length()
                    > DRAG_SELECT_OFFSET_START_DIST
                {
                    self.set_active_entity(None);
                    self.mouse_mode = MouseDragAction::Select;
                    self.drag_cur_pos = self.mouse_pos;
                    self.drag_rect = Rect::from_points(self.drag_start_pos, self.drag_cur_pos);
                }
            }
            MouseDragAction::Select => {
                self.drag_cur_pos = self.mouse_pos;
                self.drag_rect = Rect::from_points(self.drag_start_pos, self.drag_cur_pos);
                let board_rect = self.camera.board_rect_from_viewport_rect(self.drag_rect);
                let touching = self.drag_rect.min_pos.x > self.drag_rect.max_pos.x;
                if let Some(sel_id) = self.selected_layer_id
                    && let Some(layer) = self.layer_by_id_mut(sel_id)
                {
                    let g = layer.geom_mut();
                    if touching {
                        g.flag_touching_entities(
                            board_rect,
                            entity_flags::HOVERED | entity_flags::SELECTED,
                            entity_flags::HOVERED,
                        );
                    } else {
                        g.flag_enclosed_entities(
                            board_rect,
                            entity_flags::HOVERED | entity_flags::SELECTED,
                            entity_flags::HOVERED,
                        );
                    }
                    layer.mark_flags_dirty();
                }
            }
            MouseDragAction::None => {
                if self.measure.dragging {
                    self.measure.end_world = self.camera.world_pos_from_viewport_pos(self.mouse_pos);
                }
                if !self.measure.active_mode
                    && let Some(sel_id) = self.selected_layer_id
                {
                    let board_pos = self.camera.board_pos_from_viewport_pos(self.mouse_pos);
                    if let Some(layer) = self.layer_by_id_mut(sel_id) {
                        layer.geom_mut().flag_entities_at_point(
                            board_pos,
                            entity_flags::HOVERED,
                            entity_flags::HOVERED,
                        );
                        layer.mark_flags_dirty();
                    }
                }
            }
        }
    }

    pub fn on_viewport_mouse_down(&mut self, button: u8, vp_pos: Vec2d, ctrl_held: bool) {
        self.mouse_pos = vp_pos;
        match button {
            0 => {
                // Left button
                if self.measure.active_mode {
                    let w = self.camera.world_pos_from_viewport_pos(vp_pos);
                    self.measure.start_world = w;
                    self.measure.end_world = w;
                    self.measure.dragging = true;
                    self.measure.line_visible = false;
                } else if ctrl_held {
                    self.camera.zoom_anim = false;
                    self.drag_start_pos = vp_pos;
                    self.drag_cur_pos = vp_pos;
                    self.drag_rect = Rect::default();
                    self.mouse_mode = MouseDragAction::ZoomSelect;
                } else {
                    self.camera.zoom_anim = false;
                    self.drag_start_pos = vp_pos;
                    self.mouse_mode = MouseDragAction::MaybeSelect;

                    if let Some(sel_id) = self.selected_layer_id {
                        let board_pos = self.camera.board_pos_from_viewport_pos(vp_pos);
                        let indices = self
                            .layer_by_id(sel_id)
                            .map(|l| l.geom.find_entities_at_point(board_pos))
                            .unwrap_or_default();
                        if indices != self.active_entities {
                            self.active_entity_cycle = 0;
                        }
                        self.active_entities = indices.clone();
                        let chosen = if !indices.is_empty() && self.active_entity_cycle < indices.len()
                        {
                            Some(indices[self.active_entity_cycle])
                        } else {
                            None
                        };
                        self.active_entity_idx = chosen;
                        if !indices.is_empty() {
                            self.active_entity_cycle =
                                (self.active_entity_cycle + 1) % (indices.len() + 1);
                        }
                        if let Some(layer) = self.layer_by_id_mut(sel_id) {
                            let g = layer.geom_mut();
                            g.clear_entity_flags(entity_flags::ALL_SELECT);
                            if !indices.is_empty() {
                                if let Some(c) = chosen {
                                    g.entities[c].flags |= entity_flags::ACTIVE;
                                }
                                for &i in &indices {
                                    g.entities[i].flags |= entity_flags::HOVERED;
                                }
                            }
                            layer.mark_flags_dirty();
                        }
                    }
                }
            }
            1 => {
                // Right button: Pan
                self.camera.zoom_anim = false;
                self.drag_start_pos = vp_pos;
                self.mouse_mode = MouseDragAction::Pan;
            }
            2 => {
                // Middle button: Zoom
                self.camera.zoom_anim = false;
                self.zoom_anchor_world = self.camera.world_pos_from_viewport_pos(vp_pos);
                self.drag_start_pos = vp_pos;
                self.drag_cur_pos = vp_pos;
                self.mouse_mode = MouseDragAction::Zoom;
            }
            _ => {}
        }
    }

    pub fn on_viewport_mouse_up(&mut self, button: u8, vp_pos: Vec2d) {
        self.mouse_pos = vp_pos;
        match button {
            0 => {
                if self.measure.dragging {
                    self.measure.end_world = self.camera.world_pos_from_viewport_pos(vp_pos);
                    self.measure.line_visible = true;
                    self.measure.dragging = false;
                } else if self.mouse_mode == MouseDragAction::ZoomSelect {
                    let vp_rect = Rect::new(0.0, 0.0, self.camera.viewport_size.x, self.camera.viewport_size.y);
                    let corrected = correct_aspect_ratio(
                        vp_rect.aspect_ratio(),
                        self.drag_rect,
                        AspectCorrection::Expand,
                    );
                    let d = corrected.normalize();
                    if d.width() > 2.0 && d.height() > 2.0 {
                        let wrect = self.camera.world_rect_from_viewport_rect(d);
                        self.camera.zoom_to_rect(wrect, 1.1);
                        self.camera.should_fit_to_viewport = false;
                    }
                    self.mouse_mode = MouseDragAction::None;
                } else if self.mouse_mode == MouseDragAction::Select {
                    if let Some(sel_id) = self.selected_layer_id
                        && let Some(layer) = self.layer_by_id_mut(sel_id)
                    {
                        layer.geom_mut().select_hovered_entities();
                        layer.mark_flags_dirty();
                    }
                    self.mouse_mode = MouseDragAction::None;
                } else {
                    self.mouse_mode = MouseDragAction::None;
                }
            }
            1 | 2 => {
                self.mouse_mode = MouseDragAction::None;
            }
            _ => {}
        }
    }

    pub fn on_viewport_scroll(&mut self, delta_y: f64, vp_pos: Vec2d) {
        self.mouse_pos = vp_pos;
        if delta_y.abs() < 1e-6 {
            return;
        }
        let scale_factor = if delta_y > 0.0 { 0.9 } else { 1.1 };
        let world_pt = self.camera.world_pos_from_viewport_pos(vp_pos);
        self.camera.zoom_at_point(world_pt, scale_factor);
    }

    pub fn set_measure_mode(&mut self, active: bool) {
        if self.measure.active_mode == active {
            return;
        }
        self.measure.active_mode = active;
        if active {
            if let Some(sel_id) = self.selected_layer_id
                && let Some(layer) = self.layer_by_id_mut(sel_id)
            {
                layer.geom_mut().clear_entity_flags(entity_flags::HOVERED);
                layer.mark_flags_dirty();
            }
            self.mouse_mode = MouseDragAction::None;
        }
    }
}
