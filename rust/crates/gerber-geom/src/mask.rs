use std::f64::consts::PI;

use gerber_lib::Rect;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_triangle::float::triangulatable::Triangulatable;

use crate::types::*;

/// Extracts closed 2D polygon contours from SDF primitives and pick contours, suitable for
/// boolean operations (board outline hull extraction, drill hole extraction, 3D extrusion).
pub fn collect_solid_contours(
    sdf_primitives: &[SdfPrimitive],
    pick_contours: &[PickContour],
    pick_segments: &[ContourSegment],
    dev_mm: f64,
) -> Vec<Vec<[f64; 2]>> {
    collect_solid_contours_ex(sdf_primitives, pick_contours, pick_segments, dev_mm, 10.0, None)
}

/// Dual-criterion contour extraction enforcing BOTH a maximum chord deviation (`dev_mm`) and a
/// maximum angular step (`max_angle_deg`), plus optional spatial culling against `clip_rect`
/// so zoomed-in LOD builds skip primitives outside the visible region before tessellating.
pub fn collect_solid_contours_ex(
    sdf_primitives: &[SdfPrimitive],
    pick_contours: &[PickContour],
    pick_segments: &[ContourSegment],
    dev_mm: f64,
    max_angle_deg: f64,
    clip_rect: Option<Rect>,
) -> Vec<Vec<[f64; 2]>> {
    let max_angle_rad = max_angle_deg.clamp(0.5, 45.0).to_radians();
    let arc_steps = |r: f64, span_rad: f64| -> usize {
        let abs_span = span_rad.abs();
        let chord_steps = if dev_mm > 0.0 && r > dev_mm {
            let cos_v = (1.0 - dev_mm / r).clamp(-1.0, 1.0);
            let step_rad = 2.0 * cos_v.acos();
            if step_rad > 1e-6 {
                (abs_span / step_rad).ceil() as usize
            } else {
                8
            }
        } else {
            8
        };
        let angle_steps = (abs_span / max_angle_rad).ceil() as usize;
        let min_steps = if abs_span >= 1.99 * PI { 16 } else { 2 };
        chord_steps.max(angle_steps).clamp(min_steps, 4096)
    };

    let overlaps_clip = |min_x: f64, min_y: f64, max_x: f64, max_y: f64| -> bool {
        let Some(roi) = clip_rect else {
            return true;
        };
        const PAD: f64 = 0.02;
        !(max_x < roi.min_pos.x - PAD
            || min_x > roi.max_pos.x + PAD
            || max_y < roi.min_pos.y - PAD
            || min_y > roi.max_pos.y + PAD)
    };

    let mut contours: Vec<Vec<[f64; 2]>> = Vec::new();

    for prim in sdf_primitives {
        if prim.is_clear != 0 {
            continue;
        }
        match prim.prim_type {
            SDF_CIRCLE | SDF_RING => {
                let cx = prim.p0[0] as f64;
                let cy = prim.p0[1] as f64;
                let r = prim.param0 as f64;
                if r <= 0.0 || !overlaps_clip(cx - r, cy - r, cx + r, cy + r) {
                    continue;
                }
                let steps = arc_steps(r, 2.0 * PI);
                let mut path = Vec::with_capacity(steps);
                for k in 0..steps {
                    let a = 2.0 * PI * (k as f64) / (steps as f64);
                    path.push([cx + a.cos() * r, cy + a.sin() * r]);
                }
                contours.push(path);
            }
            SDF_CAPSULE => {
                let x0 = prim.p0[0] as f64;
                let y0 = prim.p0[1] as f64;
                let x1 = prim.p1[0] as f64;
                let y1 = prim.p1[1] as f64;
                let r = prim.param0 as f64;
                if r <= 0.0
                    || !overlaps_clip(x0.min(x1) - r, y0.min(y1) - r, x0.max(x1) + r, y0.max(y1) + r)
                {
                    continue;
                }
                let ang = (y1 - y0).atan2(x1 - x0);
                let steps = arc_steps(r, PI);
                let mut path = Vec::with_capacity(steps * 2 + 2);
                for k in 0..=steps {
                    let a = (ang - PI * 0.5) + PI * (k as f64) / (steps as f64);
                    path.push([x1 + a.cos() * r, y1 + a.sin() * r]);
                }
                for k in 0..=steps {
                    let a = (ang + PI * 0.5) + PI * (k as f64) / (steps as f64);
                    path.push([x0 + a.cos() * r, y0 + a.sin() * r]);
                }
                contours.push(path);
            }
            SDF_ARC_STROKE => {
                let cx = prim.p0[0] as f64;
                let cy = prim.p0[1] as f64;
                let rad = prim.param0 as f64;
                let hw = prim.param1 as f64;
                let reach = rad + hw;
                if !overlaps_clip(cx - reach, cy - reach, cx + reach, cy + reach) {
                    continue;
                }
                let mid = (prim.p1[1] as f64).atan2(prim.p1[0] as f64);
                let half = (prim.param3 as f64).atan2(prim.param2 as f64);
                let a0 = mid - half;
                let a1 = mid + half;
                let outer_steps = arc_steps(rad + hw, 2.0 * half);
                let cap_steps = arc_steps(hw.max(1e-4), PI);
                let mut path = Vec::new();
                for k in 0..=outer_steps {
                    let a = a0 + (a1 - a0) * (k as f64) / (outer_steps as f64);
                    path.push([cx + a.cos() * (rad + hw), cy + a.sin() * (rad + hw)]);
                }
                let ex = cx + a1.cos() * rad;
                let ey = cy + a1.sin() * rad;
                for k in 1..cap_steps {
                    let a = a1 + PI * (k as f64) / (cap_steps as f64);
                    path.push([ex + a.cos() * hw, ey + a.sin() * hw]);
                }
                let inner_r = (rad - hw).max(0.0);
                if inner_r > 0.0 {
                    for k in 0..=outer_steps {
                        let a = a1 + (a0 - a1) * (k as f64) / (outer_steps as f64);
                        path.push([cx + a.cos() * inner_r, cy + a.sin() * inner_r]);
                    }
                }
                let sx = cx + a0.cos() * rad;
                let sy = cy + a0.sin() * rad;
                for k in 1..cap_steps {
                    let a = (a0 - PI) + PI * (k as f64) / (cap_steps as f64);
                    path.push([sx + a.cos() * hw, sy + a.sin() * hw]);
                }
                contours.push(path);
            }
            _ => {}
        }
    }

    for c in pick_contours {
        if !overlaps_clip(c.bounds.min_pos.x, c.bounds.min_pos.y, c.bounds.max_pos.x, c.bounds.max_pos.y) {
            continue;
        }
        let segs = &pick_segments[c.seg_first as usize..(c.seg_first + c.seg_count) as usize];
        let mut path = Vec::new();
        for s in segs {
            if !s.is_arc {
                path.push([s.p0.x, s.p0.y]);
            } else {
                let steps = arc_steps(s.radius, s.end_rad - s.start_rad);
                for k in 0..steps {
                    let a = s.start_rad + (s.end_rad - s.start_rad) * (k as f64) / (steps as f64);
                    path.push([s.center.x + a.cos() * s.radius, s.center.y + a.sin() * s.radius]);
                }
            }
        }
        if path.len() >= 3 {
            contours.push(path);
        }
    }

    contours
}

/// Extracts the filled outer hull polygon(s) of a board outline layer.
pub fn extract_outline_hull_contours(
    sdf_primitives: &[SdfPrimitive],
    pick_contours: &[PickContour],
    pick_segments: &[ContourSegment],
) -> Vec<Vec<[f64; 2]>> {
    extract_outline_hull_contours_ex(sdf_primitives, pick_contours, pick_segments, 0.002, 7.5)
}

/// Extracts the filled outer hull polygon(s) of a board outline layer with explicit chord and
/// angular tolerances so rounded board corners stay smooth at any zoom.
pub fn extract_outline_hull_contours_ex(
    sdf_primitives: &[SdfPrimitive],
    pick_contours: &[PickContour],
    pick_segments: &[ContourSegment],
    dev_mm: f64,
    max_angle_deg: f64,
) -> Vec<Vec<[f64; 2]>> {
    let contours = collect_solid_contours_ex(
        sdf_primitives,
        pick_contours,
        pick_segments,
        dev_mm,
        max_angle_deg,
        None,
    );
    if contours.is_empty() {
        return Vec::new();
    }

    let empty_clip: Vec<Vec<[f64; 2]>> = Vec::new();
    let union_shapes = contours.overlay_as::<i64>(&empty_clip, OverlayRule::Subject, FillRule::NonZero);

    let mut outers: Vec<Vec<[f64; 2]>> = Vec::new();
    for shape in union_shapes {
        if let Some(outer) = shape.into_iter().next()
            && outer.len() >= 3
        {
            outers.push(outer);
        }
    }
    outers
}

/// Given board outline SDF primitives and contours, builds a triangulated union hull mask
/// used for rendering inverted layers (e.g. soldermask).
pub fn build_outline_mask(
    sdf_primitives: &[SdfPrimitive],
    pick_contours: &[PickContour],
    pick_segments: &[ContourSegment],
) -> SolidShape {
    let outers: Vec<Vec<Vec<[f64; 2]>>> =
        extract_outline_hull_contours(sdf_primitives, pick_contours, pick_segments)
            .into_iter()
            .map(|outer| vec![outer])
            .collect();

    if outers.is_empty() {
        return SolidShape::default();
    }

    let tri = outers.as_slice().triangulate_as::<i64>().to_triangulation::<u32>();
    SolidShape {
        vertices: tri
            .points
            .into_iter()
            .map(|p| VertexSolid {
                x: p[0] as f32,
                y: p[1] as f32,
            })
            .collect(),
        indices: tri.indices,
    }
}
