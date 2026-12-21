use std::path::Path;
use std::sync::Arc;

use gerber_geom::{LayerGeometry, entity_flags};
use gerber_lib::{GerberFile, LayerType, Rect};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayerOrder {
    #[default]
    All,
    Drill,
    TopPads,
    TopOuter,
    DrillTop,
    TopCopper,
    InnerCopper,
    BottomCopper,
    DrillBottom,
    BottomOuter,
    BottomPads,
    Other,
}

impl LayerOrder {
    pub fn is_top_layer(self) -> bool {
        matches!(
            self,
            Self::TopOuter | Self::TopCopper | Self::Drill | Self::TopPads
        )
    }

    pub fn is_bottom_layer(self) -> bool {
        matches!(
            self,
            Self::BottomOuter | Self::BottomCopper | Self::Drill | Self::BottomPads
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LayerDefaults {
    pub layer_type: LayerType,
    pub is_inverted: bool,
    pub layer_order: LayerOrder,
    pub color: [f32; 4],
}

const fn rgba_u8(r: u8, g: u8, b: u8, a: f32) -> [f32; 4] {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a]
}

/// Ordered identically to C++ `layer_defaults[]` (P2-05 ordering).
const LAYER_DEFAULTS: &[LayerDefaults] = &[
    LayerDefaults {
        layer_type: LayerType::UNKNOWN,
        is_inverted: false,
        layer_order: LayerOrder::Other,
        color: rgba_u8(255, 255, 0, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::VCUT,
        is_inverted: false,
        layer_order: LayerOrder::Other,
        color: rgba_u8(255, 0, 255, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::BOARD,
        is_inverted: false,
        layer_order: LayerOrder::Other,
        color: rgba_u8(0, 0, 0, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::OUTLINE,
        is_inverted: false,
        layer_order: LayerOrder::Other,
        color: rgba_u8(0, 0, 0, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::MECHANICAL,
        is_inverted: false,
        layer_order: LayerOrder::Other,
        color: rgba_u8(0, 255, 255, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::INFO,
        is_inverted: false,
        layer_order: LayerOrder::Other,
        color: rgba_u8(255, 255, 255, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::KEEPOUT,
        is_inverted: false,
        layer_order: LayerOrder::Other,
        color: rgba_u8(255, 0, 255, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::DRILL,
        is_inverted: false,
        layer_order: LayerOrder::Drill,
        color: rgba_u8(0, 0, 0, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::PASTE_TOP,
        is_inverted: false,
        layer_order: LayerOrder::TopOuter,
        color: rgba_u8(192, 192, 192, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::PADS_TOP,
        is_inverted: false,
        layer_order: LayerOrder::TopPads,
        color: rgba_u8(192, 192, 192, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::OVERLAY_TOP,
        is_inverted: false,
        layer_order: LayerOrder::TopOuter,
        color: rgba_u8(255, 255, 255, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::SOLDERMASK_TOP,
        is_inverted: true,
        layer_order: LayerOrder::TopOuter,
        color: rgba_u8(0, 100, 0, 0.75),
    },
    LayerDefaults {
        layer_type: LayerType::COPPER_TOP,
        is_inverted: false,
        layer_order: LayerOrder::TopCopper,
        color: rgba_u8(0xAC, 0xAA, 0x34, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::COPPER_INNER,
        is_inverted: false,
        layer_order: LayerOrder::InnerCopper,
        color: rgba_u8(0xAC, 0xAA, 0x34, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::COPPER_BOTTOM,
        is_inverted: false,
        layer_order: LayerOrder::BottomCopper,
        color: rgba_u8(0xAC, 0xAA, 0x34, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::SOLDERMASK_BOTTOM,
        is_inverted: true,
        layer_order: LayerOrder::BottomOuter,
        color: rgba_u8(0, 100, 0, 0.75),
    },
    LayerDefaults {
        layer_type: LayerType::OVERLAY_BOTTOM,
        is_inverted: false,
        layer_order: LayerOrder::BottomOuter,
        color: rgba_u8(255, 255, 255, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::PADS_BOTTOM,
        is_inverted: false,
        layer_order: LayerOrder::BottomPads,
        color: rgba_u8(192, 192, 192, 1.0),
    },
    LayerDefaults {
        layer_type: LayerType::PASTE_BOTTOM,
        is_inverted: false,
        layer_order: LayerOrder::BottomOuter,
        color: rgba_u8(192, 192, 192, 1.0),
    },
];

pub fn defaults_for_layer_type(layer_type: LayerType) -> LayerDefaults {
    let mut best = LAYER_DEFAULTS[0];
    for &d in LAYER_DEFAULTS {
        if layer_type >= d.layer_type {
            best = d;
        }
    }
    best
}

pub const FALLBACK_LAYER_COLORS: &[[f32; 4]] = &[
    rgba_u8(0, 100, 0, 1.0),
    rgba_u8(0, 139, 139, 1.0),
    rgba_u8(0, 128, 0, 1.0),
    rgba_u8(50, 205, 50, 1.0),
    rgba_u8(250, 235, 215, 1.0),
    rgba_u8(100, 149, 237, 1.0),
    rgba_u8(255, 215, 0, 1.0),
];

/// Parses C++ `#AARRGGBB` / `#RRGGBB` / `0xAARRGGBB` hex color strings (note C++ `gpu::color` is ABGR in memory,
/// while `color_to_string` writes `#RRGGBBAA` or `#AARRGGBB` — we support both `#RRGGBB` and `#AARRGGBB`).
pub fn color_from_string(s: &str) -> [f32; 4] {
    let hex = s
        .trim()
        .strip_prefix('#')
        .or_else(|| s.trim().strip_prefix("0x"))
        .unwrap_or(s.trim());
    if hex.len() == 8
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        let a = ((v >> 24) & 0xFF) as f32 / 255.0;
        let b = ((v >> 16) & 0xFF) as f32 / 255.0;
        let g = ((v >> 8) & 0xFF) as f32 / 255.0;
        let r = (v & 0xFF) as f32 / 255.0;
        return [r, g, b, a];
    }
    if hex.len() == 6
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        let r = ((v >> 16) & 0xFF) as f32 / 255.0;
        let g = ((v >> 8) & 0xFF) as f32 / 255.0;
        let b = (v & 0xFF) as f32 / 255.0;
        return [r, g, b, 1.0];
    }
    [0.0, 1.0, 0.0, 1.0]
}

pub fn color_to_string(c: [f32; 4]) -> String {
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let abgr = (to_u8(c[3]) << 24) | (to_u8(c[2]) << 16) | (to_u8(c[1]) << 8) | to_u8(c[0]);
    format!("#{:08x}", abgr)
}

pub struct GerberLayer {
    pub id: u64,
    pub file: Arc<GerberFile>,
    pub geom: Arc<LayerGeometry>,
    pub index: i32,
    pub visible: bool,
    pub invert: bool,
    pub is_outline_layer: bool,
    pub name: String,
    pub layer_order: LayerOrder,
    pub fill_color: [f32; 4],
    pub gpu_dirty: bool,
    pub flags_dirty: bool,
    pub geom_rev: u64,
    pub flags_rev: u64,
}

impl GerberLayer {
    pub fn filename(&self) -> &str {
        &self.file.filename
    }

    pub fn display_name(path: &str) -> String {
        Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_owned())
    }

    pub fn layer_type(&self) -> LayerType {
        self.file.layer_type
    }

    pub fn extent(&self) -> Rect {
        self.file.image.info.extent
    }

    pub fn active_selection_mask(&self) -> u8 {
        let mut mask = 0u8;
        for e in &self.geom.entities {
            mask |= e.flags & entity_flags::ALL_SELECT;
        }
        mask
    }

    pub fn geom_mut(&mut self) -> &mut LayerGeometry {
        Arc::make_mut(&mut self.geom)
    }

    pub fn mark_geom_dirty(&mut self) {
        self.gpu_dirty = true;
        self.geom_rev = self.geom_rev.wrapping_add(1).max(1);
    }

    pub fn mark_flags_dirty(&mut self) {
        self.flags_dirty = true;
        self.flags_rev = self.flags_rev.wrapping_add(1).max(1);
    }
}
