use std::collections::BTreeMap;
use std::fmt;

use crate::aperture::{GerberAperture, GerberApertureMacro};
use crate::enums::*;
use crate::error::{GerberError, GerberErrorCode, GerberResult};
use crate::math::{Rect, Vec2d};
use crate::reader::GerberReader;

/// Layer type classification (matches C++ `gerber_lib::layer::type_t` numeric bands).
/// Inner copper layers occupy `[COPPER_INNER, COPPER_INNER + 1000)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LayerType(pub i32);

impl LayerType {
    pub const UNKNOWN: Self = Self(0);
    pub const OTHER: Self = Self(1000);
    pub const VCUT: Self = Self(2000);
    pub const BOARD: Self = Self(3000);
    pub const OUTLINE: Self = Self(4000);
    pub const MECHANICAL: Self = Self(5000);
    pub const INFO: Self = Self(6000);
    pub const KEEPOUT: Self = Self(7000);
    pub const PADS: Self = Self(8000);
    pub const DRILL: Self = Self(9000);
    pub const PASTE_TOP: Self = Self(10000);
    pub const PADS_TOP: Self = Self(11000);
    pub const ASSEMBLY_TOP: Self = Self(11500);
    pub const OVERLAY_TOP: Self = Self(12000);
    pub const SOLDERMASK_TOP: Self = Self(13000);
    pub const DRILL_TOP: Self = Self(14000);
    pub const COPPER_TOP: Self = Self(15000);
    pub const COPPER_INNER: Self = Self(16000);
    pub const COPPER_BOTTOM: Self = Self(17000);
    pub const DRILL_BOTTOM: Self = Self(18000);
    pub const SOLDERMASK_BOTTOM: Self = Self(19000);
    pub const OVERLAY_BOTTOM: Self = Self(20000);
    pub const ASSEMBLY_BOTTOM: Self = Self(20500);
    pub const PADS_BOTTOM: Self = Self(21000);
    pub const PASTE_BOTTOM: Self = Self(22000);

    #[inline]
    pub const fn is_band(self, band: Self) -> bool {
        self.0 >= band.0 && self.0 < band.0 + 1000
    }

    pub const fn name(self) -> &'static str {
        if self.is_band(Self::UNKNOWN) {
            "unknown"
        } else if self.is_band(Self::OTHER) {
            "other"
        } else if self.is_band(Self::VCUT) {
            "vcut"
        } else if self.is_band(Self::BOARD) {
            "board"
        } else if self.is_band(Self::OUTLINE) {
            "outline"
        } else if self.is_band(Self::MECHANICAL) {
            "mechanical"
        } else if self.is_band(Self::INFO) {
            "info"
        } else if self.is_band(Self::KEEPOUT) {
            "keepout"
        } else if self.is_band(Self::PADS) {
            "pads"
        } else if self.is_band(Self::DRILL) {
            "drill"
        } else if self.is_band(Self::PASTE_TOP) {
            "paste_top"
        } else if self.is_band(Self::PADS_TOP) {
            "pads_top"
        } else if self.is_band(Self::OVERLAY_TOP) {
            "overlay_top"
        } else if self.is_band(Self::SOLDERMASK_TOP) {
            "soldermask_top"
        } else if self.is_band(Self::DRILL_TOP) {
            "drill_top"
        } else if self.is_band(Self::COPPER_TOP) {
            "copper_top"
        } else if self.is_band(Self::COPPER_INNER) {
            "copper_inner"
        } else if self.is_band(Self::COPPER_BOTTOM) {
            "copper_bottom"
        } else if self.is_band(Self::DRILL_BOTTOM) {
            "drill_bottom"
        } else if self.is_band(Self::SOLDERMASK_BOTTOM) {
            "soldermask_bottom"
        } else if self.is_band(Self::OVERLAY_BOTTOM) {
            "overlay_bottom"
        } else if self.is_band(Self::PADS_BOTTOM) {
            "pads_bottom"
        } else if self.is_band(Self::PASTE_BOTTOM) {
            "paste_bottom"
        } else {
            "?unclassifiable!?"
        }
    }

    pub const fn friendly_name(self) -> &'static str {
        if self.is_band(Self::UNKNOWN) {
            "Unknown"
        } else if self.is_band(Self::OTHER) {
            "Other"
        } else if self.is_band(Self::VCUT) {
            "V-Cut"
        } else if self.is_band(Self::BOARD) {
            "Board"
        } else if self.is_band(Self::OUTLINE) {
            "Outline"
        } else if self.is_band(Self::MECHANICAL) {
            "Mechanical"
        } else if self.is_band(Self::INFO) {
            "Info"
        } else if self.is_band(Self::KEEPOUT) {
            "Keep Out"
        } else if self.is_band(Self::PADS) {
            "Pads"
        } else if self.is_band(Self::DRILL) {
            "Drill"
        } else if self.is_band(Self::PASTE_TOP) {
            "Top paste"
        } else if self.is_band(Self::PADS_TOP) {
            "Top pads"
        } else if self.is_band(Self::OVERLAY_TOP) {
            "Top overlay"
        } else if self.is_band(Self::SOLDERMASK_TOP) {
            "Top soldermask"
        } else if self.is_band(Self::DRILL_TOP) {
            "[Top drill]"
        } else if self.is_band(Self::COPPER_TOP) {
            "Top copper"
        } else if self.is_band(Self::COPPER_INNER) {
            "Inner copper"
        } else if self.is_band(Self::COPPER_BOTTOM) {
            "Bottom copper"
        } else if self.is_band(Self::DRILL_BOTTOM) {
            "[Bottom drill]"
        } else if self.is_band(Self::SOLDERMASK_BOTTOM) {
            "Bottom soldermask"
        } else if self.is_band(Self::OVERLAY_BOTTOM) {
            "Bottom overlay"
        } else if self.is_band(Self::PADS_BOTTOM) {
            "Bottom pads"
        } else if self.is_band(Self::PASTE_BOTTOM) {
            "Bottom paste"
        } else {
            "Unclassified"
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GerberArc {
    pub pos: Vec2d,
    pub size: Vec2d,
    pub start_angle: f64,
    pub end_angle: f64,
}

impl GerberArc {
    pub fn sweep_angle(&self) -> f64 {
        let sweep = self.end_angle - self.start_angle;
        if sweep == 0.0 { 360.0 } else { sweep }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct GerberFormat {
    pub omit_zeros: GerberOmitZeros,
    pub coordinate: GerberCoordinate,
    pub integral_part_x: i32,
    pub decimal_part_x: i32,
    pub integral_part_y: i32,
    pub decimal_part_y: i32,
    pub sequence_number_limit: i32,
    pub general_function_limit: i32,
    pub plot_function_limit: i32,
    pub misc_function_limit: i32,
}

#[derive(Clone, Debug)]
pub struct GerberKnockout {
    pub first_instance: bool,
    pub knockout_type: GerberKnockoutType,
    pub polarity: GerberPolarity,
    pub lower_left: Vec2d,
    pub size: Vec2d,
    pub border: f64,
}

impl Default for GerberKnockout {
    fn default() -> Self {
        Self {
            first_instance: false,
            knockout_type: GerberKnockoutType::NoKnockout,
            polarity: GerberPolarity::Positive,
            lower_left: Vec2d::ZERO,
            size: Vec2d::ZERO,
            border: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GerberStepAndRepeat {
    pub pos: Vec2d,
    pub distance: Vec2d,
}

impl Default for GerberStepAndRepeat {
    fn default() -> Self {
        Self {
            pos: Vec2d::new(1.0, 1.0),
            distance: Vec2d::ZERO,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GerberLevel {
    pub knockout: GerberKnockout,
    pub step_and_repeat: GerberStepAndRepeat,
    pub sr_group_id: i32,
    pub polarity: GerberPolarity,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct GerberNetState {
    pub axis_select: GerberAxisSelect,
    pub mirror_state: GerberMirrorState,
    pub unit: GerberUnit,
    pub offset: Vec2d,
    pub scale: Vec2d,
    pub object_mirror: GerberMirrorState,
    pub object_rotation: f64,
    pub object_scale: f64,
}

impl Default for GerberNetState {
    fn default() -> Self {
        Self {
            axis_select: GerberAxisSelect::None,
            mirror_state: GerberMirrorState::None,
            unit: GerberUnit::Inch,
            offset: Vec2d::ZERO,
            scale: Vec2d::new(1.0, 1.0),
            object_mirror: GerberMirrorState::None,
            object_rotation: 0.0,
            object_scale: 1.0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GerberNet {
    pub start: Vec2d,
    pub end: Vec2d,
    pub bounding_box: Rect,
    pub aperture: i32,
    pub aperture_state: GerberApertureState,
    pub interpolation_method: GerberInterpolation,
    pub circle_segment: GerberArc,
    pub num_region_points: i32,
    pub label: String,
    pub hidden: bool,
    pub entity_id: i32,
    pub level_idx: usize,
    pub net_state_idx: usize,
}

#[derive(Clone, Debug, Default)]
pub struct GerberState {
    pub current_x: i64,
    pub current_y: i64,
    pub previous_x: i64,
    pub previous_y: i64,
    pub center_x: i64,
    pub center_y: i64,
    pub current_aperture: i32,
    pub changed_state: bool,
    pub aperture_state: GerberApertureState,
    pub interpolation: GerberInterpolation,
    pub previous_interpolation: GerberInterpolation,
    pub is_region_fill: bool,
    pub is_multi_quadrant: bool,
    pub region_start_idx: Option<usize>,
    pub level_idx: usize,
    pub net_state_idx: usize,
}

impl GerberState {
    #[inline]
    pub fn set_changed(&mut self, changed: bool) {
        self.changed_state = changed;
    }
}

#[derive(Clone, Debug)]
pub struct GerberEntity {
    pub line_number_begin: usize,
    pub line_number_end: usize,
    pub net_index: usize,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct GerberImageInfo {
    pub image_name: String,
    pub polarity: GerberPolarity,
    pub extent: Rect,
    pub offset_a: f64,
    pub offset_b: f64,
    pub image_rotation: f64,
    pub justify_a: GerberImageJustify,
    pub justify_b: GerberImageJustify,
    pub image_justify_offset_a: f64,
    pub image_justify_offset_b: f64,
    pub image_justify_offset_actual_a: f64,
    pub image_justify_offset_actual_b: f64,
    pub plotter_film: String,
    pub filetype_name: String,
}

impl Default for GerberImageInfo {
    fn default() -> Self {
        Self {
            image_name: String::new(),
            polarity: GerberPolarity::Unspecified,
            extent: Rect::INVERTED_SENTINEL,
            offset_a: 0.0,
            offset_b: 0.0,
            image_rotation: 0.0,
            justify_a: GerberImageJustify::None,
            justify_b: GerberImageJustify::None,
            image_justify_offset_a: 0.0,
            image_justify_offset_b: 0.0,
            image_justify_offset_actual_a: 0.0,
            image_justify_offset_actual_b: 0.0,
            plotter_film: String::new(),
            filetype_name: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GerberApertureInfo {
    pub parameters: [f64; 5],
    pub number: i32,
    pub level: i32,
    pub count: i32,
    pub aperture_type: GerberApertureType,
}

#[derive(Clone, Debug, Default)]
pub struct GerberStats {
    pub errors: Vec<GerberError>,
    pub apertures: Vec<GerberApertureInfo>,
    pub d_codes: Vec<GerberApertureInfo>,
    pub level_count: i32,
    pub g0: i32,
    pub g1: i32,
    pub g2: i32,
    pub g3: i32,
    pub g4: i32,
    pub g36: i32,
    pub g37: i32,
    pub g54: i32,
    pub g55: i32,
    pub g70: i32,
    pub g71: i32,
    pub g74: i32,
    pub g75: i32,
    pub g90: i32,
    pub g91: i32,
    pub d1: i32,
    pub d2: i32,
    pub d3: i32,
    pub m0: i32,
    pub m1: i32,
    pub m2: i32,
    pub unknown_g_codes: i32,
    pub unknown_d_codes: i32,
    pub unknown_m_codes: i32,
    pub d_code_errors: i32,
    pub x_count: i32,
    pub y_count: i32,
    pub i_count: i32,
    pub j_count: i32,
    pub star_count: i32,
    pub unknown_count: i32,
}

impl GerberStats {
    pub fn add_aperture(
        &mut self,
        level: i32,
        number: i32,
        aperture_type: GerberApertureType,
        parameters: Option<[f64; 5]>,
    ) {
        if self
            .apertures
            .iter()
            .any(|a| a.number == number && a.aperture_type == aperture_type)
        {
            return;
        }
        self.apertures.push(GerberApertureInfo {
            parameters: parameters.unwrap_or([0.0; 5]),
            number,
            level,
            count: 0,
            aperture_type,
        });
    }

    pub fn add_new_d_list(&mut self, number: i32) {
        if self.d_codes.iter().any(|d| d.number == number) {
            return;
        }
        self.d_codes.push(GerberApertureInfo {
            number,
            count: 0,
            ..Default::default()
        });
    }

    pub fn increment_d_list_count(&mut self, number: i32, count: i32) -> GerberResult {
        for d in &mut self.d_codes {
            if d.number == number {
                d.count += count;
                return Ok(());
            }
        }
        Err(GerberErrorCode::UndefinedDCode)
    }

    pub fn record_error(
        &mut self,
        reader: &GerberReader,
        code: GerberErrorCode,
        msg: impl Into<String>,
    ) -> GerberErrorCode {
        let msg = msg.into();
        let error_message = format!(
            "error ({}) at line {}: {}",
            code, reader.line_number, msg
        );
        log::debug!("{}", error_message);
        self.errors.push(GerberError {
            code,
            message: error_message,
            filename: reader.filename.clone(),
            line_number: reader.line_number,
        });
        code
    }
}

#[derive(Clone, Debug, Default)]
pub struct GerberImage {
    pub file_type: GerberFileType,
    pub format: GerberFormat,
    pub apertures: BTreeMap<i32, GerberAperture>,
    pub aperture_macros: Vec<GerberApertureMacro>,
    pub nets: Vec<GerberNet>,
    pub levels: Vec<GerberLevel>,
    pub net_states: Vec<GerberNetState>,
    pub info: GerberImageInfo,
}

impl GerberImage {
    pub fn push_level(&mut self) -> usize {
        let mut lvl = GerberLevel::default();
        if let Some(prev) = self.levels.last() {
            lvl.name = prev.name.clone();
            lvl.step_and_repeat = prev.step_and_repeat;
            lvl.sr_group_id = prev.sr_group_id;
            lvl.polarity = prev.polarity;
            lvl.knockout = prev.knockout.clone();
            lvl.knockout.first_instance = false;
        }
        let idx = self.levels.len();
        self.levels.push(lvl);
        idx
    }

    pub fn push_net_state(&mut self) -> usize {
        let ns = self.net_states.last().cloned().unwrap_or_default();
        let idx = self.net_states.len();
        self.net_states.push(ns);
        idx
    }
}

#[derive(Clone, Copy, Debug)]
pub enum GerberDrawElement {
    Line {
        start: Vec2d,
        end: Vec2d,
    },
    Arc {
        center: Vec2d,
        start_degrees: f64,
        end_degrees: f64,
        radius: f64,
    },
}

impl fmt::Display for GerberDrawElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Line { start, end } => write!(f, "line: {},{}", start, end),
            Self::Arc {
                center,
                start_degrees,
                end_degrees,
                radius,
            } => write!(
                f,
                "arc: at {}, from {} to {}, radius {}",
                center, start_degrees, end_degrees, radius
            ),
        }
    }
}

pub trait GerberDraw {
    fn fill_elements(
        &mut self,
        elements: &[GerberDrawElement],
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> GerberResult;

    fn draw_analytic_circle(
        &mut self,
        _center: Vec2d,
        _radius: f64,
        _polarity: GerberPolarity,
        _net: &GerberNet,
    ) -> Option<GerberResult> {
        None
    }

    fn draw_analytic_capsule(
        &mut self,
        _p0: Vec2d,
        _p1: Vec2d,
        _radius: f64,
        _polarity: GerberPolarity,
        _net: &GerberNet,
    ) -> Option<GerberResult> {
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_analytic_arc(
        &mut self,
        _center: Vec2d,
        _radius: f64,
        _start_degrees: f64,
        _end_degrees: f64,
        _half_width: f64,
        _polarity: GerberPolarity,
        _net: &GerberNet,
    ) -> Option<GerberResult> {
        None
    }
}
