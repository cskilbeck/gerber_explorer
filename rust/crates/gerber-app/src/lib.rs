//! Application state, camera, commands, settings persistence, and background jobs.

pub mod camera;
pub mod jobs;
pub mod layer;
pub mod settings;
pub mod state;
pub mod view3d;
#[cfg(target_arch = "wasm32")]
pub mod web_worker;

pub use camera::{AspectCorrection, CameraState, correct_aspect_ratio};
pub use jobs::{JobResult, JobRunner, WakeFn};
pub use layer::{GerberLayer, LayerDefaults, LayerOrder, color_from_string, color_to_string, defaults_for_layer_type};
pub use settings::{BoardView, ColorSetting, LayerSetting, Settings, ThemePreference, Units, default_settings_path};
pub use state::{AppCommand, AppState, MeasureState, MouseDragAction};
pub use view3d::{
    Camera3d, Camera3dPreset, CurveQuality, MapResolution, OrbitMode, Pcb3dSettings, Pcb3dState,
    ProjectionMode, SoldermaskPreset, SurfaceFinish, View3dMode,
};
