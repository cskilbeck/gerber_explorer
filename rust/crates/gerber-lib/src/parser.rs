use std::collections::BTreeMap;
use std::f64::consts::PI;
use std::path::Path;

use crate::aperture::{
    GerberAperture, GerberApertureMacro, GerberMacroParameters, MAX_NUM_APERTURE_PARAMETERS,
};
use crate::enums::*;
use crate::error::{GerberErrorCode, GerberResult};
use crate::math::{
    Matrix, Rect, Vec2d, deg_to_rad, get_arc_extents, rad_to_deg, transform_point,
};
use crate::reader::{GerberReader, TokenizeOption, double_from_str, tokenize};
use crate::types::*;

pub const MIN_APERTURE: i32 = 10;
pub const MAX_NUM_APERTURES: i32 = 9999;

const CMD_AM: u32 = u32::from_be_bytes([0, 0, b'A', b'M']);
const CMD_AD: u32 = u32::from_be_bytes([0, 0, b'A', b'D']);
const CMD_AS: u32 = u32::from_be_bytes([0, 0, b'A', b'S']);
const CMD_TO: u32 = u32::from_be_bytes([0, 0, b'T', b'O']);
const CMD_TD: u32 = u32::from_be_bytes([0, 0, b'T', b'D']);
const CMD_FS: u32 = u32::from_be_bytes([0, 0, b'F', b'S']);
const CMD_MI: u32 = u32::from_be_bytes([0, 0, b'M', b'I']);
const CMD_MO: u32 = u32::from_be_bytes([0, 0, b'M', b'O']);
const CMD_OF: u32 = u32::from_be_bytes([0, 0, b'O', b'F']);
const CMD_IF: u32 = u32::from_be_bytes([0, 0, b'I', b'F']);
const CMD_SF: u32 = u32::from_be_bytes([0, 0, b'S', b'F']);
const CMD_IO: u32 = u32::from_be_bytes([0, 0, b'I', b'O']);
const CMD_IJ: u32 = u32::from_be_bytes([0, 0, b'I', b'J']);
const CMD_IN: u32 = u32::from_be_bytes([0, 0, b'I', b'N']);
const CMD_IP: u32 = u32::from_be_bytes([0, 0, b'I', b'P']);
const CMD_IR: u32 = u32::from_be_bytes([0, 0, b'I', b'R']);
const CMD_PF: u32 = u32::from_be_bytes([0, 0, b'P', b'F']);
const CMD_AB: u32 = u32::from_be_bytes([0, 0, b'A', b'B']);
const CMD_LM: u32 = u32::from_be_bytes([0, 0, b'L', b'M']);
const CMD_LR: u32 = u32::from_be_bytes([0, 0, b'L', b'R']);
const CMD_LS: u32 = u32::from_be_bytes([0, 0, b'L', b'S']);
const CMD_LN: u32 = u32::from_be_bytes([0, 0, b'L', b'N']);
const CMD_LP: u32 = u32::from_be_bytes([0, 0, b'L', b'P']);
const CMD_KO: u32 = u32::from_be_bytes([0, 0, b'K', b'O']);
const CMD_SR: u32 = u32::from_be_bytes([0, 0, b'S', b'R']);
const CMD_TF: u32 = u32::from_be_bytes([0, 0, b'T', b'F']);
const CMD_TA: u32 = u32::from_be_bytes([0, 0, b'T', b'A']);

const CMD_AXBY: u32 = u32::from_be_bytes(*b"AXBY");
const CMD_AYBX: u32 = u32::from_be_bytes(*b"AYBX");
const CMD_IN_UNIT: u32 = u32::from_be_bytes([0, 0, b'I', b'N']);
const CMD_MM_UNIT: u32 = u32::from_be_bytes([0, 0, b'M', b'M']);
const CMD_POS: u32 = u32::from_be_bytes([0, b'P', b'O', b'S']);
const CMD_NEG: u32 = u32::from_be_bytes([0, b'N', b'E', b'G']);

fn calculate_arc_mq(net: &mut GerberNet, is_clockwise: bool, center: Vec2d) -> GerberResult {
    net.circle_segment.pos = net.start.add(center);
    let mut d1 = center.scale(-1.0);
    let mut d2 = net.end.subtract(net.circle_segment.pos);

    if d1.x.abs() < 1.0e-6 {
        d1.x = 0.0;
    }
    if d1.y.abs() < 1.0e-6 {
        d1.y = 0.0;
    }
    if d2.x.abs() < 1.0e-6 {
        d2.x = 0.0;
    }
    if d2.y.abs() < 1.0e-6 {
        d2.y = 0.0;
    }

    let mut alpha = rad_to_deg(d1.y.atan2(d1.x));
    let mut beta = rad_to_deg(d2.y.atan2(d2.x));

    let r = center.length() * 2.0;
    net.circle_segment.size = Vec2d::new(r, r);

    if alpha < 0.0 {
        alpha += 360.0;
        beta += 360.0;
    }
    if beta < 0.0 {
        beta += 360.0;
    }
    if is_clockwise {
        if alpha - beta < 1.0e-6 {
            beta -= 360.0;
        }
    } else if beta - alpha < 1.0e-6 {
        beta += 360.0;
    }

    net.circle_segment.start_angle = alpha;
    net.circle_segment.end_angle = beta;
    Ok(())
}

fn calculate_arc_sq(net: &mut GerberNet, is_clockwise: bool, center: Vec2d) -> GerberResult {
    let centers = [
        Vec2d::new(net.start.x + center.x, net.start.y + center.y),
        Vec2d::new(net.start.x + center.x, net.start.y - center.y),
        Vec2d::new(net.start.x - center.x, net.start.y + center.y),
        Vec2d::new(net.start.x - center.x, net.start.y - center.y),
    ];

    const ALLOWABLE_DEVIATION: f64 = 0.0005;
    const ANGLE_EPS: f64 = 1e-3;
    let mut best_deviation = f64::MAX;
    let mut found = false;

    for c in centers {
        let d1 = net.start.subtract(c);
        let d2 = net.end.subtract(c);
        let start_radius = d1.length();
        let end_radius = d2.length();
        if start_radius <= 0.0 || end_radius <= 0.0 {
            continue;
        }
        let deviation = (start_radius - end_radius).abs();
        if deviation >= best_deviation || deviation >= ALLOWABLE_DEVIATION {
            continue;
        }
        let mut alpha = rad_to_deg(d1.y.atan2(d1.x));
        let mut beta = rad_to_deg(d2.y.atan2(d2.x));
        if alpha < 0.0 {
            alpha += 360.0;
        }
        if beta < 0.0 {
            beta += 360.0;
        }
        let mut sweep = if is_clockwise {
            alpha - beta
        } else {
            beta - alpha
        };
        if sweep < 0.0 {
            sweep += 360.0;
        }
        if sweep > 90.0 + ANGLE_EPS {
            continue;
        }
        let start_angle = alpha;
        let end_angle = if is_clockwise {
            alpha - sweep
        } else {
            alpha + sweep
        };
        best_deviation = deviation;
        net.circle_segment.start_angle = start_angle;
        net.circle_segment.end_angle = end_angle;
        net.circle_segment.pos = c;
        let radius = (start_radius + end_radius) * 0.5;
        net.circle_segment.size = Vec2d::new(radius * 2.0, radius * 2.0);
        found = true;
    }

    if found {
        Ok(())
    } else {
        Err(GerberErrorCode::InvalidArc)
    }
}

fn calculate_arc(
    net: &mut GerberNet,
    is_multi_quadrant: bool,
    is_clockwise: bool,
    center: Vec2d,
) -> GerberResult {
    if is_multi_quadrant {
        calculate_arc_mq(net, is_clockwise, center)
    } else {
        calculate_arc_sq(net, is_clockwise, center)
    }
}

fn update_bounds_point(bounds: &mut Rect, m: &Matrix, point: Vec2d) {
    bounds.expand_to_contain(transform_point(m, point));
}

fn make_object_linear_matrix(ns: &GerberNetState) -> Matrix {
    let mx = if matches!(
        ns.object_mirror,
        GerberMirrorState::FlipA | GerberMirrorState::FlipAB
    ) {
        -1.0
    } else {
        1.0
    };
    let my = if matches!(
        ns.object_mirror,
        GerberMirrorState::FlipB | GerberMirrorState::FlipAB
    ) {
        -1.0
    } else {
        1.0
    };
    let mut m = Matrix::scale(Vec2d::new(mx, my));
    if ns.object_rotation != 0.0 {
        m = Matrix::multiply(&m, &Matrix::rotate(ns.object_rotation));
    }
    if ns.object_scale != 1.0 {
        m = Matrix::multiply(&m, &Matrix::scale(Vec2d::new(ns.object_scale, ns.object_scale)));
    }
    m
}

fn has_object_transform(ns: &GerberNetState) -> bool {
    ns.object_mirror != GerberMirrorState::None
        || ns.object_rotation != 0.0
        || ns.object_scale != 1.0
}

struct TransformDrawAdapter<'a> {
    target: &'a mut dyn GerberDraw,
    xform: Matrix,
    uniform_scale: f64,
    flips_winding: bool,
    flip_polarity: bool,
    override_net: Option<GerberNet>,
}

impl<'a> TransformDrawAdapter<'a> {
    fn new(
        target: &'a mut dyn GerberDraw,
        xform: Matrix,
        flip_polarity: bool,
        override_net: Option<GerberNet>,
    ) -> Self {
        let uniform_scale = (xform.a * xform.a + xform.b * xform.b).sqrt();
        let flips_winding = (xform.a * xform.d - xform.b * xform.c) < 0.0;
        Self {
            target,
            xform,
            uniform_scale,
            flips_winding,
            flip_polarity,
            override_net,
        }
    }

    fn map_polarity(&self, p: GerberPolarity) -> GerberPolarity {
        if !self.flip_polarity {
            return p;
        }
        if p == GerberPolarity::Clear {
            GerberPolarity::Dark
        } else {
            GerberPolarity::Clear
        }
    }

    fn map_net<'b>(&'b self, net: &'b GerberNet) -> &'b GerberNet {
        self.override_net.as_ref().unwrap_or(net)
    }

    fn transform_arc_angles(&self, start_deg: f64, end_deg: f64) -> (f64, f64) {
        let sr = deg_to_rad(start_deg);
        let ux = sr.cos();
        let uy = sr.sin();
        let vx = ux * self.xform.a + uy * self.xform.c;
        let vy = ux * self.xform.b + uy * self.xform.d;
        let out_start = rad_to_deg(vy.atan2(vx));
        let sweep = end_deg - start_deg;
        let out_end = out_start + if self.flips_winding { -sweep } else { sweep };
        (out_start, out_end)
    }
}

impl GerberDraw for TransformDrawAdapter<'_> {
    fn fill_elements(
        &mut self,
        elements: &[GerberDrawElement],
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> GerberResult {
        let mut xformed = Vec::with_capacity(elements.len());
        for &el in elements {
            match el {
                GerberDrawElement::Line { start, end } => {
                    xformed.push(GerberDrawElement::Line {
                        start: transform_point(&self.xform, start),
                        end: transform_point(&self.xform, end),
                    });
                }
                GerberDrawElement::Arc {
                    center,
                    start_degrees,
                    end_degrees,
                    radius,
                } => {
                    let (s_deg, e_deg) = self.transform_arc_angles(start_degrees, end_degrees);
                    xformed.push(GerberDrawElement::Arc {
                        center: transform_point(&self.xform, center),
                        start_degrees: s_deg,
                        end_degrees: e_deg,
                        radius: radius * self.uniform_scale,
                    });
                }
            }
        }
        let pol = self.map_polarity(polarity);
        let mapped = self.map_net(net).clone();
        self.target.fill_elements(&xformed, pol, &mapped)
    }

    fn draw_analytic_circle(
        &mut self,
        center: Vec2d,
        radius: f64,
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> Option<GerberResult> {
        let pol = self.map_polarity(polarity);
        let mapped = self.map_net(net).clone();
        self.target.draw_analytic_circle(
            transform_point(&self.xform, center),
            radius * self.uniform_scale,
            pol,
            &mapped,
        )
    }

    fn draw_analytic_capsule(
        &mut self,
        p0: Vec2d,
        p1: Vec2d,
        radius: f64,
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> Option<GerberResult> {
        let pol = self.map_polarity(polarity);
        let mapped = self.map_net(net).clone();
        self.target.draw_analytic_capsule(
            transform_point(&self.xform, p0),
            transform_point(&self.xform, p1),
            radius * self.uniform_scale,
            pol,
            &mapped,
        )
    }

    fn draw_analytic_arc(
        &mut self,
        center: Vec2d,
        radius: f64,
        start_degrees: f64,
        end_degrees: f64,
        half_width: f64,
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> Option<GerberResult> {
        let (s_deg, e_deg) = self.transform_arc_angles(start_degrees, end_degrees);
        let pol = self.map_polarity(polarity);
        let mapped = self.map_net(net).clone();
        self.target.draw_analytic_arc(
            transform_point(&self.xform, center),
            radius * self.uniform_scale,
            s_deg,
            e_deg,
            half_width * self.uniform_scale,
            pol,
            &mapped,
        )
    }
}

struct BlockFrame {
    block: GerberAperture,
    prev_level_idx: usize,
    prev_net_state_idx: usize,
}

pub struct GerberFile {
    pub filename: String,
    pub layer_type: LayerType,
    pub aperture_matrix: Matrix,
    pub knockout_measure: bool,
    pub knockout_limit_min: Vec2d,
    pub knockout_limit_max: Vec2d,
    pub knockout_level_idx: Option<usize>,
    pub accuracy_decimal_places: i32,
    pub next_sr_group_id: i32,
    block_stack: Vec<BlockFrame>,
    pub stats: GerberStats,
    pub image: GerberImage,
    pub state: GerberState,
    pub reader: GerberReader,
    pub file_attributes: BTreeMap<String, String>,
    pub attributes: BTreeMap<String, String>,
    pub comments: Vec<String>,
    pub entities: Vec<GerberEntity>,
}

impl Default for GerberFile {
    fn default() -> Self {
        Self::new()
    }
}

impl GerberFile {
    pub fn new() -> Self {
        Self {
            filename: String::new(),
            layer_type: LayerType::UNKNOWN,
            aperture_matrix: Matrix::identity(),
            knockout_measure: false,
            knockout_limit_min: Vec2d::ZERO,
            knockout_limit_max: Vec2d::ZERO,
            knockout_level_idx: None,
            accuracy_decimal_places: 6,
            next_sr_group_id: 0,
            block_stack: Vec::new(),
            stats: GerberStats::default(),
            image: GerberImage::default(),
            state: GerberState::default(),
            reader: GerberReader::default(),
            file_attributes: BTreeMap::new(),
            attributes: BTreeMap::new(),
            comments: Vec::new(),
            entities: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.block_stack.clear();
        self.next_sr_group_id = 0;
        self.file_attributes.clear();
        self.attributes.clear();
        self.comments.clear();
        self.entities.clear();
        self.filename.clear();
        self.layer_type = LayerType::UNKNOWN;
        self.aperture_matrix = Matrix::identity();
        self.knockout_measure = false;
        self.knockout_level_idx = None;
        self.state = GerberState::default();
        self.image = GerberImage::default();
        self.stats = GerberStats::default();

        let lvl_idx = self.image.push_level();
        let ns_idx = self.image.push_net_state();
        self.state.level_idx = lvl_idx;
        self.state.net_state_idx = ns_idx;
        self.image.nets.push(GerberNet {
            level_idx: lvl_idx,
            net_state_idx: ns_idx,
            ..Default::default()
        });
    }

    pub fn parse_file(&mut self, path: &Path) -> GerberResult {
        self.reset();
        self.reader.open_file(path)?;
        self.do_parse()
    }

    pub fn parse_memory(&mut self, data: &[u8]) -> GerberResult {
        self.reset();
        self.reader.open_memory(data)?;
        self.do_parse()
    }

    pub fn parse_memory_named(&mut self, filename: &str, data: &[u8]) -> GerberResult {
        self.reset();
        self.reader.open_memory(data)?;
        self.reader.filename = filename.to_owned();
        self.do_parse()
    }

    fn do_parse(&mut self) -> GerberResult {
        self.filename = self.reader.filename.clone();
        if self.detect_excellon() {
            self.parse_drill_file()?;
        } else {
            self.parse_gerber_segment()?;
        }
        self.layer_type = self.classify();
        Ok(())
    }

    pub(crate) fn add_entity(&mut self) {
        self.entities.push(GerberEntity {
            line_number_begin: self.reader.line_number,
            line_number_end: self.reader.line_number,
            net_index: self.image.nets.len(),
            attributes: self.attributes.clone(),
        });
    }

    fn active_nets_mut(&mut self) -> &mut Vec<GerberNet> {
        if let Some(frame) = self.block_stack.last_mut() {
            &mut frame.block.block_nets
        } else {
            &mut self.image.nets
        }
    }

    fn push_net(&mut self, level_idx: usize, net_state_idx: usize) -> usize {
        let nets = self.active_nets_mut();
        let idx = nets.len();
        nets.push(GerberNet {
            level_idx,
            net_state_idx,
            ..Default::default()
        });
        idx
    }

    fn add_trailing_zeros_x(&self, length: usize, coordinate: &mut i64) {
        if self.image.format.omit_zeros == GerberOmitZeros::Trailing {
            let omitted = self.image.format.integral_part_x + self.image.format.decimal_part_x
                - length as i32;
            for _ in 0..omitted {
                if *coordinate > i64::MAX / 10 || *coordinate < i64::MIN / 10 {
                    break;
                }
                *coordinate *= 10;
            }
        }
    }

    fn add_trailing_zeros_y(&self, length: usize, coordinate: &mut i64) {
        if self.image.format.omit_zeros == GerberOmitZeros::Trailing {
            let omitted = self.image.format.integral_part_y + self.image.format.decimal_part_y
                - length as i32;
            for _ in 0..omitted {
                if *coordinate > i64::MAX / 10 || *coordinate < i64::MIN / 10 {
                    break;
                }
                *coordinate *= 10;
            }
        }
    }

    fn parse_g_code(&mut self) -> GerberResult {
        let (code, _) = self.reader.get_int()?;
        match code {
            0 => self.stats.g0 += 1,
            1 => {
                self.state.interpolation = GerberInterpolation::Linear;
                self.stats.g1 += 1;
            }
            2 => {
                self.state.interpolation = GerberInterpolation::ClockwiseCircular;
                self.stats.g2 += 1;
            }
            3 => {
                self.state.interpolation = GerberInterpolation::CounterclockwiseCircular;
                self.stats.g3 += 1;
            }
            4 => {
                self.stats.g4 += 1;
                let comment = self.reader.read_until(b'*')?;
                self.comments.push(comment);
            }
            36 => {
                self.state.previous_interpolation = self.state.interpolation;
                self.state.interpolation = GerberInterpolation::RegionStart;
                self.state.set_changed(true);
                self.stats.g36 += 1;
            }
            37 => {
                if !self.state.is_region_fill {
                    return Err(self.stats.record_error(
                        &self.reader,
                        GerberErrorCode::InvalidCode,
                        "G37 without active G36 region",
                    ));
                }
                self.state.interpolation = GerberInterpolation::RegionEnd;
                self.state.set_changed(true);
                self.stats.g37 += 1;
            }
            54 => {
                let c = self.reader.read_char()?;
                if c != b'D' {
                    return Err(self.stats.record_error(
                        &self.reader,
                        GerberErrorCode::UnexpectedCode,
                        format!("after G54, expected 'D', got {}", c as char),
                    ));
                }
                let (aperture_number, _) = self.reader.get_int()?;
                if !(MIN_APERTURE..=MAX_NUM_APERTURES).contains(&aperture_number) {
                    return Err(self.stats.record_error(
                        &self.reader,
                        GerberErrorCode::BadApertureNumber,
                        format!("D{} out of bounds", aperture_number),
                    ));
                }
                self.state.current_aperture = aperture_number;
                self.stats.g54 += 1;
            }
            55 => self.stats.g55 += 1,
            70 => {
                let idx = self.image.push_net_state();
                self.image.net_states[idx].unit = GerberUnit::Inch;
                self.state.net_state_idx = idx;
                self.stats.g70 += 1;
            }
            71 => {
                let idx = self.image.push_net_state();
                self.image.net_states[idx].unit = GerberUnit::Millimeter;
                self.state.net_state_idx = idx;
                self.stats.g71 += 1;
            }
            74 => {
                self.state.is_multi_quadrant = false;
                self.stats.g74 += 1;
            }
            75 => {
                self.state.is_multi_quadrant = true;
                self.stats.g75 += 1;
            }
            90 => {
                self.image.format.coordinate = GerberCoordinate::Absolute;
                self.stats.g90 += 1;
            }
            91 => {
                self.image.format.coordinate = GerberCoordinate::Incremental;
                self.stats.g91 += 1;
            }
            _ => {
                self.stats.record_error(
                    &self.reader,
                    GerberErrorCode::UnknownCode,
                    format!("Unknown code G{}", code),
                );
                self.stats.unknown_g_codes += 1;
            }
        }
        Ok(())
    }

    fn parse_d_code(&mut self) -> GerberResult {
        let (code, _) = self.reader.get_int()?;
        match code {
            1 => {
                self.state.aperture_state = GerberApertureState::On;
                self.state.set_changed(true);
                self.stats.d1 += 1;
            }
            2 => {
                self.state.aperture_state = GerberApertureState::Off;
                self.state.set_changed(true);
                self.stats.d2 += 1;
            }
            3 => {
                self.state.aperture_state = GerberApertureState::Flash;
                self.state.set_changed(true);
                self.stats.d3 += 1;
            }
            _ => {
                if (MIN_APERTURE..=MAX_NUM_APERTURES).contains(&code) {
                    self.state.current_aperture = code;
                } else {
                    self.stats.record_error(
                        &self.reader,
                        GerberErrorCode::BadApertureNumber,
                        format!("D{} out of bounds", code),
                    );
                    self.stats.d_code_errors += 1;
                }
            }
        }
        Ok(())
    }

    fn parse_m_code(&mut self) -> GerberResult<bool> {
        let (code, _) = self.reader.get_int()?;
        match code {
            0 => {
                self.stats.m0 += 1;
                Ok(true)
            }
            1 => {
                self.stats.m1 += 1;
                Ok(false)
            }
            2 => {
                self.stats.m2 += 1;
                Ok(true)
            }
            _ => {
                self.stats.record_error(
                    &self.reader,
                    GerberErrorCode::InvalidCode,
                    format!("Unknown M{}", code),
                );
                Ok(false)
            }
        }
    }

    fn update_knockout_measurements(&mut self) {
        if self.knockout_measure
            && let Some(idx) = self.knockout_level_idx
        {
            if let Some(lvl) = self.image.levels.get_mut(idx) {
                lvl.knockout.lower_left = self.knockout_limit_min;
                lvl.knockout.size = self.knockout_limit_max.subtract(self.knockout_limit_min);
            }
            self.knockout_measure = false;
            self.knockout_level_idx = None;
        }
    }

    fn parse_tf_code(&mut self) -> GerberResult {
        let c = self.reader.read_char()?;
        if c != b'.' {
            return Err(GerberErrorCode::InvalidFileAttributes);
        }
        let tf = self.reader.read_until(b'*')?;
        let tokens = tokenize(&tf, ",", TokenizeOption::RemoveEmpty);
        if tokens.len() < 2 {
            return Err(GerberErrorCode::InvalidFileAttributes);
        }
        let name = tokens[0].to_owned();
        let value = tokens[1..].join(",");
        self.file_attributes.insert(name, value);
        Ok(())
    }

    fn parse_aperture_definition(&mut self, unit_scale: f64) -> GerberResult<GerberAperture> {
        let c = self.reader.read_char()?;
        if c != b'D' {
            return Err(GerberErrorCode::UnexpectedInput);
        }
        let (aperture_id, _) = self.reader.get_int()?;
        let definition = self.reader.read_until(b'*')?;
        let tokens = tokenize(&definition, ",", TokenizeOption::RemoveEmpty);
        if tokens.is_empty() {
            return Err(GerberErrorCode::InvalidApertureDefinition);
        }

        let mut aperture = GerberAperture::default();
        if tokens[0].len() == 1 {
            aperture.aperture_type = match tokens[0].as_bytes()[0] {
                b'C' => GerberApertureType::Circle,
                b'R' => GerberApertureType::Rectangle,
                b'O' => GerberApertureType::Oval,
                b'P' => GerberApertureType::Polygon,
                _ => GerberApertureType::None,
            };
        }

        if aperture.aperture_type == GerberApertureType::None {
            aperture.aperture_type = GerberApertureType::Macro;
            let macro_idx = self
                .image
                .aperture_macros
                .iter()
                .position(|m| m.name == tokens[0])
                .ok_or(GerberErrorCode::UnknownApertureMacro)?;
            aperture.aperture_macro_idx = Some(macro_idx);
            aperture.macro_name = Some(self.image.aperture_macros[macro_idx].name.clone());
        }

        let mut parameter_index: usize = 0;
        for tok in &tokens[1..] {
            let params = tokenize(tok, "Xx", TokenizeOption::RemoveEmpty);
            for s in params {
                if parameter_index >= MAX_NUM_APERTURE_PARAMETERS {
                    return Err(GerberErrorCode::ExcessiveMacroParameters);
                }
                let trimmed = s.trim_matches([' ', '\t']);
                let value = double_from_str(trimmed)?;
                if aperture.parameters.len() <= parameter_index {
                    aperture.parameters.resize(parameter_index + 1, 0.0);
                }
                aperture.parameters[parameter_index] = value;
                parameter_index += 1;
            }
        }

        match aperture.aperture_type {
            GerberApertureType::Macro => {
                let macro_idx = aperture
                    .aperture_macro_idx
                    .ok_or(GerberErrorCode::UnknownApertureMacro)?;
                let m = &self.image.aperture_macros[macro_idx];
                aperture.execute_aperture_macro(m, unit_scale)?;
            }
            GerberApertureType::Circle => {
                if aperture.parameters.is_empty() {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                aperture.parameters[0] *= unit_scale;
                if aperture.parameters.len() > 1 {
                    aperture.parameters[1] *= unit_scale;
                }
            }
            GerberApertureType::Oval | GerberApertureType::Rectangle => {
                if aperture.parameters.len() < 2 {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                aperture.parameters[0] *= unit_scale;
                aperture.parameters[1] *= unit_scale;
                if aperture.parameters.len() > 2 {
                    aperture.parameters[2] *= unit_scale;
                }
            }
            GerberApertureType::Polygon => {
                if aperture.parameters.len() < 2 {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                if aperture.parameters[1] < 3.0 || aperture.parameters[1] > 12.0 {
                    return Err(GerberErrorCode::OutOfRange);
                }
                aperture.parameters[0] *= unit_scale;
                if aperture.parameters.len() > 3 {
                    aperture.parameters[3] *= unit_scale;
                }
            }
            _ => {}
        }

        aperture.aperture_number = aperture_id;
        Ok(aperture)
    }

    fn parse_rs274x(&mut self) -> GerberResult {
        loop {
            let unit_scale =
                if self.image.net_states[self.state.net_state_idx].unit == GerberUnit::Inch {
                    25.4
                } else {
                    1.0
                };

            let command = self.reader.read_short(2)?;

            match command {
                CMD_AM => {
                    let mut m = GerberApertureMacro::default();
                    m.parse(&mut self.reader)?;
                    self.image.aperture_macros.push(m);
                    return Ok(());
                }
                CMD_AD => {
                    let mut aperture = self.parse_aperture_definition(unit_scale)?;
                    let num = aperture.aperture_number;
                    if !(MIN_APERTURE..=MAX_NUM_APERTURES).contains(&num) {
                        return Err(self.stats.record_error(
                            &self.reader,
                            GerberErrorCode::BadApertureNumber,
                            format!("{} out of range", num),
                        ));
                    }
                    aperture.unit = self.image.net_states[self.state.net_state_idx].unit;
                    if self.image.apertures.contains_key(&num) {
                        self.stats.record_error(
                            &self.reader,
                            GerberErrorCode::DuplicateApertureNumber,
                            format!("aperture {} already defined, overwriting", num),
                        );
                    }
                    self.image.apertures.insert(num, aperture);
                    self.stats.add_new_d_list(num);
                }
                CMD_AS => {
                    let idx = self.image.push_net_state();
                    self.state.net_state_idx = idx;
                    let arg = self.reader.read_short(4)?;
                    match arg {
                        CMD_AXBY => {
                            self.image.net_states[idx].axis_select = GerberAxisSelect::None;
                        }
                        CMD_AYBX => {
                            self.image.net_states[idx].axis_select = GerberAxisSelect::SwapAB;
                        }
                        _ => {
                            return Err(self.stats.record_error(
                                &self.reader,
                                GerberErrorCode::InvalidAxisSelect,
                                "expected AXBY or AYBX",
                            ));
                        }
                    }
                }
                CMD_TO => {
                    let obj_attr = self.reader.read_until(b'*')?;
                    let tokens = tokenize(&obj_attr, ",", TokenizeOption::KeepEmpty);
                    if tokens.len() < 2 {
                        self.stats.record_error(
                            &self.reader,
                            GerberErrorCode::MalformedCommand,
                            format!("malformed TO: {}", obj_attr),
                        );
                    } else {
                        self.attributes
                            .insert(tokens[0].to_owned(), tokens[1..].join(","));
                    }
                }
                CMD_TD => {
                    let attr = self.reader.read_until(b'*')?;
                    if attr.is_empty() {
                        self.attributes.clear();
                    } else if self.attributes.remove(&attr).is_none() {
                        self.stats.record_error(
                            &self.reader,
                            GerberErrorCode::MissingAttribute,
                            format!("Can't find {}", attr),
                        );
                    }
                }
                CMD_FS => {
                    let c = self.reader.read_char()?;
                    self.image.format.omit_zeros = match c {
                        b'L' => GerberOmitZeros::Leading,
                        b'T' => GerberOmitZeros::Trailing,
                        b'D' => GerberOmitZeros::Explicit,
                        _ => {
                            return Err(self.stats.record_error(
                                &self.reader,
                                GerberErrorCode::InvalidOmitZeros,
                                "expected L, T, or D",
                            ));
                        }
                    };
                    let c = self.reader.read_char()?;
                    self.image.format.coordinate = match c {
                        b'A' => GerberCoordinate::Absolute,
                        b'I' => GerberCoordinate::Incremental,
                        _ => {
                            return Err(self.stats.record_error(
                                &self.reader,
                                GerberErrorCode::InvalidCoordinateSetting,
                                "expected A or I",
                            ));
                        }
                    };
                    let mut c = self.reader.read_char()?;
                    while c != b'*' {
                        match c {
                            b'N' => {
                                let d = self.reader.read_char()?;
                                if !d.is_ascii_digit() {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.sequence_number_limit = (d - b'0') as i32;
                            }
                            b'G' => {
                                let d = self.reader.read_char()?;
                                if !d.is_ascii_digit() {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.general_function_limit = (d - b'0') as i32;
                            }
                            b'D' => {
                                let d = self.reader.read_char()?;
                                if !d.is_ascii_digit() {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.plot_function_limit = (d - b'0') as i32;
                            }
                            b'M' => {
                                let d = self.reader.read_char()?;
                                if !d.is_ascii_digit() {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.misc_function_limit = (d - b'0') as i32;
                            }
                            b'X' => {
                                let d1 = self.reader.read_char()?;
                                if !(b'0'..=b'6').contains(&d1) {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.integral_part_x = (d1 - b'0') as i32;
                                let d2 = self.reader.read_char()?;
                                if !(b'0'..=b'6').contains(&d2) {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.decimal_part_x = (d2 - b'0') as i32;
                            }
                            b'Y' => {
                                let d1 = self.reader.read_char()?;
                                if !(b'0'..=b'6').contains(&d1) {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.integral_part_y = (d1 - b'0') as i32;
                                let d2 = self.reader.read_char()?;
                                if !(b'0'..=b'6').contains(&d2) {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                self.image.format.decimal_part_y = (d2 - b'0') as i32;
                            }
                            _ => {
                                return Err(GerberErrorCode::InvalidFormatSpecification);
                            }
                        }
                        c = self.reader.read_char()?;
                    }
                    self.reader.rewind(1);
                }
                CMD_MI => {
                    let idx = self.image.push_net_state();
                    self.state.net_state_idx = idx;
                    let mut c = self.reader.read_char()?;
                    let mut flip_a = false;
                    let mut flip_b = false;
                    while c != b'*' {
                        match c {
                            b'A' => match self.reader.read_char()? {
                                b'1' => flip_a = true,
                                b'0' => flip_a = false,
                                _ => return Err(GerberErrorCode::InvalidMirrorState),
                            },
                            b'B' => match self.reader.read_char()? {
                                b'1' => flip_b = true,
                                b'0' => flip_b = false,
                                _ => return Err(GerberErrorCode::InvalidMirrorState),
                            },
                            _ => return Err(GerberErrorCode::InvalidAxis),
                        }
                        c = self.reader.read_char()?;
                    }
                    self.image.net_states[idx].mirror_state = match (flip_a, flip_b) {
                        (true, true) => GerberMirrorState::FlipAB,
                        (true, false) => GerberMirrorState::FlipA,
                        (false, true) => GerberMirrorState::FlipB,
                        (false, false) => GerberMirrorState::None,
                    };
                    self.reader.rewind(1);
                }
                CMD_MO => {
                    let rs = self.reader.read_short(2)?;
                    let unit = match rs {
                        CMD_IN_UNIT => GerberUnit::Inch,
                        CMD_MM_UNIT => GerberUnit::Millimeter,
                        _ => return Err(GerberErrorCode::InvalidMode),
                    };
                    let idx = self.image.push_net_state();
                    self.image.net_states[idx].unit = unit;
                    self.state.net_state_idx = idx;
                }
                CMD_OF => {
                    let idx = self.image.push_net_state();
                    self.state.net_state_idx = idx;
                    let mut c = self.reader.read_char()?;
                    while c != b'*' {
                        let (offset, _) = self.reader.get_double()?;
                        let offset = offset * unit_scale;
                        match c {
                            b'A' => self.image.net_states[idx].offset.x = offset,
                            b'B' => self.image.net_states[idx].offset.y = offset,
                            _ => return Err(GerberErrorCode::InvalidOffset),
                        }
                        c = self.reader.read_char()?;
                    }
                    self.reader.rewind(1);
                }
                CMD_IF => {
                    return Err(GerberErrorCode::NotSupported);
                }
                CMD_SF => {
                    let idx = self.image.push_net_state();
                    self.state.net_state_idx = idx;
                    let mut c = self.reader.read_char()?;
                    while c != b'*' {
                        let (sc, _) = self.reader.get_double()?;
                        match c {
                            b'A' => self.image.net_states[idx].scale.x = sc,
                            b'B' => self.image.net_states[idx].scale.y = sc,
                            _ => return Err(GerberErrorCode::InvalidAxis),
                        }
                        c = self.reader.read_char()?;
                    }
                    self.reader.rewind(1);
                }
                CMD_IO => {
                    let mut c = self.reader.read_char()?;
                    while c != b'*' {
                        let (offset, _) = self.reader.get_double()?;
                        let offset = offset * unit_scale;
                        match c {
                            b'A' => self.image.info.offset_a = offset,
                            b'B' => self.image.info.offset_b = offset,
                            _ => return Err(GerberErrorCode::InvalidAxis),
                        }
                        c = self.reader.read_char()?;
                    }
                    self.reader.rewind(1);
                }
                CMD_IJ => {
                    let mut c = self.reader.read_char()?;
                    self.image.info.justify_a = GerberImageJustify::LowerLeft;
                    self.image.info.justify_b = GerberImageJustify::LowerLeft;
                    self.image.info.image_justify_offset_a = 0.0;
                    self.image.info.image_justify_offset_b = 0.0;
                    while c != b'*' {
                        match c {
                            b'A' => match self.reader.read_char()? {
                                b'C' => self.image.info.justify_a = GerberImageJustify::Centre,
                                b'L' => self.image.info.justify_a = GerberImageJustify::LowerLeft,
                                _ => {
                                    self.reader.rewind(1);
                                    let (off, _) = self.reader.get_double()?;
                                    self.image.info.image_justify_offset_a = off * unit_scale;
                                }
                            },
                            b'B' => match self.reader.read_char()? {
                                b'C' => self.image.info.justify_b = GerberImageJustify::Centre,
                                b'L' => self.image.info.justify_b = GerberImageJustify::LowerLeft,
                                _ => {
                                    self.reader.rewind(1);
                                    let (off, _) = self.reader.get_double()?;
                                    self.image.info.image_justify_offset_b = off * unit_scale;
                                }
                            },
                            _ => return Err(GerberErrorCode::InvalidAxis),
                        }
                        c = self.reader.read_char()?;
                    }
                    self.reader.rewind(1);
                }
                CMD_IN => {
                    self.image.info.image_name = self.reader.read_until(b'*')?;
                }
                CMD_IP => {
                    let cmd = self.reader.read_short(3)?;
                    self.image.info.polarity = match cmd {
                        CMD_POS => GerberPolarity::Positive,
                        CMD_NEG => GerberPolarity::Negative,
                        _ => return Err(GerberErrorCode::InvalidPolarity),
                    };
                }
                CMD_IR => {
                    let (rot, _) = self.reader.get_int()?;
                    if rot % 90 == 0 {
                        self.image.info.image_rotation = rot as f64;
                    } else {
                        return Err(GerberErrorCode::InvalidRotation);
                    }
                }
                CMD_PF => {
                    self.image.info.plotter_film = self.reader.read_until(b'*')?;
                }
                CMD_AB => {
                    let c = self.reader.peek()?;
                    if c == b'*' {
                        let frame = self.block_stack.pop().ok_or(GerberErrorCode::InvalidCode)?;
                        let num = frame.block.aperture_number;
                        if self.image.apertures.contains_key(&num) {
                            self.stats.record_error(
                                &self.reader,
                                GerberErrorCode::DuplicateApertureNumber,
                                format!("aperture {} already defined, overwriting", num),
                            );
                        }
                        self.image.apertures.insert(num, frame.block);
                        self.stats.add_new_d_list(num);
                        self.state.level_idx = frame.prev_level_idx;
                        self.state.net_state_idx = frame.prev_net_state_idx;
                    } else if c == b'D' {
                        const MAX_BLOCK_DEPTH: usize = 16;
                        if self.block_stack.len() >= MAX_BLOCK_DEPTH {
                            return Err(GerberErrorCode::OutOfRange);
                        }
                        self.reader.skip(1);
                        let (num, _) = self.reader.get_int()?;
                        if !(MIN_APERTURE..=MAX_NUM_APERTURES).contains(&num) {
                            return Err(GerberErrorCode::BadApertureNumber);
                        }
                        let block = GerberAperture {
                            aperture_type: GerberApertureType::Block,
                            aperture_number: num,
                            unit: self.image.net_states[self.state.net_state_idx].unit,
                            ..Default::default()
                        };
                        self.block_stack.push(BlockFrame {
                            block,
                            prev_level_idx: self.state.level_idx,
                            prev_net_state_idx: self.state.net_state_idx,
                        });
                        let lvl_idx = self.image.push_level();
                        {
                            let lvl = &mut self.image.levels[lvl_idx];
                            lvl.polarity = GerberPolarity::Dark;
                            lvl.step_and_repeat.pos = Vec2d::new(1.0, 1.0);
                            lvl.step_and_repeat.distance = Vec2d::ZERO;
                            lvl.sr_group_id = 0;
                        }
                        self.state.level_idx = lvl_idx;
                        let ns_idx = self.image.push_net_state();
                        {
                            let ns = &mut self.image.net_states[ns_idx];
                            ns.object_mirror = GerberMirrorState::None;
                            ns.object_rotation = 0.0;
                            ns.object_scale = 1.0;
                        }
                        self.state.net_state_idx = ns_idx;
                    } else {
                        return Err(GerberErrorCode::MalformedCommand);
                    }
                }
                CMD_LM => {
                    let mode = self.reader.read_until(b'*')?;
                    let idx = self.image.push_net_state();
                    self.state.net_state_idx = idx;
                    self.image.net_states[idx].object_mirror = match mode.as_str() {
                        "N" => GerberMirrorState::None,
                        "X" => GerberMirrorState::FlipA,
                        "Y" => GerberMirrorState::FlipB,
                        "XY" | "YX" => GerberMirrorState::FlipAB,
                        _ => return Err(GerberErrorCode::MalformedCommand),
                    };
                }
                CMD_LR => {
                    let (angle, _) = self.reader.get_double()?;
                    let idx = self.image.push_net_state();
                    self.state.net_state_idx = idx;
                    self.image.net_states[idx].object_rotation = angle;
                }
                CMD_LS => {
                    let (sc, _) = self.reader.get_double()?;
                    if sc <= 0.0 {
                        return Err(GerberErrorCode::OutOfRange);
                    }
                    let idx = self.image.push_net_state();
                    self.state.net_state_idx = idx;
                    self.image.net_states[idx].object_scale = sc;
                }
                CMD_LN => {
                    let name = self.reader.read_until(b'*')?;
                    let idx = self.image.push_level();
                    self.image.levels[idx].name = name;
                    self.state.level_idx = idx;
                    self.reader.rewind(1);
                }
                CMD_LP => {
                    let pol = match self.reader.read_char()? {
                        b'D' => GerberPolarity::Dark,
                        b'C' => GerberPolarity::Clear,
                        _ => return Err(GerberErrorCode::InvalidLevelPolarity),
                    };
                    let idx = self.image.push_level();
                    self.image.levels[idx].polarity = pol;
                    self.state.level_idx = idx;
                }
                CMD_KO => {
                    let idx = self.image.push_level();
                    self.state.level_idx = idx;
                    self.update_knockout_measurements();
                    self.knockout_measure = false;

                    let c = self.reader.read_char()?;
                    match c {
                        b'*' => {
                            self.image.levels[idx].knockout.knockout_type =
                                GerberKnockoutType::NoKnockout;
                            self.reader.rewind(1);
                        }
                        b'C' => self.image.levels[idx].knockout.polarity = GerberPolarity::Clear,
                        b'D' => self.image.levels[idx].knockout.polarity = GerberPolarity::Dark,
                        _ => return Err(GerberErrorCode::InvalidKnockoutPolarity),
                    }
                    {
                        let ko = &mut self.image.levels[idx].knockout;
                        ko.lower_left = Vec2d::ZERO;
                        ko.size = Vec2d::ZERO;
                        ko.border = 0.0;
                        ko.first_instance = true;
                    }

                    let mut c = self.reader.read_char()?;
                    while c != b'*' {
                        let (d, _) = self.reader.get_double()?;
                        let d = d * unit_scale;
                        match c {
                            b'X' => {
                                self.image.levels[idx].knockout.knockout_type =
                                    GerberKnockoutType::FixedKnockout;
                                self.image.levels[idx].knockout.lower_left.x = d;
                            }
                            b'Y' => {
                                self.image.levels[idx].knockout.knockout_type =
                                    GerberKnockoutType::FixedKnockout;
                                self.image.levels[idx].knockout.lower_left.y = d;
                            }
                            b'I' => {
                                self.image.levels[idx].knockout.knockout_type =
                                    GerberKnockoutType::FixedKnockout;
                                self.image.levels[idx].knockout.size.x = d;
                            }
                            b'J' => {
                                self.image.levels[idx].knockout.knockout_type =
                                    GerberKnockoutType::FixedKnockout;
                                self.image.levels[idx].knockout.size.y = d;
                            }
                            b'K' => {
                                self.image.levels[idx].knockout.knockout_type =
                                    GerberKnockoutType::Border;
                                self.image.levels[idx].knockout.border = d;
                                self.knockout_measure = true;
                                self.knockout_limit_min = Vec2d::new(f64::MAX, f64::MAX);
                                self.knockout_limit_max = Vec2d::new(-f64::MAX, -f64::MAX);
                                self.knockout_level_idx = Some(idx);
                            }
                            _ => return Err(GerberErrorCode::InvalidKnockoutVariable),
                        }
                        c = self.reader.read_char()?;
                    }
                    self.reader.rewind(1);
                }
                CMD_SR => {
                    let idx = self.image.push_level();
                    self.state.level_idx = idx;
                    {
                        let lvl = &mut self.image.levels[idx];
                        lvl.step_and_repeat.pos = Vec2d::new(1.0, 1.0);
                        lvl.step_and_repeat.distance = Vec2d::ZERO;
                        lvl.sr_group_id = 0;
                    }
                    let mut c = self.reader.read_char()?;
                    while c != b'*' {
                        match c {
                            b'X' => {
                                let (mut i, _) = self.reader.get_int()?;
                                if i < 0 {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                if i == 0 {
                                    i = 1;
                                }
                                self.image.levels[idx].step_and_repeat.pos.x = i as f64;
                            }
                            b'Y' => {
                                let (mut i, _) = self.reader.get_int()?;
                                if i < 0 {
                                    return Err(GerberErrorCode::OutOfRange);
                                }
                                if i == 0 {
                                    i = 1;
                                }
                                self.image.levels[idx].step_and_repeat.pos.y = i as f64;
                            }
                            b'I' => {
                                let (d, _) = self.reader.get_double()?;
                                self.image.levels[idx].step_and_repeat.distance.x = d * unit_scale;
                            }
                            b'J' => {
                                let (d, _) = self.reader.get_double()?;
                                self.image.levels[idx].step_and_repeat.distance.y = d * unit_scale;
                            }
                            _ => return Err(GerberErrorCode::InvalidStepAndRepeat),
                        }
                        c = self.reader.read_char()?;
                    }
                    if self.image.levels[idx].step_and_repeat.pos.x > 1.0
                        || self.image.levels[idx].step_and_repeat.pos.y > 1.0
                    {
                        self.next_sr_group_id += 1;
                        self.image.levels[idx].sr_group_id = self.next_sr_group_id;
                    }
                    self.reader.rewind(1);
                }
                CMD_TF => {
                    self.parse_tf_code()?;
                }
                CMD_TA => {
                    let _field = self.reader.read_until(b'*')?;
                }
                _ => {
                    return Err(GerberErrorCode::UnknownCommand);
                }
            }

            self.reader.skip_until(b'*')?;
            if self.reader.eof() {
                return Err(GerberErrorCode::UnterminatedCommand);
            }
            self.reader.skip(1);

            let c = self.reader.peek()?;
            if c == b'%' {
                self.reader.skip(1);
                return Ok(());
            }
        }
    }

    pub(crate) fn update_image_bounds(
        &mut self,
        bounds: &Rect,
        repeat_offset_x: f64,
        repeat_offset_y: f64,
    ) {
        if !bounds.is_normalized() {
            return;
        }
        let target = if let Some(frame) = self.block_stack.last_mut() {
            &mut frame.block.block_bounds
        } else {
            &mut self.image.info.extent
        };

        let minx = bounds.min_pos.x.min(bounds.min_pos.x + repeat_offset_x);
        let maxx = bounds.max_pos.x.max(bounds.max_pos.x + repeat_offset_x);
        let miny = bounds.min_pos.y.min(bounds.min_pos.y + repeat_offset_y);
        let maxy = bounds.max_pos.y.max(bounds.max_pos.y + repeat_offset_y);

        if minx < target.min_pos.x {
            target.min_pos.x = minx;
        }
        if maxx > target.max_pos.x {
            target.max_pos.x = maxx;
        }
        if miny < target.min_pos.y {
            target.min_pos.y = miny;
        }
        if maxy > target.max_pos.y {
            target.max_pos.y = maxy;
        }
    }

    fn update_net_bounds_rect(&self, bounds: &mut Rect, x: f64, y: f64, w: f64, h: f64) {
        update_bounds_point(bounds, &self.aperture_matrix, Vec2d::new(x - w, y - h));
        update_bounds_point(bounds, &self.aperture_matrix, Vec2d::new(x + w, y + h));
    }

    fn get_aperture_points(
        &self,
        m: &GerberMacroParameters,
        net_end: Vec2d,
        points: &mut Vec<Vec2d>,
    ) -> GerberResult {
        match m.aperture_type {
            GerberApertureType::MacroCircle => {
                let rotation = m.parameters.get(CIRCLE_ROTATION).copied().unwrap_or(0.0);
                let center = Vec2d::new(m.parameters[CIRCLE_CENTRE_X], m.parameters[CIRCLE_CENTRE_Y]);
                let apm = Matrix::multiply(&self.aperture_matrix, &Matrix::rotate(rotation));
                let apm = Matrix::multiply(&apm, &Matrix::translate(net_end));
                let center = center.transform(&apm);
                let radius = m.parameters[CIRCLE_DIAMETER] * 0.5;
                points.clear();
                points.push(Vec2d::new(center.x - radius, center.y + radius));
                points.push(Vec2d::new(center.x + radius, center.y + radius));
                points.push(Vec2d::new(center.x - radius, center.y - radius));
                points.push(Vec2d::new(center.x + radius, center.y - radius));
            }
            GerberApertureType::MacroMoire => {
                if m.parameters.len() < MOIRE_NUM_PARAMETERS {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let crosshair_length = m.parameters[MOIRE_CROSSHAIR_LENGTH];
                let crosshair_thickness = m.parameters[MOIRE_CROSSHAIR_LINE_WIDTH];
                let outside_diameter = m.parameters[MOIRE_OUTSIDE_DIAMETER];
                let rotation = m.parameters[MOIRE_ROTATION];
                let offset = Vec2d::new(m.parameters[MOIRE_CENTRE_X], m.parameters[MOIRE_CENTRE_Y]);
                let apm = Matrix::multiply(&self.aperture_matrix, &Matrix::rotate(rotation));
                let apm = Matrix::multiply(&apm, &Matrix::translate(net_end));
                let center = offset.transform(&apm);
                let radius = (crosshair_length * 0.5)
                    .hypot(crosshair_thickness * 0.5)
                    .max(outside_diameter * 0.5);
                points.clear();
                points.push(Vec2d::new(center.x - radius, center.y + radius));
                points.push(Vec2d::new(center.x + radius, center.y + radius));
                points.push(Vec2d::new(center.x - radius, center.y - radius));
                points.push(Vec2d::new(center.x + radius, center.y - radius));
            }
            GerberApertureType::MacroThermal => {
                if m.parameters.len() < THERMAL_NUM_PARAMETERS {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let radius = m.parameters[THERMAL_OUTSIDE_DIAMETER] * 0.5;
                let rotation = m.parameters[THERMAL_ROTATION];
                let offset =
                    Vec2d::new(m.parameters[THERMAL_CENTRE_X], m.parameters[THERMAL_CENTRE_Y]);
                let apm = Matrix::multiply(&self.aperture_matrix, &Matrix::rotate(rotation));
                let apm = Matrix::multiply(&apm, &Matrix::translate(net_end));
                let center = offset.transform(&apm);
                points.clear();
                points.push(Vec2d::new(center.x - radius, center.y + radius));
                points.push(Vec2d::new(center.x + radius, center.y + radius));
                points.push(Vec2d::new(center.x - radius, center.y - radius));
                points.push(Vec2d::new(center.x + radius, center.y - radius));
            }
            GerberApertureType::MacroPolygon => {
                if m.parameters.len() < POLYGON_NUM_PARAMETERS {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let raw_sides = m.parameters[POLYGON_NUMBER_OF_SIDES];
                if !raw_sides.is_finite() || !(3.0..=12.0).contains(&raw_sides) {
                    return Err(GerberErrorCode::OutOfRange);
                }
                let num_sides = raw_sides as usize;
                let diameter = m.parameters[POLYGON_DIAMETER];
                let rotation = m.parameters[POLYGON_ROTATION];
                let offset =
                    Vec2d::new(m.parameters[POLYGON_CENTRE_X], m.parameters[POLYGON_CENTRE_Y]);
                let apm = Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net_end));
                points.clear();
                for i in 0..num_sides {
                    let angle = (i as f64) * PI * 2.0 / (num_sides as f64);
                    let x = angle.cos() * diameter * 0.5 + offset.x;
                    let y = angle.sin() * diameter * 0.5 + offset.y;
                    points.push(Vec2d::new(x, y).transform(&apm));
                }
            }
            GerberApertureType::MacroOutline => {
                if m.parameters.len() < OUTLINE_NUM_PARAMETERS {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let raw_points = m.parameters[OUTLINE_NUMBER_OF_POINTS];
                if !raw_points.is_finite() || raw_points < 1.0 {
                    return Err(GerberErrorCode::BadOutlinePointsData);
                }
                let num_points = raw_points as usize;
                if num_points * 2 + OUTLINE_ROTATION >= m.parameters.len() {
                    return Err(GerberErrorCode::BadOutlinePointsData);
                }
                let rotation = m.parameters[num_points * 2 + OUTLINE_ROTATION];
                let apm = Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net_end));
                points.clear();
                for p in 0..=num_points {
                    let x = m.parameters[p * 2 + OUTLINE_FIRST_X];
                    let y = m.parameters[p * 2 + OUTLINE_FIRST_Y];
                    points.push(Vec2d::new(x, y).transform(&apm));
                }
            }
            GerberApertureType::MacroLine20 => {
                if m.parameters.len() < LINE_20_NUM_PARAMETERS {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let start = Vec2d::new(m.parameters[LINE_20_START_X], m.parameters[LINE_20_START_Y]);
                let end = Vec2d::new(m.parameters[LINE_20_END_X], m.parameters[LINE_20_END_Y]);
                let half_width = m.parameters[LINE_20_LINE_WIDTH] * 0.5;
                points.clear();
                if half_width != 0.0 {
                    let dir = end.subtract(start);
                    let len = dir.length();
                    let perp = if len > 0.0 {
                        Vec2d::new(-dir.y / len * half_width, dir.x / len * half_width)
                    } else {
                        Vec2d::new(0.0, half_width)
                    };
                    let rotation = m.parameters[LINE_20_ROTATION];
                    let apm =
                        Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net_end));
                    points.push(Vec2d::new(start.x - perp.x, start.y - perp.y).transform(&apm));
                    points.push(Vec2d::new(end.x - perp.x, end.y - perp.y).transform(&apm));
                    points.push(Vec2d::new(end.x + perp.x, end.y + perp.y).transform(&apm));
                    points.push(Vec2d::new(start.x + perp.x, start.y + perp.y).transform(&apm));
                }
            }
            GerberApertureType::MacroLine21 => {
                if m.parameters.len() < LINE_21_NUM_PARAMETERS {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let rotation = m.parameters[LINE_21_ROTATION];
                let width = m.parameters[LINE_21_LINE_WIDTH] * 0.5;
                let height = m.parameters[LINE_21_LINE_HEIGHT] * 0.5;
                points.clear();
                if width != 0.0 && height != 0.0 {
                    let offset =
                        Vec2d::new(m.parameters[LINE_21_CENTRE_X], m.parameters[LINE_21_CENTRE_Y]);
                    let apm =
                        Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net_end));
                    points.push(Vec2d::new(offset.x - width, offset.y - height).transform(&apm));
                    points.push(Vec2d::new(offset.x + width, offset.y - height).transform(&apm));
                    points.push(Vec2d::new(offset.x + width, offset.y + height).transform(&apm));
                    points.push(Vec2d::new(offset.x - width, offset.y + height).transform(&apm));
                }
            }
            GerberApertureType::MacroLine22 => {
                if m.parameters.len() < LINE_22_NUM_PARAMETERS {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let rotation = m.parameters[LINE_22_ROTATION];
                let width = m.parameters[LINE_22_LINE_WIDTH];
                let height = m.parameters[LINE_22_LINE_HEIGHT];
                points.clear();
                if width != 0.0 && height != 0.0 {
                    let offset = Vec2d::new(
                        m.parameters[LINE_22_LOWER_LEFT_X],
                        m.parameters[LINE_22_LOWER_LEFT_Y],
                    );
                    let apm =
                        Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net_end));
                    points.push(Vec2d::new(offset.x, offset.y).transform(&apm));
                    points.push(Vec2d::new(offset.x + width, offset.y).transform(&apm));
                    points.push(Vec2d::new(offset.x + width, offset.y + height).transform(&apm));
                    points.push(Vec2d::new(offset.x, offset.y + height).transform(&apm));
                }
            }
            _ => return Err(GerberErrorCode::InvalidApertureType),
        }
        Ok(())
    }

    fn parse_gerber_segment(&mut self) -> GerberResult {
        let whole_box = Rect::INVERTED_SENTINEL;
        let mut bounding_box = whole_box;
        let mut region_points: i32 = 0;
        let mut done = false;
        let mut entity_id: i32 = 0;

        let round_to = |d: f64, n: i32| -> f64 {
            let m = 10_f64.powi(n);
            (d * m).round() / m
        };

        while !self.reader.eof() && !done {
            let unit_scale =
                if self.image.net_states[self.state.net_state_idx].unit == GerberUnit::Millimeter {
                    1.0
                } else {
                    1.0 / 25.4
                };

            let c = match self.reader.read_char() {
                Ok(ch) => ch,
                Err(GerberErrorCode::EndOfFile) => break,
                Err(e) => return Err(e),
            };

            match c {
                b'G' => self.parse_g_code()?,
                b'D' => self.parse_d_code()?,
                b'M' => {
                    done = self.parse_m_code()?;
                }
                b'X' => {
                    self.stats.x_count += 1;
                    let (mut coord, len) = self.reader.get_int64()?;
                    self.add_trailing_zeros_x(len, &mut coord);
                    if self.image.format.coordinate == GerberCoordinate::Incremental {
                        self.state.current_x = self.state.current_x.wrapping_add(coord);
                    } else {
                        self.state.current_x = coord;
                    }
                    self.state.set_changed(true);
                }
                b'Y' => {
                    self.stats.y_count += 1;
                    let (mut coord, len) = self.reader.get_int64()?;
                    self.add_trailing_zeros_y(len, &mut coord);
                    if self.image.format.coordinate == GerberCoordinate::Incremental {
                        self.state.current_y = self.state.current_y.wrapping_add(coord);
                    } else {
                        self.state.current_y = coord;
                    }
                    self.state.set_changed(true);
                }
                b'I' => {
                    self.stats.i_count += 1;
                    let (mut coord, len) = self.reader.get_int64()?;
                    self.add_trailing_zeros_x(len, &mut coord);
                    self.state.center_x = coord;
                    self.state.set_changed(true);
                }
                b'J' => {
                    self.stats.j_count += 1;
                    let (mut coord, len) = self.reader.get_int64()?;
                    self.add_trailing_zeros_y(len, &mut coord);
                    self.state.center_y = coord;
                    self.state.set_changed(true);
                }
                b'%' => {
                    self.parse_rs274x()?;
                }
                b'*' => {
                    self.stats.star_count += 1;
                    if !self.state.changed_state {
                        continue;
                    }
                    self.state.set_changed(false);

                    if self.state.aperture_state == GerberApertureState::Off
                        && !self.state.is_region_fill
                        && self.state.interpolation != GerberInterpolation::RegionStart
                    {
                        self.state.previous_x = self.state.current_x;
                        self.state.previous_y = self.state.current_y;
                        continue;
                    }

                    let current_entity_id = entity_id;

                    if self.block_stack.is_empty() {
                        if self.state.is_region_fill {
                            if self.state.interpolation == GerberInterpolation::RegionEnd {
                                if self.entities.is_empty() {
                                    self.add_entity();
                                }
                                if let Some(last) = self.entities.last_mut() {
                                    last.line_number_end = self.reader.line_number;
                                }
                                entity_id += 1;
                            }
                        } else {
                            match self.state.aperture_state {
                                GerberApertureState::Off | GerberApertureState::On => {
                                    match self.state.interpolation {
                                        GerberInterpolation::Linear
                                        | GerberInterpolation::ClockwiseCircular
                                        | GerberInterpolation::CounterclockwiseCircular => {
                                            self.add_entity();
                                            entity_id += 1;
                                        }
                                        GerberInterpolation::RegionStart => {
                                            self.add_entity();
                                        }
                                        GerberInterpolation::RegionEnd => {}
                                    }
                                }
                                GerberApertureState::Flash => {
                                    self.add_entity();
                                    entity_id += 1;
                                }
                            }
                        }
                    }

                    let lvl_idx = self.state.level_idx;
                    let ns_idx = self.state.net_state_idx;
                    let mut net_idx = self.push_net(lvl_idx, ns_idx);

                    let scale_x = 10_f64.powi(self.image.format.decimal_part_x) * unit_scale;
                    let scale_y = 10_f64.powi(self.image.format.decimal_part_y) * unit_scale;
                    let acc = self.accuracy_decimal_places;

                    let start = Vec2d::new(
                        round_to(self.state.previous_x as f64 / scale_x, acc),
                        round_to(self.state.previous_y as f64 / scale_y, acc),
                    );
                    let end = Vec2d::new(
                        round_to(self.state.current_x as f64 / scale_x, acc),
                        round_to(self.state.current_y as f64 / scale_y, acc),
                    );
                    let center = Vec2d::new(
                        round_to(self.state.center_x as f64 / scale_x, acc),
                        round_to(self.state.center_y as f64 / scale_y, acc),
                    );

                    {
                        let net = &mut self.active_nets_mut()[net_idx];
                        net.entity_id = current_entity_id;
                        net.start = start;
                        net.end = end;
                    }

                    if !self.state.is_region_fill {
                        bounding_box = whole_box;
                    }

                    match self.state.interpolation {
                        GerberInterpolation::ClockwiseCircular
                        | GerberInterpolation::CounterclockwiseCircular => {
                            if self.state.aperture_state == GerberApertureState::On
                                && (self.state.center_x != 0 || self.state.center_y != 0)
                            {
                                let cw = self.state.interpolation
                                    == GerberInterpolation::ClockwiseCircular;
                                let mq = self.state.is_multi_quadrant;
                                let net = &mut self.active_nets_mut()[net_idx];
                                calculate_arc(net, mq, cw, center)?;
                            }
                        }
                        GerberInterpolation::RegionStart => {
                            self.state.aperture_state = GerberApertureState::On;
                            self.state.region_start_idx = Some(net_idx);
                            self.state.is_region_fill = true;
                            region_points = 0;
                            bounding_box = whole_box;
                        }
                        GerberInterpolation::RegionEnd => {
                            let start_idx = match self.state.region_start_idx {
                                Some(i) if self.state.is_region_fill => i,
                                _ => return Err(GerberErrorCode::InvalidCode),
                            };
                            {
                                let rnet = &mut self.active_nets_mut()[start_idx];
                                rnet.bounding_box = bounding_box;
                                rnet.num_region_points = region_points;
                            }
                            self.state.region_start_idx = None;
                            self.state.is_region_fill = false;
                            region_points = 0;
                            self.update_image_bounds(&bounding_box, 0.0, 0.0);
                            bounding_box = whole_box;
                        }
                        GerberInterpolation::Linear => {
                            if self.state.is_region_fill {
                                update_bounds_point(&mut bounding_box, &Matrix::identity(), end);
                            }
                        }
                    }

                    if self.state.is_region_fill
                        && let Some(start_idx) = self.state.region_start_idx
                    {
                        if self.state.aperture_state == GerberApertureState::Off
                            && self.state.interpolation != GerberInterpolation::RegionStart
                            && region_points > 0
                        {
                            {
                                let nets = self.active_nets_mut();
                                nets[net_idx].interpolation_method =
                                    GerberInterpolation::RegionEnd;
                                nets[start_idx].num_region_points = region_points;
                                nets[start_idx].bounding_box = bounding_box;
                            }
                            let new_start_idx = self.push_net(lvl_idx, ns_idx);
                            {
                                let nets = self.active_nets_mut();
                                nets[new_start_idx].entity_id = current_entity_id;
                                nets[new_start_idx].interpolation_method =
                                    GerberInterpolation::RegionStart;
                            }
                            self.state.region_start_idx = Some(new_start_idx);
                            region_points = 0;

                            net_idx = self.push_net(lvl_idx, ns_idx);
                            {
                                let nets = self.active_nets_mut();
                                nets[net_idx].entity_id = current_entity_id;
                                nets[net_idx].start = start;
                                nets[net_idx].end = end;
                            }
                        } else if self.state.interpolation != GerberInterpolation::RegionStart {
                            region_points += 1;
                        }
                    }

                    let mut interp = self.state.interpolation;
                    if matches!(
                        interp,
                        GerberInterpolation::ClockwiseCircular
                            | GerberInterpolation::CounterclockwiseCircular
                    ) && self.state.center_x == 0
                        && self.state.center_y == 0
                    {
                        interp = GerberInterpolation::Linear;
                    }

                    if matches!(
                        self.state.interpolation,
                        GerberInterpolation::RegionStart | GerberInterpolation::RegionEnd
                    ) {
                        self.state.interpolation = self.state.previous_interpolation;
                    }

                    self.state.center_x = 0;
                    self.state.center_y = 0;

                    let final_lvl_idx = self.state.level_idx;
                    let final_ap = self.state.current_aperture;
                    let final_ap_state = self.state.aperture_state;
                    {
                        let net = &mut self.active_nets_mut()[net_idx];
                        net.interpolation_method = interp;
                        net.level_idx = final_lvl_idx;
                        net.aperture = final_ap;
                        net.aperture_state = final_ap_state;
                    }

                    self.state.previous_x = self.state.current_x;
                    self.state.previous_y = self.state.current_y;

                    let (net_ap, net_ap_state, net_interp, net_start, net_end, net_arc) = {
                        let net = &self.active_nets_mut()[net_idx];
                        (
                            net.aperture,
                            net.aperture_state,
                            net.interpolation_method,
                            net.start,
                            net.end,
                            net.circle_segment,
                        )
                    };

                    if net_ap == 0 && !self.state.is_region_fill {
                        continue;
                    }

                    self.aperture_matrix = Matrix::identity();

                    if net_ap_state != GerberApertureState::Off
                        && net_interp != GerberInterpolation::RegionStart
                        && !self.state.is_region_fill
                    {
                        if let Err(err) = self.stats.increment_d_list_count(net_ap, 1) {
                            self.active_nets_mut()[net_idx].aperture_state =
                                GerberApertureState::Off;
                            self.stats.record_error(
                                &self.reader,
                                err,
                                format!("undefined: D{}", net_ap),
                            );
                            self.stats.unknown_d_codes += 1;
                        }

                        let lvl = &self.image.levels[self.state.level_idx];
                        let repeat_offset = Vec2d::new(
                            (lvl.step_and_repeat.pos.x - 1.0) * lvl.step_and_repeat.distance.x,
                            (lvl.step_and_repeat.pos.y - 1.0) * lvl.step_and_repeat.distance.y,
                        );
                        let lvl_polarity = lvl.polarity;

                        let ns = self.image.net_states[self.state.net_state_idx].clone();
                        self.aperture_matrix = Matrix::multiply(
                            &Matrix::translate(Vec2d::new(
                                self.image.info.offset_a,
                                self.image.info.offset_b,
                            )),
                            &self.aperture_matrix,
                        );
                        self.aperture_matrix = Matrix::multiply(
                            &Matrix::rotate(self.image.info.image_rotation),
                            &self.aperture_matrix,
                        );
                        self.aperture_matrix =
                            Matrix::multiply(&Matrix::translate(ns.offset), &self.aperture_matrix);
                        match ns.mirror_state {
                            GerberMirrorState::FlipA => {
                                self.aperture_matrix = Matrix::multiply(
                                    &Matrix::scale(Vec2d::new(-1.0, 1.0)),
                                    &self.aperture_matrix,
                                );
                            }
                            GerberMirrorState::FlipB => {
                                self.aperture_matrix = Matrix::multiply(
                                    &Matrix::scale(Vec2d::new(1.0, -1.0)),
                                    &self.aperture_matrix,
                                );
                            }
                            GerberMirrorState::FlipAB => {
                                self.aperture_matrix = Matrix::multiply(
                                    &Matrix::scale(Vec2d::new(-1.0, -1.0)),
                                    &self.aperture_matrix,
                                );
                            }
                            GerberMirrorState::None => {}
                        }
                        if ns.axis_select == GerberAxisSelect::SwapAB {
                            self.aperture_matrix = Matrix::multiply(
                                &Matrix::rotate(90.0),
                                &self.aperture_matrix,
                            );
                            self.aperture_matrix = Matrix::multiply(
                                &Matrix::scale(Vec2d::new(1.0, -1.0)),
                                &self.aperture_matrix,
                            );
                        }

                        let ap_kind = self
                            .image
                            .apertures
                            .get(&net_ap)
                            .map(|a| a.aperture_type);

                        if ap_kind == Some(GerberApertureType::Block) {
                            let block_bounds = self.image.apertures[&net_ap].block_bounds;
                            bounding_box = whole_box;
                            if block_bounds.is_normalized() {
                                let bm = make_object_linear_matrix(&ns);
                                let bm = Matrix::multiply(&bm, &Matrix::translate(net_end));
                                let bm = Matrix::multiply(&bm, &self.aperture_matrix);
                                let corners = [
                                    Vec2d::new(block_bounds.min_pos.x, block_bounds.min_pos.y),
                                    Vec2d::new(block_bounds.max_pos.x, block_bounds.min_pos.y),
                                    Vec2d::new(block_bounds.max_pos.x, block_bounds.max_pos.y),
                                    Vec2d::new(block_bounds.min_pos.x, block_bounds.max_pos.y),
                                ];
                                for pt in corners {
                                    update_bounds_point(&mut bounding_box, &bm, pt);
                                }
                                if lvl_polarity != GerberPolarity::Clear {
                                    self.update_image_bounds(
                                        &bounding_box,
                                        repeat_offset.x,
                                        repeat_offset.y,
                                    );
                                }
                            }
                            self.active_nets_mut()[net_idx].bounding_box = bounding_box;
                        } else if ap_kind == Some(GerberApertureType::Macro) {
                            bounding_box = whole_box;
                            let macro_list =
                                self.image.apertures[&net_ap].macro_parameters_list.clone();
                            let mut pts = Vec::new();
                            for m in &macro_list {
                                self.get_aperture_points(m, net_end, &mut pts)?;
                                if has_object_transform(&ns) {
                                    let lm = make_object_linear_matrix(&ns);
                                    let om =
                                        Matrix::multiply(&Matrix::translate(net_end.negate()), &lm);
                                    let om = Matrix::multiply(&om, &Matrix::translate(net_end));
                                    for pt in &mut pts {
                                        *pt = transform_point(&om, *pt);
                                    }
                                }
                                for &pt in &pts {
                                    update_bounds_point(&mut bounding_box, &self.aperture_matrix, pt);
                                }
                            }
                            self.update_image_bounds(
                                &bounding_box,
                                repeat_offset.x,
                                repeat_offset.y,
                            );
                            self.active_nets_mut()[net_idx].bounding_box = bounding_box;
                        } else {
                            let mut ap_size = Vec2d::ZERO;
                            if let Some(a) = self.image.apertures.get(&net_ap)
                                && !a.parameters.is_empty()
                            {
                                ap_size.x = a.parameters[0];
                                ap_size.y = ap_size.x;
                                if matches!(
                                    a.aperture_type,
                                    GerberApertureType::Rectangle | GerberApertureType::Oval
                                ) && a.parameters.len() >= 2
                                {
                                    ap_size.y = a.parameters[1];
                                }
                                if net_ap_state == GerberApertureState::Flash
                                    && has_object_transform(&ns)
                                {
                                    let diag = ap_size.x.hypot(ap_size.y) * ns.object_scale;
                                    ap_size.x = diag;
                                    ap_size.y = diag;
                                }
                            }

                            if matches!(
                                net_interp,
                                GerberInterpolation::ClockwiseCircular
                                    | GerberInterpolation::CounterclockwiseCircular
                            ) {
                                let mut arc_extent = get_arc_extents(
                                    net_arc.pos,
                                    net_arc.size.x * 0.5,
                                    net_arc.start_angle,
                                    net_arc.end_angle,
                                );
                                let ha = Vec2d::new(ap_size.x * 0.5, ap_size.y * 0.5);
                                arc_extent.min_pos = arc_extent.min_pos.subtract(ha);
                                arc_extent.max_pos = arc_extent.max_pos.add(ha);
                                update_bounds_point(
                                    &mut bounding_box,
                                    &self.aperture_matrix,
                                    arc_extent.min_pos,
                                );
                                update_bounds_point(
                                    &mut bounding_box,
                                    &self.aperture_matrix,
                                    arc_extent.max_pos,
                                );
                            } else {
                                if net_ap_state != GerberApertureState::Flash {
                                    self.update_net_bounds_rect(
                                        &mut bounding_box,
                                        net_start.x,
                                        net_start.y,
                                        ap_size.x * 0.5,
                                        ap_size.y * 0.5,
                                    );
                                }
                                self.update_net_bounds_rect(
                                    &mut bounding_box,
                                    net_end.x,
                                    net_end.y,
                                    ap_size.x * 0.5,
                                    ap_size.y * 0.5,
                                );
                            }

                            if lvl_polarity != GerberPolarity::Clear {
                                self.update_image_bounds(
                                    &bounding_box,
                                    repeat_offset.x,
                                    repeat_offset.y,
                                );
                            }

                            if self.knockout_measure {
                                if bounding_box.min_pos.x < self.knockout_limit_min.x {
                                    self.knockout_limit_min.x = bounding_box.min_pos.x;
                                }
                                if bounding_box.min_pos.y < self.knockout_limit_min.y {
                                    self.knockout_limit_min.y = bounding_box.min_pos.y;
                                }
                                if bounding_box.max_pos.x + repeat_offset.x
                                    > self.knockout_limit_max.x
                                {
                                    self.knockout_limit_max.x =
                                        bounding_box.max_pos.x + repeat_offset.x;
                                }
                                if bounding_box.max_pos.y + repeat_offset.y
                                    > self.knockout_limit_max.y
                                {
                                    self.knockout_limit_max.y =
                                        bounding_box.max_pos.y + repeat_offset.y;
                                }
                            }

                            if !self.state.is_region_fill {
                                self.active_nets_mut()[net_idx].bounding_box = bounding_box;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if !self.block_stack.is_empty() {
            return Err(self.stats.record_error(
                &self.reader,
                GerberErrorCode::UnterminatedCommand,
                "Unclosed %AB block aperture at EOF",
            ));
        }

        Ok(())
    }

    pub fn classify(&self) -> LayerType {
        if self.image.file_type == GerberFileType::Drill {
            return LayerType::DRILL;
        }
        let path = Path::new(&self.filename);
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let extension = path
            .extension()
            .map(|s| format!(".{}", s.to_string_lossy().to_ascii_lowercase()))
            .unwrap_or_default();

        let check_attrs = |attr_map: &BTreeMap<String, String>| -> Option<LayerType> {
            for (k, v) in attr_map {
                let kl = k.to_ascii_lowercase();
                if kl == ".filefunction" || kl == "filefunction" {
                    let vl = v.to_ascii_lowercase();
                    if vl.contains("copper") {
                        if vl.contains("top") {
                            return Some(LayerType::COPPER_TOP);
                        }
                        if vl.contains("bot") {
                            return Some(LayerType::COPPER_BOTTOM);
                        }
                        for token in tokenize(&vl, ",", TokenizeOption::RemoveEmpty) {
                            if let Some(rest) = token.strip_prefix('l')
                                && let Ok(n) = rest.parse::<u32>()
                                && n < 1000
                            {
                                return Some(LayerType(LayerType::COPPER_INNER.0 + n as i32));
                            }
                        }
                        return Some(LayerType::COPPER_INNER);
                    }
                    if vl.contains("paste") {
                        return Some(if vl.contains("bot") {
                            LayerType::PASTE_BOTTOM
                        } else {
                            LayerType::PASTE_TOP
                        });
                    }
                    if vl.contains("legend") || vl.contains("silk") {
                        return Some(if vl.contains("bot") {
                            LayerType::OVERLAY_BOTTOM
                        } else {
                            LayerType::OVERLAY_TOP
                        });
                    }
                    if vl.contains("soldermask") {
                        return Some(if vl.contains("bot") {
                            LayerType::SOLDERMASK_BOTTOM
                        } else {
                            LayerType::SOLDERMASK_TOP
                        });
                    }
                    if vl.contains("drill") {
                        return Some(LayerType::DRILL);
                    }
                    if vl.contains("other") {
                        return Some(LayerType::OTHER);
                    }
                    if vl.contains("pads") {
                        return Some(LayerType::PADS);
                    }
                    if vl.contains("vcut") {
                        return Some(LayerType::VCUT);
                    }
                    if vl.contains("keepout") {
                        return Some(LayerType::KEEPOUT);
                    }
                    if vl.contains("outline") || vl.contains("profile") {
                        return Some(LayerType::OUTLINE);
                    }
                }
            }
            None
        };

        if let Some(t) = check_attrs(&self.file_attributes) {
            return t;
        }
        if let Some(t) = check_attrs(&self.attributes) {
            return t;
        }

        if extension == ".gtl" || stem.ends_with("-f_cu") {
            return LayerType::COPPER_TOP;
        }
        if extension == ".gbl" || stem.ends_with("-b_cu") {
            return LayerType::COPPER_BOTTOM;
        }
        if stem.ends_with("-in") || stem.ends_with("_cu") {
            return LayerType::COPPER_INNER;
        }
        if extension == ".gts" || stem.ends_with("-f_mask") {
            return LayerType::SOLDERMASK_TOP;
        }
        if extension == ".gbs" || stem.ends_with("-b_mask") {
            return LayerType::SOLDERMASK_BOTTOM;
        }
        if extension == ".gtp" || stem.ends_with("-f_paste") {
            return LayerType::PASTE_TOP;
        }
        if extension == ".gbp" || stem.ends_with("-b_paste") {
            return LayerType::PASTE_BOTTOM;
        }
        if extension == ".gko" || stem.ends_with("-margin") || stem.ends_with("-keepout") {
            return LayerType::KEEPOUT;
        }
        if extension == ".gml" || stem.ends_with("-edge_cuts") || stem.ends_with("-outline") {
            return LayerType::OUTLINE;
        }
        if extension == ".drl" || extension == ".txt" {
            return LayerType::DRILL;
        }
        if extension.len() > 2
            && extension.starts_with(".g")
            && let Ok(n) = extension[2..].parse::<u32>()
            && n < 1000
        {
            return LayerType(LayerType::COPPER_INNER.0 + n as i32);
        }

        if name.contains("silk") || name.contains("silkscreen") {
            if name.contains("top") {
                return LayerType::OVERLAY_TOP;
            }
            if name.contains("bottom") {
                return LayerType::OVERLAY_BOTTOM;
            }
        }
        if name.contains("smtop") {
            return LayerType::SOLDERMASK_TOP;
        }
        if name.contains("smbottom") {
            return LayerType::SOLDERMASK_BOTTOM;
        }
        if name.contains("smask") || name.contains("soldermask") {
            if name.contains("top") {
                return LayerType::SOLDERMASK_TOP;
            }
            if name.contains("bottom") {
                return LayerType::SOLDERMASK_BOTTOM;
            }
        }
        if name.contains("pmask") || name.contains("paste") {
            if name.contains("top") {
                return LayerType::PASTE_TOP;
            }
            if name.contains("bottom") {
                return LayerType::PASTE_BOTTOM;
            }
        }
        if name.contains("gnd") || name.contains("pwr") {
            if name.contains("top") {
                return LayerType::COPPER_TOP;
            }
            if name.contains("bottom") {
                return LayerType::COPPER_BOTTOM;
            }
            return LayerType::COPPER_INNER;
        }
        if name.contains("top") {
            return LayerType::COPPER_TOP;
        }
        if name.contains("bottom") {
            return LayerType::COPPER_BOTTOM;
        }

        match name.as_str() {
            "tl" => return LayerType::COPPER_TOP,
            "bl" => return LayerType::COPPER_BOTTOM,
            "to" => return LayerType::OVERLAY_TOP,
            "bo" => return LayerType::OVERLAY_BOTTOM,
            "bs" => return LayerType::SOLDERMASK_BOTTOM,
            "ts" => return LayerType::SOLDERMASK_TOP,
            "drl" => return LayerType::DRILL,
            "ko" => return LayerType::KEEPOUT,
            "vcut" => return LayerType::VCUT,
            _ => {}
        }
        if let Some(rest) = name.strip_prefix('l')
            && let Ok(n) = rest.parse::<u32>()
            && n < 1000
        {
            return LayerType(LayerType::COPPER_INNER.0 + n as i32);
        }

        for comment in &self.comments {
            let cl = comment.to_ascii_lowercase();
            if cl.contains("keepout") || cl.contains("keep-out") {
                return LayerType::KEEPOUT;
            }
            if cl.contains("paste") {
                if cl.contains("top") {
                    return LayerType::PASTE_TOP;
                }
                if cl.contains("bot") {
                    return LayerType::PASTE_BOTTOM;
                }
            }
        }

        LayerType::UNKNOWN
    }

    // ------------------------------------------------------------------
    // Drawing

    pub fn draw(&self, drawer: &mut dyn GerberDraw) -> GerberResult {
        self.draw_nets(drawer, &self.image.nets, 0)
    }

    fn level_polarity(&self, net: &GerberNet) -> GerberPolarity {
        self.image
            .levels
            .get(net.level_idx)
            .map(|l| l.polarity)
            .unwrap_or(GerberPolarity::Dark)
    }

    fn fill_region_path(
        &self,
        drawer: &mut dyn GerberDraw,
        nets: &[GerberNet],
        net_index: usize,
        polarity: GerberPolarity,
    ) -> GerberResult {
        let mut elements = Vec::new();
        let gnet = &nets[net_index];
        for n in &nets[(net_index + 1)..] {
            if n.interpolation_method == GerberInterpolation::RegionEnd {
                break;
            }
            if n.aperture_state == GerberApertureState::On {
                match n.interpolation_method {
                    GerberInterpolation::Linear => {
                        if n.start.x != n.end.x || n.start.y != n.end.y {
                            elements.push(GerberDrawElement::Line {
                                start: n.start,
                                end: n.end,
                            });
                        }
                    }
                    GerberInterpolation::ClockwiseCircular
                    | GerberInterpolation::CounterclockwiseCircular => {
                        elements.push(GerberDrawElement::Arc {
                            center: n.circle_segment.pos,
                            start_degrees: n.circle_segment.start_angle,
                            end_degrees: n.circle_segment.end_angle,
                            radius: n.circle_segment.size.x * 0.5,
                        });
                    }
                    _ => return Err(GerberErrorCode::InvalidInterpolation),
                }
            }
        }
        drawer.fill_elements(&elements, polarity, gnet)
    }

    fn fill_polygon(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        diameter: f64,
        num_sides: i32,
        angle_degrees: f64,
        hole_diameter: f64,
    ) -> GerberResult {
        if !(3..=12).contains(&num_sides) || diameter <= 0.0 {
            return Err(GerberErrorCode::BadParameterCount);
        }
        let radius = diameter * 0.5;
        let start_rad = deg_to_rad(angle_degrees);
        let n = num_sides as usize;
        let mut pts = Vec::with_capacity(n);
        for i in 0..n {
            let a = start_rad + (i as f64) * PI * 2.0 / (n as f64);
            pts.push(Vec2d::new(
                net.end.x + a.cos() * radius,
                net.end.y + a.sin() * radius,
            ));
        }
        let mut elements = Vec::with_capacity(n + 4);
        for i in 0..n {
            elements.push(GerberDrawElement::Line {
                start: pts[i],
                end: pts[(i + 1) % n],
            });
        }
        let hr = hole_diameter * 0.5;
        if hr > 0.0 {
            if hr >= radius {
                return Ok(());
            }
            let hole_pt = Vec2d::new(
                net.end.x + start_rad.cos() * hr,
                net.end.y + start_rad.sin() * hr,
            );
            elements.push(GerberDrawElement::Line {
                start: pts[0],
                end: hole_pt,
            });
            elements.push(GerberDrawElement::Arc {
                center: net.end,
                start_degrees: angle_degrees + 360.0,
                end_degrees: angle_degrees,
                radius: hr,
            });
            elements.push(GerberDrawElement::Line {
                start: hole_pt,
                end: pts[0],
            });
        }
        drawer.fill_elements(&elements, self.level_polarity(net), net)
    }

    fn draw_circle(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        pos: Vec2d,
        radius: f64,
        hole_diameter: f64,
    ) -> GerberResult {
        let pol = self.level_polarity(net);
        let hr = hole_diameter * 0.5;
        if hr > 0.0 {
            if hr >= radius {
                return Ok(());
            }
            if let Some(res) = drawer.draw_analytic_arc(
                pos,
                0.5 * (radius + hr),
                0.0,
                360.0,
                0.5 * (radius - hr),
                pol,
                net,
            ) {
                return res;
            }
            let el = [
                GerberDrawElement::Arc {
                    center: pos,
                    start_degrees: 0.0,
                    end_degrees: 360.0,
                    radius,
                },
                GerberDrawElement::Line {
                    start: Vec2d::new(pos.x + radius, pos.y),
                    end: Vec2d::new(pos.x + hr, pos.y),
                },
                GerberDrawElement::Arc {
                    center: pos,
                    start_degrees: 360.0,
                    end_degrees: 0.0,
                    radius: hr,
                },
                GerberDrawElement::Line {
                    start: Vec2d::new(pos.x + hr, pos.y),
                    end: Vec2d::new(pos.x + radius, pos.y),
                },
            ];
            return drawer.fill_elements(&el, pol, net);
        }
        if let Some(res) = drawer.draw_analytic_circle(pos, radius, pol, net) {
            return res;
        }
        let el = [GerberDrawElement::Arc {
            center: pos,
            start_degrees: 0.0,
            end_degrees: 360.0,
            radius,
        }];
        drawer.fill_elements(&el, pol, net)
    }

    fn draw_rectangle(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        draw_rect: Rect,
        hole_diameter: f64,
    ) -> GerberResult {
        let pol = self.level_polarity(net);
        let r = Rect::from_points(
            draw_rect.min_pos.add(net.end),
            draw_rect.max_pos.add(net.end),
        );
        let bottom_right = Vec2d::new(r.max_pos.x, r.min_pos.y);
        let top_left = Vec2d::new(r.min_pos.x, r.max_pos.y);
        let hr = hole_diameter * 0.5;
        if hr > 0.0 {
            if hr >= r.width().min(r.height()) * 0.5 {
                return Ok(());
            }
            let center = r.center();
            let right_mid = Vec2d::new(r.max_pos.x, center.y);
            let hole_pt = Vec2d::new(center.x + hr, center.y);
            let el = [
                GerberDrawElement::Line {
                    start: right_mid,
                    end: r.max_pos,
                },
                GerberDrawElement::Line {
                    start: r.max_pos,
                    end: top_left,
                },
                GerberDrawElement::Line {
                    start: top_left,
                    end: r.min_pos,
                },
                GerberDrawElement::Line {
                    start: r.min_pos,
                    end: bottom_right,
                },
                GerberDrawElement::Line {
                    start: bottom_right,
                    end: right_mid,
                },
                GerberDrawElement::Line {
                    start: right_mid,
                    end: hole_pt,
                },
                GerberDrawElement::Arc {
                    center,
                    start_degrees: 360.0,
                    end_degrees: 0.0,
                    radius: hr,
                },
                GerberDrawElement::Line {
                    start: hole_pt,
                    end: right_mid,
                },
            ];
            return drawer.fill_elements(&el, pol, net);
        }
        let el = [
            GerberDrawElement::Line {
                start: r.min_pos,
                end: bottom_right,
            },
            GerberDrawElement::Line {
                start: bottom_right,
                end: r.max_pos,
            },
            GerberDrawElement::Line {
                start: r.max_pos,
                end: top_left,
            },
            GerberDrawElement::Line {
                start: top_left,
                end: r.min_pos,
            },
        ];
        drawer.fill_elements(&el, pol, net)
    }

    fn draw_capsule(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        width: f64,
        height: f64,
        hole_diameter: f64,
    ) -> GerberResult {
        let pol = self.level_polarity(net);
        let center = net.end;
        let w2 = width * 0.5;
        let h2 = height * 0.5;
        let hr = hole_diameter * 0.5;
        let tl1 = Vec2d::new(center.x - w2, center.y - h2);
        let br1 = Vec2d::new(center.x + w2, center.y + h2);

        if (width - height).abs() < 1e-6 {
            return self.draw_circle(drawer, net, center, w2, hole_diameter);
        }
        if hr > 0.0 {
            if hr >= w2.min(h2) {
                return Ok(());
            }
            let right_mid = Vec2d::new(center.x + w2, center.y);
            let hole_pt = Vec2d::new(center.x + hr, center.y);
            let el = if width > height {
                let tl2 = Vec2d::new(tl1.x + h2, tl1.y);
                let br2 = Vec2d::new(br1.x - h2, br1.y);
                [
                    GerberDrawElement::Arc {
                        center: Vec2d::new(br2.x, center.y),
                        start_degrees: 0.0,
                        end_degrees: 90.0,
                        radius: h2,
                    },
                    GerberDrawElement::Line {
                        start: br2,
                        end: Vec2d::new(tl2.x, br1.y),
                    },
                    GerberDrawElement::Arc {
                        center: Vec2d::new(tl2.x, center.y),
                        start_degrees: 90.0,
                        end_degrees: 270.0,
                        radius: h2,
                    },
                    GerberDrawElement::Line {
                        start: tl2,
                        end: Vec2d::new(br2.x, tl1.y),
                    },
                    GerberDrawElement::Arc {
                        center: Vec2d::new(br2.x, center.y),
                        start_degrees: 270.0,
                        end_degrees: 360.0,
                        radius: h2,
                    },
                    GerberDrawElement::Line {
                        start: right_mid,
                        end: hole_pt,
                    },
                    GerberDrawElement::Arc {
                        center,
                        start_degrees: 360.0,
                        end_degrees: 0.0,
                        radius: hr,
                    },
                    GerberDrawElement::Line {
                        start: hole_pt,
                        end: right_mid,
                    },
                ]
            } else {
                let tl2 = Vec2d::new(tl1.x, tl1.y + w2);
                let br2 = Vec2d::new(br1.x, br1.y - w2);
                [
                    GerberDrawElement::Line {
                        start: right_mid,
                        end: br2,
                    },
                    GerberDrawElement::Arc {
                        center: Vec2d::new(center.x, br2.y),
                        start_degrees: 0.0,
                        end_degrees: 180.0,
                        radius: w2,
                    },
                    GerberDrawElement::Line {
                        start: Vec2d::new(tl2.x, br2.y),
                        end: tl2,
                    },
                    GerberDrawElement::Arc {
                        center: Vec2d::new(center.x, tl2.y),
                        start_degrees: 180.0,
                        end_degrees: 360.0,
                        radius: w2,
                    },
                    GerberDrawElement::Line {
                        start: Vec2d::new(br2.x, tl2.y),
                        end: right_mid,
                    },
                    GerberDrawElement::Line {
                        start: right_mid,
                        end: hole_pt,
                    },
                    GerberDrawElement::Arc {
                        center,
                        start_degrees: 360.0,
                        end_degrees: 0.0,
                        radius: hr,
                    },
                    GerberDrawElement::Line {
                        start: hole_pt,
                        end: right_mid,
                    },
                ]
            };
            return drawer.fill_elements(&el, pol, net);
        }

        if width > height {
            let tl2 = Vec2d::new(tl1.x + h2, tl1.y);
            let br2 = Vec2d::new(br1.x - h2, br1.y);
            if let Some(res) = drawer.draw_analytic_capsule(
                Vec2d::new(tl2.x, center.y),
                Vec2d::new(br2.x, center.y),
                h2,
                pol,
                net,
            ) {
                return res;
            }
            let el = [
                GerberDrawElement::Arc {
                    center: Vec2d::new(tl2.x, center.y),
                    start_degrees: 90.0,
                    end_degrees: 270.0,
                    radius: h2,
                },
                GerberDrawElement::Line {
                    start: tl2,
                    end: Vec2d::new(br2.x, tl1.y),
                },
                GerberDrawElement::Arc {
                    center: Vec2d::new(br2.x, center.y),
                    start_degrees: 270.0,
                    end_degrees: 450.0,
                    radius: h2,
                },
                GerberDrawElement::Line {
                    start: br2,
                    end: Vec2d::new(tl2.x, br1.y),
                },
            ];
            return drawer.fill_elements(&el, pol, net);
        }

        let tl2 = Vec2d::new(tl1.x, tl1.y + w2);
        let br2 = Vec2d::new(br1.x, br1.y - w2);
        if let Some(res) = drawer.draw_analytic_capsule(
            Vec2d::new(center.x, tl2.y),
            Vec2d::new(center.x, br2.y),
            w2,
            pol,
            net,
        ) {
            return res;
        }
        let el = [
            GerberDrawElement::Arc {
                center: Vec2d::new(center.x, tl2.y),
                start_degrees: 180.0,
                end_degrees: 360.0,
                radius: w2,
            },
            GerberDrawElement::Line {
                start: Vec2d::new(br2.x, tl2.y),
                end: br2,
            },
            GerberDrawElement::Arc {
                center: Vec2d::new(center.x, br2.y),
                start_degrees: 0.0,
                end_degrees: 180.0,
                radius: w2,
            },
            GerberDrawElement::Line {
                start: Vec2d::new(tl2.x, br2.y),
                end: tl2,
            },
        ];
        drawer.fill_elements(&el, pol, net)
    }

    fn draw_linear_circle(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        aperture: &GerberAperture,
    ) -> GerberResult {
        let width = aperture.parameters[0];
        let thickness = width * 0.5;
        if net.start.x == net.end.x && net.start.y == net.end.y {
            return self.draw_circle(drawer, net, net.start, thickness, 0.0);
        }
        let pol = self.level_polarity(net);
        if let Some(res) = drawer.draw_analytic_capsule(net.start, net.end, thickness, pol, net) {
            return res;
        }
        let dx = net.end.x - net.start.x;
        let dy = net.end.y - net.start.y;
        let rad = dy.atan2(dx);
        let ox = rad.cos() * thickness;
        let oy = rad.sin() * thickness;
        let deg = rad_to_deg(rad);
        let p1 = Vec2d::new(net.start.x + oy, net.start.y - ox);
        let p2 = Vec2d::new(net.end.x + oy, net.end.y - ox);
        let p3 = Vec2d::new(net.end.x - oy, net.end.y + ox);
        let p4 = Vec2d::new(net.start.x - oy, net.start.y + ox);
        let el = [
            GerberDrawElement::Line { start: p2, end: p1 },
            GerberDrawElement::Arc {
                center: net.end,
                start_degrees: deg - 90.0,
                end_degrees: deg + 90.0,
                radius: thickness,
            },
            GerberDrawElement::Line { start: p4, end: p3 },
            GerberDrawElement::Arc {
                center: net.start,
                start_degrees: deg + 90.0,
                end_degrees: deg + 270.0,
                radius: thickness,
            },
        ];
        drawer.fill_elements(&el, pol, net)
    }

    fn draw_linear_rectangle(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        aperture: &GerberAperture,
    ) -> GerberResult {
        if aperture.parameters.len() < 2 {
            return Err(GerberErrorCode::BadParameterCount);
        }
        let pol = self.level_polarity(net);
        let w = aperture.parameters[0] * 0.5;
        let h = aperture.parameters[1] * 0.5;
        let size = Vec2d::new(w, h);
        let start = net.start;
        let end = net.end;

        let mut draw_rect = |bl: Vec2d, tr: Vec2d| -> GerberResult {
            let el = [
                GerberDrawElement::Line {
                    start: bl,
                    end: Vec2d::new(tr.x, bl.y),
                },
                GerberDrawElement::Line {
                    start: Vec2d::new(tr.x, bl.y),
                    end: tr,
                },
                GerberDrawElement::Line {
                    start: tr,
                    end: Vec2d::new(bl.x, tr.y),
                },
                GerberDrawElement::Line {
                    start: Vec2d::new(bl.x, tr.y),
                    end: bl,
                },
            ];
            drawer.fill_elements(&el, pol, net)
        };

        if end.subtract(start).length() < 1e-6 {
            return draw_rect(start.subtract(size), start.add(size));
        }
        if start.x == end.x {
            return draw_rect(
                Vec2d::new(start.x - w, start.y.min(end.y) - h),
                Vec2d::new(start.x + w, start.y.max(end.y) + h),
            );
        }
        if start.y == end.y {
            return draw_rect(
                Vec2d::new(start.x.min(end.x) - w, start.y - h),
                Vec2d::new(start.x.max(end.x) + w, start.y + h),
            );
        }
        Ok(())
    }

    fn draw_arc(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        thickness: f64,
    ) -> GerberResult {
        let pol = self.level_polarity(net);
        let arc = net.circle_segment;
        let pos = arc.pos;
        let mut start_angle = arc.start_angle;
        let mut end_angle = arc.end_angle;
        let radius = arc.size.x * 0.5;

        if let Some(res) = drawer.draw_analytic_arc(
            pos,
            radius,
            start_angle,
            end_angle,
            thickness * 0.5,
            pol,
            net,
        ) {
            return res;
        }

        let r = thickness * 0.5;
        let inner_radius = radius - r;
        let outer_radius = radius + r;
        let mut elements = Vec::with_capacity(7);

        if start_angle == end_angle {
            let sr = deg_to_rad(start_angle);
            let start_pos = Vec2d::new(pos.x + sr.cos() * radius, pos.y + sr.sin() * radius);
            elements.push(GerberDrawElement::Arc {
                center: start_pos,
                start_degrees: 0.0,
                end_degrees: 360.0,
                radius: r,
            });
        } else if (end_angle - start_angle).abs() >= 360.0 {
            elements.push(GerberDrawElement::Arc {
                center: pos,
                start_degrees: 0.0,
                end_degrees: 360.0,
                radius: outer_radius,
            });
            if inner_radius > 0.0 {
                elements.push(GerberDrawElement::Line {
                    start: Vec2d::new(pos.x + outer_radius, pos.y),
                    end: Vec2d::new(pos.x + inner_radius, pos.y),
                });
                elements.push(GerberDrawElement::Arc {
                    center: pos,
                    start_degrees: 360.0,
                    end_degrees: 0.0,
                    radius: inner_radius,
                });
            }
        } else {
            if start_angle > end_angle {
                std::mem::swap(&mut start_angle, &mut end_angle);
            }
            let sr = deg_to_rad(start_angle);
            let er = deg_to_rad(end_angle);
            let start_pos = Vec2d::new(pos.x + sr.cos() * radius, pos.y + sr.sin() * radius);
            let end_pos = Vec2d::new(pos.x + er.cos() * radius, pos.y + er.sin() * radius);
            let l_sq = start_pos.subtract(end_pos).length_squared();
            let overlap = l_sq < thickness * thickness && (end_angle - start_angle) > 180.0;

            if !overlap {
                elements.push(GerberDrawElement::Arc {
                    center: pos,
                    start_degrees: start_angle,
                    end_degrees: end_angle,
                    radius: outer_radius,
                });
                elements.push(GerberDrawElement::Arc {
                    center: end_pos,
                    start_degrees: end_angle,
                    end_degrees: end_angle + 180.0,
                    radius: r,
                });
                if inner_radius > 0.0 {
                    elements.push(GerberDrawElement::Arc {
                        center: pos,
                        start_degrees: end_angle,
                        end_degrees: start_angle,
                        radius: inner_radius,
                    });
                }
                elements.push(GerberDrawElement::Arc {
                    center: start_pos,
                    start_degrees: start_angle - 180.0,
                    end_degrees: start_angle,
                    radius: r,
                });
            } else {
                let mid_angle = (sr + er) * 0.5;
                let mid_angle_90 = mid_angle + PI * 0.5;
                let cos_theta = if r > 0.0 {
                    (l_sq.sqrt() / (2.0 * r)).clamp(-1.0, 1.0)
                } else {
                    1.0
                };
                let theta = cos_theta.acos();
                let inner_angle = mid_angle_90 - theta;
                let outer_angle = mid_angle_90 + theta;
                let inner_intersect = Vec2d::new(
                    start_pos.x + inner_angle.cos() * r,
                    start_pos.y + inner_angle.sin() * r,
                );
                let outer_intersect = Vec2d::new(
                    start_pos.x + outer_angle.cos() * r,
                    start_pos.y + outer_angle.sin() * r,
                );
                let inner_deg = rad_to_deg(inner_angle);
                let outer_deg = rad_to_deg(outer_angle);

                elements.push(GerberDrawElement::Arc {
                    center: start_pos,
                    start_degrees: outer_deg,
                    end_degrees: start_angle + 360.0,
                    radius: r,
                });
                elements.push(GerberDrawElement::Arc {
                    center: pos,
                    start_degrees: start_angle,
                    end_degrees: end_angle,
                    radius: outer_radius,
                });
                elements.push(GerberDrawElement::Arc {
                    center: end_pos,
                    start_degrees: end_angle,
                    end_degrees: inner_deg + 180.0,
                    radius: r,
                });
                elements.push(GerberDrawElement::Line {
                    start: inner_intersect,
                    end: outer_intersect,
                });
                if radius > r {
                    elements.push(GerberDrawElement::Arc {
                        center: end_pos,
                        start_degrees: outer_deg + 180.0,
                        end_degrees: end_angle + 180.0,
                        radius: r,
                    });
                    elements.push(GerberDrawElement::Arc {
                        center: pos,
                        start_degrees: end_angle,
                        end_degrees: start_angle,
                        radius: inner_radius,
                    });
                    elements.push(GerberDrawElement::Arc {
                        center: start_pos,
                        start_degrees: start_angle + 180.0,
                        end_degrees: inner_deg,
                        radius: r,
                    });
                }
            }
        }
        if !elements.is_empty() {
            drawer.fill_elements(&elements, pol, net)?;
        }
        Ok(())
    }

    fn draw_macro(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        macro_aperture: &GerberAperture,
    ) -> GerberResult {
        let level_clear = self.level_polarity(net) == GerberPolarity::Clear;
        let resolve_polarity = |exposure: f64| -> GerberPolarity {
            let prim_dark = exposure.abs() >= 0.01;
            if prim_dark != level_clear {
                GerberPolarity::Dark
            } else {
                GerberPolarity::Clear
            }
        };

        for m in &macro_aperture.macro_parameters_list {
            match m.aperture_type {
                GerberApertureType::MacroCircle => {
                    if m.parameters.len() < CIRCLE_NUM_PARAMETERS - 1 {
                        return Err(GerberErrorCode::BadParameterCount);
                    }
                    let polarity = resolve_polarity(m.parameters[CIRCLE_EXPOSURE]);
                    let diameter = m.parameters[CIRCLE_DIAMETER];
                    let rotation = m.parameters.get(CIRCLE_ROTATION).copied().unwrap_or(0.0);
                    let pos = Vec2d::new(m.parameters[CIRCLE_CENTRE_X], m.parameters[CIRCLE_CENTRE_Y]);
                    let mat =
                        Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net.end));
                    let pos = transform_point(&mat, pos);
                    if let Some(res) = drawer.draw_analytic_circle(pos, diameter * 0.5, polarity, net)
                    {
                        res?;
                    } else {
                        let el = [GerberDrawElement::Arc {
                            center: pos,
                            start_degrees: 0.0,
                            end_degrees: 360.0,
                            radius: diameter * 0.5,
                        }];
                        drawer.fill_elements(&el, polarity, net)?;
                    }
                }
                GerberApertureType::MacroMoire => {
                    if m.parameters.len() < MOIRE_NUM_PARAMETERS {
                        return Err(GerberErrorCode::BadParameterCount);
                    }
                    let polarity = resolve_polarity(1.0);
                    let cx = m.parameters[MOIRE_CENTRE_X];
                    let cy = m.parameters[MOIRE_CENTRE_Y];
                    let outer_d = m.parameters[MOIRE_OUTSIDE_DIAMETER];
                    let ring_w = m.parameters[MOIRE_CIRCLE_LINE_WIDTH];
                    let gap_w = m.parameters[MOIRE_GAP_WIDTH];
                    let max_rings = (m.parameters[MOIRE_NUMBER_OF_CIRCLES] as i32).clamp(0, 100);
                    let cross_w = m.parameters[MOIRE_CROSSHAIR_LINE_WIDTH];
                    let cross_len = m.parameters[MOIRE_CROSSHAIR_LENGTH];
                    let rotation = m.parameters[MOIRE_ROTATION];

                    let mat =
                        Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net.end));
                    let center = transform_point(&mat, Vec2d::new(cx, cy));

                    let outer_r = outer_d * 0.5;
                    let pitch = ring_w + gap_w;
                    if outer_r > 0.0 && ring_w > 0.0 && pitch > 0.0 {
                        for ring in 0..max_rings {
                            let r_out = outer_r - (ring as f64) * pitch;
                            if r_out <= 0.0 {
                                break;
                            }
                            let r_in = r_out - ring_w;
                            if r_in <= 0.0 {
                                if let Some(res) =
                                    drawer.draw_analytic_circle(center, r_out, polarity, net)
                                {
                                    res?;
                                } else {
                                    let el = [GerberDrawElement::Arc {
                                        center,
                                        start_degrees: 0.0,
                                        end_degrees: 360.0,
                                        radius: r_out,
                                    }];
                                    drawer.fill_elements(&el, polarity, net)?;
                                }
                                break;
                            } else if let Some(res) = drawer.draw_analytic_arc(
                                center,
                                0.5 * (r_out + r_in),
                                0.0,
                                360.0,
                                0.5 * (r_out - r_in),
                                polarity,
                                net,
                            ) {
                                res?;
                            } else {
                                let el = [
                                    GerberDrawElement::Arc {
                                        center,
                                        start_degrees: 0.0,
                                        end_degrees: 360.0,
                                        radius: r_out,
                                    },
                                    GerberDrawElement::Line {
                                        start: Vec2d::new(center.x + r_out, center.y),
                                        end: Vec2d::new(center.x + r_in, center.y),
                                    },
                                    GerberDrawElement::Arc {
                                        center,
                                        start_degrees: 360.0,
                                        end_degrees: 0.0,
                                        radius: r_in,
                                    },
                                    GerberDrawElement::Line {
                                        start: Vec2d::new(center.x + r_in, center.y),
                                        end: Vec2d::new(center.x + r_out, center.y),
                                    },
                                ];
                                drawer.fill_elements(&el, polarity, net)?;
                            }
                        }
                    }

                    if cross_w > 0.0 && cross_len > 0.0 {
                        let mut emit_bar = |bw: f64, bh: f64| -> GerberResult {
                            let hw = bw * 0.5;
                            let hh = bh * 0.5;
                            let p0 = transform_point(&mat, Vec2d::new(cx - hw, cy - hh));
                            let p1 = transform_point(&mat, Vec2d::new(cx + hw, cy - hh));
                            let p2 = transform_point(&mat, Vec2d::new(cx + hw, cy + hh));
                            let p3 = transform_point(&mat, Vec2d::new(cx - hw, cy + hh));
                            let el = [
                                GerberDrawElement::Line { start: p0, end: p1 },
                                GerberDrawElement::Line { start: p1, end: p2 },
                                GerberDrawElement::Line { start: p2, end: p3 },
                                GerberDrawElement::Line { start: p3, end: p0 },
                            ];
                            drawer.fill_elements(&el, polarity, net)
                        };
                        emit_bar(cross_len, cross_w)?;
                        emit_bar(cross_w, cross_len)?;
                    }
                }
                GerberApertureType::MacroThermal => {
                    if m.parameters.len() < THERMAL_NUM_PARAMETERS {
                        return Err(GerberErrorCode::BadParameterCount);
                    }
                    let polarity = resolve_polarity(1.0);
                    let cx = m.parameters[THERMAL_CENTRE_X];
                    let cy = m.parameters[THERMAL_CENTRE_Y];
                    let r_out = m.parameters[THERMAL_OUTSIDE_DIAMETER] * 0.5;
                    let r_in = m.parameters[THERMAL_INSIDE_DIAMETER] * 0.5;
                    let half_gap = m.parameters[THERMAL_CROSSHAIR_LINE_WIDTH] * 0.5;
                    let rotation = m.parameters[THERMAL_ROTATION];

                    if r_out <= 0.0 || r_out <= r_in || half_gap < 0.0 {
                        continue;
                    }
                    let mat =
                        Matrix::multiply(&Matrix::rotate(rotation), &Matrix::translate(net.end));
                    let center = transform_point(&mat, Vec2d::new(cx, cy));

                    if half_gap <= 1e-9 {
                        if r_in <= 0.0 {
                            if let Some(res) =
                                drawer.draw_analytic_circle(center, r_out, polarity, net)
                            {
                                res?;
                            } else {
                                let el = [GerberDrawElement::Arc {
                                    center,
                                    start_degrees: 0.0,
                                    end_degrees: 360.0,
                                    radius: r_out,
                                }];
                                drawer.fill_elements(&el, polarity, net)?;
                            }
                        } else if let Some(res) = drawer.draw_analytic_arc(
                            center,
                            0.5 * (r_out + r_in),
                            0.0,
                            360.0,
                            0.5 * (r_out - r_in),
                            polarity,
                            net,
                        ) {
                            res?;
                        } else {
                            let el = [
                                GerberDrawElement::Arc {
                                    center,
                                    start_degrees: 0.0,
                                    end_degrees: 360.0,
                                    radius: r_out,
                                },
                                GerberDrawElement::Line {
                                    start: Vec2d::new(center.x + r_out, center.y),
                                    end: Vec2d::new(center.x + r_in, center.y),
                                },
                                GerberDrawElement::Arc {
                                    center,
                                    start_degrees: 360.0,
                                    end_degrees: 0.0,
                                    radius: r_in,
                                },
                                GerberDrawElement::Line {
                                    start: Vec2d::new(center.x + r_in, center.y),
                                    end: Vec2d::new(center.x + r_out, center.y),
                                },
                            ];
                            drawer.fill_elements(&el, polarity, net)?;
                        }
                        continue;
                    }

                    if half_gap >= r_out * (0.5_f64).sqrt() {
                        continue;
                    }
                    let alpha_out = (half_gap / r_out).clamp(0.0, 1.0).asin();
                    let a_out0_deg = rad_to_deg(alpha_out);
                    let a_out1_deg = 90.0 - a_out0_deg;

                    let has_inner_arc = r_in > 0.0 && half_gap < r_in * (0.5_f64).sqrt();
                    let a_in0_deg = if has_inner_arc {
                        rad_to_deg((half_gap / r_in).clamp(0.0, 1.0).asin())
                    } else {
                        45.0
                    };
                    let a_in1_deg = 90.0 - a_in0_deg;

                    for q in 0..4 {
                        let base_deg = rotation + (q as f64) * 90.0;
                        let o0 = base_deg + a_out0_deg;
                        let o1 = base_deg + a_out1_deg;
                        let p_out0 = Vec2d::new(
                            center.x + deg_to_rad(o0).cos() * r_out,
                            center.y + deg_to_rad(o0).sin() * r_out,
                        );
                        let p_out1 = Vec2d::new(
                            center.x + deg_to_rad(o1).cos() * r_out,
                            center.y + deg_to_rad(o1).sin() * r_out,
                        );
                        if has_inner_arc {
                            let i0 = base_deg + a_in0_deg;
                            let i1 = base_deg + a_in1_deg;
                            let p_in0 = Vec2d::new(
                                center.x + deg_to_rad(i0).cos() * r_in,
                                center.y + deg_to_rad(i0).sin() * r_in,
                            );
                            let p_in1 = Vec2d::new(
                                center.x + deg_to_rad(i1).cos() * r_in,
                                center.y + deg_to_rad(i1).sin() * r_in,
                            );
                            let el = [
                                GerberDrawElement::Arc {
                                    center,
                                    start_degrees: o0,
                                    end_degrees: o1,
                                    radius: r_out,
                                },
                                GerberDrawElement::Line {
                                    start: p_out1,
                                    end: p_in1,
                                },
                                GerberDrawElement::Arc {
                                    center,
                                    start_degrees: i1,
                                    end_degrees: i0,
                                    radius: r_in,
                                },
                                GerberDrawElement::Line {
                                    start: p_in0,
                                    end: p_out0,
                                },
                            ];
                            drawer.fill_elements(&el, polarity, net)?;
                        } else {
                            let corner_rad = deg_to_rad(base_deg + 45.0);
                            let corner_dist = half_gap * 2.0_f64.sqrt();
                            let corner = Vec2d::new(
                                center.x + corner_rad.cos() * corner_dist,
                                center.y + corner_rad.sin() * corner_dist,
                            );
                            let el = [
                                GerberDrawElement::Arc {
                                    center,
                                    start_degrees: o0,
                                    end_degrees: o1,
                                    radius: r_out,
                                },
                                GerberDrawElement::Line {
                                    start: p_out1,
                                    end: corner,
                                },
                                GerberDrawElement::Line {
                                    start: corner,
                                    end: p_out0,
                                },
                            ];
                            drawer.fill_elements(&el, polarity, net)?;
                        }
                    }
                }
                GerberApertureType::MacroOutline => {
                    if m.parameters.len() < OUTLINE_NUM_PARAMETERS {
                        return Err(GerberErrorCode::BadParameterCount);
                    }
                    let polarity = resolve_polarity(m.parameters[OUTLINE_EXPOSURE]);
                    let mut pts = Vec::new();
                    self.get_aperture_points(m, net.end, &mut pts)?;
                    let mut el = Vec::new();
                    for w in pts.windows(2) {
                        el.push(GerberDrawElement::Line {
                            start: w[0],
                            end: w[1],
                        });
                    }
                    if !el.is_empty() {
                        drawer.fill_elements(&el, polarity, net)?;
                    }
                }
                GerberApertureType::MacroPolygon => {
                    if m.parameters.len() < POLYGON_NUM_PARAMETERS {
                        return Err(GerberErrorCode::BadParameterCount);
                    }
                    let polarity = resolve_polarity(m.parameters[POLYGON_EXPOSURE]);
                    let mut pts = Vec::new();
                    self.get_aperture_points(m, net.end, &mut pts)?;
                    if pts.len() >= 3 {
                        let mut el = Vec::with_capacity(pts.len());
                        for i in 0..pts.len() {
                            el.push(GerberDrawElement::Line {
                                start: pts[i],
                                end: pts[(i + 1) % pts.len()],
                            });
                        }
                        drawer.fill_elements(&el, polarity, net)?;
                    }
                }
                GerberApertureType::MacroLine20
                | GerberApertureType::MacroLine21
                | GerberApertureType::MacroLine22 => {
                    let min_p = match m.aperture_type {
                        GerberApertureType::MacroLine20 => LINE_20_NUM_PARAMETERS,
                        GerberApertureType::MacroLine21 => LINE_21_NUM_PARAMETERS,
                        _ => LINE_22_NUM_PARAMETERS,
                    };
                    if m.parameters.len() < min_p {
                        return Err(GerberErrorCode::BadParameterCount);
                    }
                    let polarity = resolve_polarity(m.parameters[0]);
                    let mut pts = Vec::new();
                    self.get_aperture_points(m, net.end, &mut pts)?;
                    if pts.len() == 4 {
                        let el = [
                            GerberDrawElement::Line {
                                start: pts[0],
                                end: pts[1],
                            },
                            GerberDrawElement::Line {
                                start: pts[1],
                                end: pts[2],
                            },
                            GerberDrawElement::Line {
                                start: pts[2],
                                end: pts[3],
                            },
                            GerberDrawElement::Line {
                                start: pts[3],
                                end: pts[0],
                            },
                        ];
                        drawer.fill_elements(&el, polarity, net)?;
                    }
                }
                _ => return Err(GerberErrorCode::InvalidApertureType),
            }
        }
        Ok(())
    }

    fn draw_single_net(
        &self,
        target_drawer: &mut dyn GerberDraw,
        nets: &[GerberNet],
        net_index: usize,
        depth: usize,
    ) -> GerberResult {
        let net = &nets[net_index];
        if net.hidden || net.aperture_state == GerberApertureState::Off {
            return Ok(());
        }
        let pol = self.level_polarity(net);
        let aperture = self.image.apertures.get(&net.aperture);

        match net.interpolation_method {
            GerberInterpolation::RegionStart => {
                self.fill_region_path(target_drawer, nets, net_index, pol)?;
            }
            _ => {
                if let Some(ap) = aperture {
                    match net.aperture_state {
                        GerberApertureState::Off => {}
                        GerberApertureState::Flash => {
                            if ap.aperture_type == GerberApertureType::Block {
                                let ns = self.image.net_states.get(net.net_state_idx);
                                let mut m = ns
                                    .map(make_object_linear_matrix)
                                    .unwrap_or_else(Matrix::identity);
                                m = Matrix::multiply(&m, &Matrix::translate(net.end));
                                let flip_pol = pol == GerberPolarity::Clear;
                                let mut adapter = TransformDrawAdapter::new(
                                    target_drawer,
                                    m,
                                    flip_pol,
                                    Some(net.clone()),
                                );
                                self.draw_nets(&mut adapter, &ap.block_nets, depth + 1)?;
                                return Ok(());
                            }

                            let ns = self.image.net_states.get(net.net_state_idx);
                            if let Some(ns) = ns
                                && has_object_transform(ns)
                            {
                                let mut m = Matrix::translate(net.end.negate());
                                m = Matrix::multiply(&m, &make_object_linear_matrix(ns));
                                m = Matrix::multiply(&m, &Matrix::translate(net.end));
                                let mut adapter =
                                    TransformDrawAdapter::new(target_drawer, m, false, None);
                                self.draw_flash_aperture(&mut adapter, net, ap)?;
                            } else {
                                self.draw_flash_aperture(target_drawer, net, ap)?;
                            }
                        }
                        GerberApertureState::On => match net.interpolation_method {
                            GerberInterpolation::Linear => {
                                if !ap.parameters.is_empty() {
                                    match ap.aperture_type {
                                        GerberApertureType::Circle => {
                                            self.draw_linear_circle(target_drawer, net, ap)?;
                                        }
                                        GerberApertureType::Rectangle => {
                                            self.draw_linear_rectangle(target_drawer, net, ap)?;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            GerberInterpolation::ClockwiseCircular
                            | GerberInterpolation::CounterclockwiseCircular
                                if !ap.parameters.is_empty() =>
                            {
                                self.draw_arc(target_drawer, net, ap.parameters[0])?;
                            }
                            _ => {}
                        },
                    }
                }
            }
        }
        Ok(())
    }

    fn draw_flash_aperture(
        &self,
        drawer: &mut dyn GerberDraw,
        net: &GerberNet,
        ap: &GerberAperture,
    ) -> GerberResult {
        match ap.aperture_type {
            GerberApertureType::Circle => {
                if ap.parameters.is_empty() {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let radius = (ap.parameters[0] as f32 as f64) * 0.5;
                let hole = ap.parameters.get(1).copied().unwrap_or(0.0);
                self.draw_circle(drawer, net, net.end, radius, hole)?;
            }
            GerberApertureType::Rectangle => {
                if ap.parameters.len() < 2 {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let p0 = ap.parameters[0] as f32 as f64;
                let p1 = ap.parameters[1] as f32 as f64;
                let hole = ap.parameters.get(2).copied().unwrap_or(0.0);
                let rect = Rect::new(-p0 * 0.5, -p1 * 0.5, p0 * 0.5, p1 * 0.5);
                self.draw_rectangle(drawer, net, rect, hole)?;
            }
            GerberApertureType::Oval => {
                if ap.parameters.len() < 2 {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let w = ap.parameters[0] as f32 as f64;
                let h = ap.parameters[1] as f32 as f64;
                let hole = ap.parameters.get(2).copied().unwrap_or(0.0);
                self.draw_capsule(drawer, net, w, h, hole)?;
            }
            GerberApertureType::Polygon => {
                if ap.parameters.len() < 2 {
                    return Err(GerberErrorCode::BadParameterCount);
                }
                let p0 = ap.parameters[0];
                let p1 = ap.parameters[1] as i32;
                let p2 = ap.parameters.get(2).copied().unwrap_or(0.0);
                let hole = ap.parameters.get(3).copied().unwrap_or(0.0);
                self.fill_polygon(drawer, net, p0, p1, p2, hole)?;
            }
            GerberApertureType::Macro => {
                self.draw_macro(drawer, net, ap)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn draw_nets(
        &self,
        drawer: &mut dyn GerberDraw,
        nets: &[GerberNet],
        depth: usize,
    ) -> GerberResult {
        const MAX_BLOCK_DRAW_DEPTH: usize = 16;
        if depth > MAX_BLOCK_DRAW_DEPTH {
            return Err(GerberErrorCode::OutOfRange);
        }

        let next_net_index = |mut cur: usize| -> usize {
            if nets[cur].interpolation_method == GerberInterpolation::RegionStart {
                while cur < nets.len() {
                    if nets[cur].interpolation_method == GerberInterpolation::RegionEnd {
                        break;
                    }
                    cur += 1;
                }
            }
            cur + 1
        };

        let mut net_index = 0;
        while net_index < nets.len() {
            let lvl = self.image.levels.get(nets[net_index].level_idx);
            if let Some(lvl) = lvl
                && lvl.sr_group_id != 0
            {
                let group_id = lvl.sr_group_id;
                let nx = (lvl.step_and_repeat.pos.x as i32).max(1);
                let ny = (lvl.step_and_repeat.pos.y as i32).max(1);
                let dx = lvl.step_and_repeat.distance.x;
                let dy = lvl.step_and_repeat.distance.y;

                let mut group_end = net_index;
                while group_end < nets.len()
                    && self
                        .image
                        .levels
                        .get(nets[group_end].level_idx)
                        .is_some_and(|l| l.sr_group_id == group_id)
                {
                    group_end = next_net_index(group_end);
                }

                const MAX_SR_INSTANCES: i64 = 100_000;
                if (nx as i64) * (ny as i64) > MAX_SR_INSTANCES {
                    return Err(GerberErrorCode::OutOfRange);
                }

                for ix in 0..nx {
                    for iy in 0..ny {
                        if ix == 0 && iy == 0 {
                            let mut k = net_index;
                            while k < group_end {
                                self.draw_single_net(drawer, nets, k, depth)?;
                                k = next_net_index(k);
                            }
                        } else {
                            let mut sr_adapter = TransformDrawAdapter::new(
                                drawer,
                                Matrix::translate(Vec2d::new(ix as f64 * dx, iy as f64 * dy)),
                                false,
                                None,
                            );
                            let mut k = net_index;
                            while k < group_end {
                                self.draw_single_net(&mut sr_adapter, nets, k, depth)?;
                                k = next_net_index(k);
                            }
                        }
                    }
                }
                net_index = group_end;
                continue;
            }

            self.draw_single_net(drawer, nets, net_index, depth)?;
            net_index = next_net_index(net_index);
        }

        Ok(())
    }
}
