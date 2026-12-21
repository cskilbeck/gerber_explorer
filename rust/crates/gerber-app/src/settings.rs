use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum Units {
    #[default]
    Mm = 0,
    Inch = 1,
}

impl Units {
    pub fn from_i32(v: i32) -> Self {
        if v == 1 { Self::Inch } else { Self::Mm }
    }

    pub fn scale(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Inch => 1.0 / 25.4,
        }
    }

    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Inch => "in",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum ThemePreference {
    #[default]
    System = 0,
    Dark = 1,
    Light = 2,
}

impl ThemePreference {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Dark,
            2 => Self::Light,
            _ => Self::System,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[repr(i32)]
pub enum BoardView {
    #[default]
    All = 0,
    Top = 1,
    Bottom = 2,
}

impl BoardView {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Top,
            2 => Self::Bottom,
            _ => Self::All,
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Top,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::All,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorSetting {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Default for ColorSetting {
    fn default() -> Self {
        Self {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        }
    }
}

impl ColorSetting {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn to_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LayerSetting {
    pub filename: String,
    pub color: String,
    pub visible: bool,
    pub inverted: bool,
    pub index: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub wireframe: bool,
    pub show_axes: bool,
    pub show_extent: bool,
    pub flip_x: bool,
    pub flip_y: bool,
    pub window_maximized: bool,
    pub outline_width: f32,
    pub outline_color: ColorSetting,
    pub background_color: ColorSetting,
    pub window_width: i32,
    pub window_height: i32,
    pub window_xpos: i32,
    pub window_ypos: i32,
    pub multisamples: i32,
    pub tesselation_quality: i32,
    pub tesselation_delay: f32,
    pub dynamic_tesselation: bool,
    pub view_toolbar: bool,
    pub board_view: i32,
    pub units: i32,
    pub theme: i32,
    pub language: String,
    pub files: Vec<LayerSetting>,

    // 3D PCB View settings
    pub view_3d: bool,
    pub pcb3d_mode: String,
    pub pcb3d_curve_quality: String,
    pub pcb3d_thickness_mm: f32,
    pub pcb3d_soldermask: String,
    pub pcb3d_finish: String,
    pub pcb3d_map_resolution: u32,
    pub pcb3d_orbit_mode: String,
    pub pcb3d_projection: String,
    pub pcb3d_silkscreen_color: ColorSetting,
    pub pcb3d_substrate_color: ColorSetting,
    pub pcb3d_show_paste: bool,
    pub pcb3d_explode_mm: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            wireframe: false,
            show_axes: true,
            show_extent: true,
            flip_x: false,
            flip_y: false,
            window_maximized: false,
            outline_width: 2.5,
            outline_color: ColorSetting::new(0.0, 0.0, 0.0, 1.0),
            background_color: ColorSetting::new(0.02, 0.03, 0.25, 1.0),
            window_width: 1600,
            window_height: 900,
            window_xpos: 100,
            window_ypos: 100,
            multisamples: 4,
            tesselation_quality: 1,
            tesselation_delay: 0.05,
            dynamic_tesselation: true,
            view_toolbar: true,
            board_view: 0,
            units: 0,
            theme: 0,
            language: "system".to_owned(),
            files: Vec::new(),
            view_3d: false,
            pcb3d_mode: "render".to_owned(),
            pcb3d_curve_quality: "high".to_owned(),
            pcb3d_thickness_mm: 1.6,
            pcb3d_soldermask: "green".to_owned(),
            pcb3d_finish: "enig_gold".to_owned(),
            pcb3d_map_resolution: 2048,
            pcb3d_orbit_mode: "turntable".to_owned(),
            pcb3d_projection: "perspective".to_owned(),
            pcb3d_silkscreen_color: ColorSetting::new(0.95, 0.95, 0.94, 1.0),
            pcb3d_substrate_color: ColorSetting::new(0.56, 0.50, 0.28, 1.0),
            pcb3d_show_paste: false,
            pcb3d_explode_mm: 0.0,
        }
    }
}

impl Settings {
    pub fn units_enum(&self) -> Units {
        Units::from_i32(self.units)
    }

    pub fn theme_enum(&self) -> ThemePreference {
        ThemePreference::from_i32(self.theme)
    }

    pub fn board_view_enum(&self) -> BoardView {
        BoardView::from_i32(self.board_view)
    }

    pub fn clamp_valid(&mut self) {
        self.board_view = self.board_view.clamp(0, 2);
        self.tesselation_quality = self.tesselation_quality.clamp(0, 2);
        self.units = if self.units == 1 { 1 } else { 0 };
        self.theme = self.theme.clamp(0, 2);
        self.multisamples = self.multisamples.clamp(1, 8);
        self.outline_width = self.outline_width.clamp(0.0, 8.0);
        self.pcb3d_thickness_mm = self.pcb3d_thickness_mm.clamp(0.2, 6.0);
        self.pcb3d_explode_mm = self.pcb3d_explode_mm.clamp(0.0, 12.0);
        self.pcb3d_map_resolution = self.pcb3d_map_resolution.clamp(1024, 8192);
    }

    /// Resilient per-field JSON loader compatible with C++ `settings.json`.
    pub fn load_from_path(path: &Path) -> Option<Self> {
        let content = std::fs::read_to_string(path).ok()?;
        Self::load_from_json_str(&content)
    }

    /// Resilient per-field JSON parser usable on both native and Web (`localStorage` / file drop).
    pub fn load_from_json_str(content: &str) -> Option<Self> {
        let val: Value = serde_json::from_str(content).ok()?;
        let obj = val.as_object()?;
        let mut s = Self::default();

        macro_rules! load_field {
            ($field:ident) => {
                if let Some(v) = obj.get(stringify!($field)) {
                    if let Ok(parsed) = serde_json::from_value(v.clone()) {
                        s.$field = parsed;
                    } else {
                        log::warn!(
                            "Failed to parse setting '{}', keeping default",
                            stringify!($field)
                        );
                    }
                }
            };
        }

        load_field!(wireframe);
        load_field!(show_axes);
        load_field!(show_extent);
        load_field!(flip_x);
        load_field!(flip_y);
        load_field!(window_maximized);
        load_field!(outline_width);
        load_field!(outline_color);
        load_field!(background_color);
        load_field!(window_width);
        load_field!(window_height);
        load_field!(window_xpos);
        load_field!(window_ypos);
        load_field!(multisamples);
        load_field!(tesselation_quality);
        load_field!(tesselation_delay);
        load_field!(dynamic_tesselation);
        load_field!(view_toolbar);
        load_field!(board_view);
        load_field!(units);
        load_field!(theme);
        load_field!(language);
        load_field!(files);
        load_field!(view_3d);
        load_field!(pcb3d_mode);
        load_field!(pcb3d_curve_quality);
        load_field!(pcb3d_thickness_mm);
        load_field!(pcb3d_soldermask);
        load_field!(pcb3d_finish);
        load_field!(pcb3d_map_resolution);
        load_field!(pcb3d_orbit_mode);
        load_field!(pcb3d_projection);
        load_field!(pcb3d_silkscreen_color);
        load_field!(pcb3d_substrate_color);
        load_field!(pcb3d_show_paste);
        load_field!(pcb3d_explode_mm);

        s.clamp_valid();
        Some(s)
    }

    pub fn to_json_string(&self) -> std::io::Result<String> {
        serde_json::to_string_pretty(self).map_err(|e| std::io::Error::other(e.to_string()))
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let json = self.to_json_string()?;
        std::fs::write(path, json)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn load_web_storage() -> Option<Self> {
        let storage = web_sys::window()?.local_storage().ok()??;
        let json = storage.get_item("gerber_viewer.settings.v1").ok()??;
        Self::load_from_json_str(&json)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn save_web_storage(&self) {
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten())
            && let Ok(json) = self.to_json_string()
        {
            let _ = storage.set_item("gerber_viewer.settings.v1", &json);
        }
    }
}

pub fn default_settings_path() -> PathBuf {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(dirs) = directories::ProjectDirs::from("com.chs", "", "gerber_viewer") {
        let dir = dirs.config_dir();
        let _ = std::fs::create_dir_all(dir);
        return dir.join("settings.json");
    }
    PathBuf::from("settings.json")
}
