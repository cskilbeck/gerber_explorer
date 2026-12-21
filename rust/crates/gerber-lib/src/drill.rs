use crate::aperture::GerberAperture;
use crate::enums::*;
use crate::error::GerberResult;
use crate::math::{Rect, Vec2d};
use crate::parser::GerberFile;
use crate::types::GerberNet;

fn parse_int(line: &str, pos: &mut usize) -> i32 {
    let bytes = line.as_bytes();
    let mut value: i64 = 0;
    let mut negative = false;
    if *pos < bytes.len() && (bytes[*pos] == b'-' || bytes[*pos] == b'+') {
        negative = bytes[*pos] == b'-';
        *pos += 1;
    }
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        if value < 100_000_000 {
            value = value * 10 + (bytes[*pos] - b'0') as i64;
        }
        *pos += 1;
    }
    if negative {
        -(value as i32)
    } else {
        value as i32
    }
}

fn parse_digits<'a>(line: &'a str, pos: &mut usize) -> &'a str {
    let bytes = line.as_bytes();
    let start = *pos;
    let mut seen_dot = false;
    if *pos < bytes.len() && (bytes[*pos] == b'-' || bytes[*pos] == b'+') {
        *pos += 1;
    }
    while *pos < bytes.len() {
        let c = bytes[*pos];
        if c.is_ascii_digit() {
            *pos += 1;
        } else if c == b'.' && !seen_dot {
            seen_dot = true;
            *pos += 1;
        } else {
            break;
        }
    }
    &line[start..*pos]
}

fn parse_prefix_f64(s: &str) -> Option<f64> {
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut seen_dot = false;
    let mut seen_digit = false;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_digit() {
            seen_digit = true;
            i += 1;
        } else if c == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
        } else {
            break;
        }
    }
    if !seen_digit {
        return None;
    }
    let v: f64 = s[..i].parse().ok()?;
    if v.is_finite() { Some(v) } else { None }
}

fn convert_coordinate(
    digits: &str,
    total_places: i32,
    trailing_zero_suppression: bool,
    unit_scale: f64,
    decimal_divisor: f64,
) -> f64 {
    if digits.is_empty() {
        return 0.0;
    }
    if digits.contains('.') {
        return digits
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v * unit_scale)
            .unwrap_or(0.0);
    }

    let mut negative = false;
    let mut raw = digits;
    if let Some(rest) = raw.strip_prefix('-') {
        negative = true;
        raw = rest;
    } else if let Some(rest) = raw.strip_prefix('+') {
        raw = rest;
    }

    let mut value: i64 = 0;
    for b in raw.bytes() {
        if b.is_ascii_digit() {
            if value > (i64::MAX - 9) / 10 {
                break;
            }
            value = value * 10 + (b - b'0') as i64;
        }
    }

    if !trailing_zero_suppression {
        let max_pad = total_places.min(12);
        for _ in (raw.len() as i32)..max_pad {
            if value > i64::MAX / 10 {
                break;
            }
            value *= 10;
        }
    }

    let result = (value as f64) / decimal_divisor * unit_scale;
    if negative { -result } else { result }
}

impl GerberFile {
    pub fn detect_excellon(&self) -> bool {
        let data = &self.reader.data;
        let mut pos = 0;
        while pos < data.len() {
            let c = data[pos];
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | 0xEF | 0xBB | 0xBF) {
                pos += 1;
                continue;
            }
            if c == b';' {
                while pos < data.len() && data[pos] != b'\n' {
                    pos += 1;
                }
                continue;
            }
            break;
        }
        pos + 2 < data.len() && &data[pos..pos + 3] == b"M48"
    }

    pub(crate) fn parse_drill_file(&mut self) -> GerberResult {
        self.image.file_type = GerberFileType::Drill;

        let mut in_header = false;
        let mut current_tool: i32 = 0;
        let mut prev_x: f64 = 0.0;
        let mut prev_y: f64 = 0.0;
        let mut integer_places: i32 = 2;
        let mut decimal_places: i32 = 4;
        let mut units_inch = true;
        let mut trailing_zero_suppression = false;
        let mut format_explicit = false;

        let mut unit_scale: f64 = 25.4;
        let mut decimal_divisor: f64 = 10_000.0;

        let mut routing = false;
        let mut route_mode: i32 = 5;
        let mut route_start_x: f64 = 0.0;
        let mut route_start_y: f64 = 0.0;

        let mut entity_id: i32 = 0;

        let update_derived = |units_inch: bool,
                              format_explicit: bool,
                              integer_places: &mut i32,
                              decimal_places: &mut i32,
                              unit_scale: &mut f64,
                              decimal_divisor: &mut f64| {
            *unit_scale = if units_inch { 25.4 } else { 1.0 };
            if !format_explicit {
                if units_inch {
                    *integer_places = 2;
                    *decimal_places = 4;
                } else {
                    *integer_places = 3;
                    *decimal_places = 3;
                }
            }
            *decimal_divisor = 10_f64.powi(*decimal_places);
        };

        while !self.reader.eof() {
            let line_owned = String::from_utf8_lossy(self.reader.read_line()).into_owned();
            let mut line = line_owned.trim_start_matches([' ', '\t']);

            if line.is_empty() {
                continue;
            }

            if line.starts_with("M48") {
                in_header = true;
                continue;
            }
            if line.starts_with('%') || line.starts_with("M95") {
                in_header = false;
                continue;
            }
            if line.starts_with("M30") || line.starts_with("M00") {
                break;
            }
            if line.starts_with("M15") {
                routing = true;
                route_start_x = prev_x;
                route_start_y = prev_y;
                continue;
            }
            if line.starts_with("M16") {
                routing = false;
                continue;
            }
            if line.starts_with("M17") {
                continue;
            }

            if line.starts_with(';') {
                self.comments.push(line.to_owned());
                if let Some(ff) = line.find("FILE_FORMAT=") {
                    let mut pos = ff + 12;
                    let i_part = parse_int(line, &mut pos);
                    if pos < line.len() && line.as_bytes()[pos] == b':' {
                        pos += 1;
                        let d_part = parse_int(line, &mut pos);
                        if i_part > 0
                            && d_part > 0
                            && i_part <= 9
                            && d_part <= 9
                            && (i_part + d_part) <= 12
                        {
                            integer_places = i_part;
                            decimal_places = d_part;
                            format_explicit = true;
                            decimal_divisor = 10_f64.powi(decimal_places);
                        }
                    }
                }
                continue;
            }

            if in_header {
                if line.starts_with("INCH") {
                    units_inch = true;
                    trailing_zero_suppression = line.contains("TZ");
                    update_derived(
                        units_inch,
                        format_explicit,
                        &mut integer_places,
                        &mut decimal_places,
                        &mut unit_scale,
                        &mut decimal_divisor,
                    );
                    continue;
                }
                if line.starts_with("METRIC") {
                    units_inch = false;
                    trailing_zero_suppression = line.contains("TZ");
                    update_derived(
                        units_inch,
                        format_explicit,
                        &mut integer_places,
                        &mut decimal_places,
                        &mut unit_scale,
                        &mut decimal_divisor,
                    );
                    continue;
                }

                if line.starts_with('T')
                    && line.len() > 1
                    && line.as_bytes()[1].is_ascii_digit()
                {
                    let mut pos = 1;
                    let tool_num = parse_int(line, &mut pos);
                    if let Some(c_rel) = line[pos..].find('C') {
                        let diam_str = &line[pos + c_rel + 1..];
                        if let Some(d) = parse_prefix_f64(diam_str)
                            && d >= 0.0
                        {
                            let mut aperture = GerberAperture {
                                aperture_type: GerberApertureType::Circle,
                                aperture_number: tool_num,
                                unit: if units_inch {
                                    GerberUnit::Inch
                                } else {
                                    GerberUnit::Millimeter
                                },
                                ..Default::default()
                            };
                            aperture.parameters.push(d * unit_scale);
                            self.image.apertures.insert(tool_num, aperture);
                        }
                    }
                    continue;
                }
                continue;
            }

            let total_places = integer_places + decimal_places;

            if line.starts_with('T')
                && line.len() > 1
                && line.as_bytes()[1].is_ascii_digit()
            {
                let mut pos = 1;
                current_tool = parse_int(line, &mut pos);
                if let Some(c_rel) = line[pos..].find('C') {
                    let diam_str = &line[pos + c_rel + 1..];
                    if let Some(d) = parse_prefix_f64(diam_str)
                        && d >= 0.0
                    {
                        let mut aperture = GerberAperture {
                            aperture_type: GerberApertureType::Circle,
                            aperture_number: current_tool,
                            unit: if units_inch {
                                GerberUnit::Inch
                            } else {
                                GerberUnit::Millimeter
                            },
                            ..Default::default()
                        };
                        aperture.parameters.push(d * unit_scale);
                        self.image.apertures.insert(current_tool, aperture);
                    }
                }
                if !line[pos..].contains('X') && !line[pos..].contains('Y') {
                    continue;
                }
                line = &line[pos..];
            }

            let has_coords = line.contains('X') || line.contains('Y');
            let mut pos = 0;
            let mut g_code = -1;
            if line.as_bytes()[pos] == b'G' {
                pos += 1;
                g_code = parse_int(line, &mut pos);
                if matches!(g_code, 0 | 1 | 5) {
                    route_mode = g_code;
                }
            }
            if !has_coords {
                continue;
            }

            let mut x_mm = prev_x;
            let mut y_mm = prev_y;

            let g85_pos = line[pos..].find("G85").map(|i| pos + i);
            let coord_end = g85_pos.unwrap_or(line.len());

            let bytes = line.as_bytes();
            for (i, &b) in bytes.iter().enumerate().take(coord_end).skip(pos) {
                if b == b'X' {
                    let mut dpos = i + 1;
                    let digits = parse_digits(line, &mut dpos);
                    x_mm = convert_coordinate(
                        digits,
                        total_places,
                        trailing_zero_suppression,
                        unit_scale,
                        decimal_divisor,
                    );
                } else if b == b'Y' {
                    let mut dpos = i + 1;
                    let digits = parse_digits(line, &mut dpos);
                    y_mm = convert_coordinate(
                        digits,
                        total_places,
                        trailing_zero_suppression,
                        unit_scale,
                        decimal_divisor,
                    );
                }
            }

            let radius = self
                .image
                .apertures
                .get(&current_tool)
                .and_then(|a| a.parameters.first().copied())
                .map(|d| d * 0.5)
                .unwrap_or(0.0);

            if let Some(g85_idx) = g85_pos {
                let mut x2_mm = x_mm;
                let mut y2_mm = y_mm;
                for (i, &b) in bytes.iter().enumerate().skip(g85_idx + 3) {
                    if b == b'X' {
                        let mut dpos = i + 1;
                        let digits = parse_digits(line, &mut dpos);
                        x2_mm = convert_coordinate(
                            digits,
                            total_places,
                            trailing_zero_suppression,
                            unit_scale,
                            decimal_divisor,
                        );
                    } else if b == b'Y' {
                        let mut dpos = i + 1;
                        let digits = parse_digits(line, &mut dpos);
                        y2_mm = convert_coordinate(
                            digits,
                            total_places,
                            trailing_zero_suppression,
                            unit_scale,
                            decimal_divisor,
                        );
                    }
                }
                self.add_entity();
                entity_id += 1;
                let bb = Rect::new(
                    x_mm.min(x2_mm) - radius,
                    y_mm.min(y2_mm) - radius,
                    x_mm.max(x2_mm) + radius,
                    y_mm.max(y2_mm) + radius,
                );
                let net = GerberNet {
                    start: Vec2d::new(x_mm, y_mm),
                    end: Vec2d::new(x2_mm, y2_mm),
                    bounding_box: bb,
                    aperture: current_tool,
                    aperture_state: GerberApertureState::On,
                    interpolation_method: GerberInterpolation::Linear,
                    entity_id,
                    level_idx: self.state.level_idx,
                    net_state_idx: self.state.net_state_idx,
                    ..Default::default()
                };
                self.image.nets.push(net);
                self.update_image_bounds(&bb, 0.0, 0.0);
            } else if routing && (g_code == 1 || (g_code == -1 && route_mode == 1)) {
                self.add_entity();
                entity_id += 1;
                let bb = Rect::new(
                    route_start_x.min(x_mm) - radius,
                    route_start_y.min(y_mm) - radius,
                    route_start_x.max(x_mm) + radius,
                    route_start_y.max(y_mm) + radius,
                );
                let net = GerberNet {
                    start: Vec2d::new(route_start_x, route_start_y),
                    end: Vec2d::new(x_mm, y_mm),
                    bounding_box: bb,
                    aperture: current_tool,
                    aperture_state: GerberApertureState::On,
                    interpolation_method: GerberInterpolation::Linear,
                    entity_id,
                    level_idx: self.state.level_idx,
                    net_state_idx: self.state.net_state_idx,
                    ..Default::default()
                };
                self.image.nets.push(net);
                self.update_image_bounds(&bb, 0.0, 0.0);
                route_start_x = x_mm;
                route_start_y = y_mm;
            } else if g_code == 0 {
                if routing {
                    route_start_x = x_mm;
                    route_start_y = y_mm;
                }
            } else if !routing {
                self.add_entity();
                entity_id += 1;
                let bb = Rect::new(
                    x_mm - radius,
                    y_mm - radius,
                    x_mm + radius,
                    y_mm + radius,
                );
                let net = GerberNet {
                    start: Vec2d::new(x_mm, y_mm),
                    end: Vec2d::new(x_mm, y_mm),
                    bounding_box: bb,
                    aperture: current_tool,
                    aperture_state: GerberApertureState::Flash,
                    interpolation_method: GerberInterpolation::Linear,
                    entity_id,
                    level_idx: self.state.level_idx,
                    net_state_idx: self.state.net_state_idx,
                    ..Default::default()
                };
                self.image.nets.push(net);
                self.update_image_bounds(&bb, 0.0, 0.0);
            }

            prev_x = x_mm;
            prev_y = y_mm;
        }

        Ok(())
    }
}
