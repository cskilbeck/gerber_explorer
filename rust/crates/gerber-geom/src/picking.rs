use gerber_lib::{Rect, Vec2d, Vec2f, line_intersects_rect};

use crate::types::*;

/// Exact CPU SDF evaluation matching the GPU `sdf.wgsl` shader.
pub fn eval_sdf_cpu(prim: &SdfPrimitive, p: Vec2d) -> f64 {
    let px = p.x;
    let py = p.y;
    let p0x = prim.p0[0] as f64;
    let p0y = prim.p0[1] as f64;

    match prim.prim_type {
        SDF_CIRCLE => {
            let dx = px - p0x;
            let dy = py - p0y;
            (dx * dx + dy * dy).sqrt() - prim.param0 as f64
        }
        SDF_CAPSULE => {
            let pax = px - p0x;
            let pay = py - p0y;
            let bax = prim.p1[0] as f64 - p0x;
            let bay = prim.p1[1] as f64 - p0y;
            let denom = bax * bax + bay * bay;
            let h = if denom > 0.0 {
                ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dx = pax - bax * h;
            let dy = pay - bay * h;
            (dx * dx + dy * dy).sqrt() - prim.param0 as f64
        }
        SDF_ARC_STROKE => {
            let rx = px - p0x;
            let ry = py - p0y;
            let mx = prim.p1[0] as f64;
            let my = prim.p1[1] as f64;
            let tx = -my;
            let ty = mx;
            let qx = rx * mx + ry * my;
            let qy = (rx * tx + ry * ty).abs();
            let r = prim.param0 as f64;
            let scx = prim.param2 as f64;
            let scy = prim.param3 as f64;
            let d = if qx * scy > qy * scx {
                ((qx * qx + qy * qy).sqrt() - r).abs()
            } else {
                let ex = qx - r * scx;
                let ey = qy - r * scy;
                (ex * ex + ey * ey).sqrt()
            };
            d - prim.param1 as f64
        }
        SDF_RING => {
            let dx = px - p0x;
            let dy = py - p0y;
            let dist = (dx * dx + dy * dy).sqrt();
            (dist - prim.param0 as f64).max(prim.param1 as f64 - dist)
        }
        _ => 1e30,
    }
}

fn point_in_triangle(p: Vec2d, a: Vec2d, b: Vec2d, c: Vec2d) -> bool {
    let cross2 = |u: Vec2d, v: Vec2d, w: Vec2d| (v.x - u.x) * (w.y - u.y) - (v.y - u.y) * (w.x - u.x);
    let c1 = cross2(a, b, p);
    let c2 = cross2(b, c, p);
    let c3 = cross2(c, a, p);
    let has_neg = c1 < 0.0 || c2 < 0.0 || c3 < 0.0;
    let has_pos = c1 > 0.0 || c2 > 0.0 || c3 > 0.0;
    !(has_neg && has_pos)
}

/// Exact nonzero winding test for a closed contour of lines + <= 90 deg circular sub-arcs.
pub fn point_in_contour(segs: &[ContourSegment], pt: Vec2d) -> bool {
    if segs.is_empty() {
        return false;
    }
    let mut winding: i32 = 0;

    for s in segs {
        let a = s.p0;
        let b = s.p1;
        if a.y <= pt.y {
            if b.y > pt.y {
                let is_left = (b.x - a.x) * (pt.y - a.y) - (pt.x - a.x) * (b.y - a.y);
                if is_left > 0.0 {
                    winding += 1;
                }
            }
        } else if b.y <= pt.y {
            let is_left = (b.x - a.x) * (pt.y - a.y) - (pt.x - a.x) * (b.y - a.y);
            if is_left < 0.0 {
                winding -= 1;
            }
        }

        if s.is_arc && s.radius > 0.0 {
            let sweep = s.end_rad - s.start_rad;
            if sweep.abs() > 1e-9 {
                let mid_rad = 0.5 * (s.start_rad + s.end_rad);
                let half_sweep = 0.5 * sweep.abs();
                let apex_dist = s.radius / half_sweep.cos();
                let apex = Vec2d::new(
                    s.center.x + mid_rad.cos() * apex_dist,
                    s.center.y + mid_rad.sin() * apex_dist,
                );
                if point_in_triangle(pt, a, apex, b) {
                    let dx = pt.x - s.center.x;
                    let dy = pt.y - s.center.y;
                    if dx * dx + dy * dy <= s.radius * s.radius {
                        winding += if sweep > 0.0 { 1 } else { -1 };
                    }
                }
            }
        }
    }
    winding != 0
}

fn point_segment_dist_sq(p: Vec2d, a: Vec2d, b: Vec2d) -> f64 {
    let bx = b.x - a.x;
    let by = b.y - a.y;
    let len2 = bx * bx + by * by;
    let t = if len2 > 0.0 {
        (((p.x - a.x) * bx + (p.y - a.y) * by) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = (a.x + bx * t) - p.x;
    let dy = (a.y + by * t) - p.y;
    dx * dx + dy * dy
}

fn clamp_to_rect(p: Vec2d, r: &Rect) -> Vec2d {
    Vec2d::new(
        p.x.clamp(r.min_pos.x, r.max_pos.x),
        p.y.clamp(r.min_pos.y, r.max_pos.y),
    )
}

pub fn rect_touches_sdf(prim: &SdfPrimitive, r: &Rect) -> bool {
    let corners = [
        Vec2d::new(r.min_pos.x, r.min_pos.y),
        Vec2d::new(r.max_pos.x, r.min_pos.y),
        Vec2d::new(r.max_pos.x, r.max_pos.y),
        Vec2d::new(r.min_pos.x, r.max_pos.y),
    ];
    for c in corners {
        if eval_sdf_cpu(prim, c) <= 0.0 {
            return true;
        }
    }

    match prim.prim_type {
        SDF_CIRCLE => {
            let center = Vec2d::new(prim.p0[0] as f64, prim.p0[1] as f64);
            let closest = clamp_to_rect(center, r);
            closest.subtract(center).length_squared() <= (prim.param0 as f64).powi(2)
        }
        SDF_CAPSULE => {
            let a = Vec2d::new(prim.p0[0] as f64, prim.p0[1] as f64);
            let b = Vec2d::new(prim.p1[0] as f64, prim.p1[1] as f64);
            if r.contains(a)
                || r.contains(b)
                || line_intersects_rect(r, Vec2f::from_vec2d(a), Vec2f::from_vec2d(b))
            {
                return true;
            }
            let r2 = (prim.param0 as f64).powi(2);
            let ca = clamp_to_rect(a, r);
            let cb = clamp_to_rect(b, r);
            if a.subtract(ca).length_squared() <= r2 || b.subtract(cb).length_squared() <= r2 {
                return true;
            }
            corners
                .iter()
                .any(|&c| point_segment_dist_sq(c, a, b) <= r2)
        }
        SDF_RING => {
            let center = Vec2d::new(prim.p0[0] as f64, prim.p0[1] as f64);
            let closest = clamp_to_rect(center, r);
            let min_d = closest.subtract(center).length();
            let max_d = corners
                .iter()
                .map(|&c| c.subtract(center).length())
                .fold(0.0_f64, f64::max);
            min_d <= prim.param0 as f64 && max_d >= prim.param1 as f64
        }
        SDF_ARC_STROKE => {
            let center = Vec2d::new(prim.p0[0] as f64, prim.p0[1] as f64);
            let rad = prim.param0 as f64;
            let hw = prim.param1 as f64;
            let mid_rad = (prim.p1[1] as f64).atan2(prim.p1[0] as f64);
            let half_rad = (prim.param3 as f64).atan2(prim.param2 as f64);
            let samples = 16;
            for i in 0..=samples {
                let a = (mid_rad - half_rad) + (2.0 * half_rad) * (i as f64 / samples as f64);
                let pt = Vec2d::new(center.x + a.cos() * rad, center.y + a.sin() * rad);
                let closest = clamp_to_rect(pt, r);
                if closest.subtract(pt).length_squared() <= hw * hw {
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

pub fn rect_touches_contour(segs: &[ContourSegment], r: &Rect) -> bool {
    for s in segs {
        if r.contains(s.p0) || r.contains(s.p1) {
            return true;
        }
        if !s.is_arc {
            if line_intersects_rect(r, Vec2f::from_vec2d(s.p0), Vec2f::from_vec2d(s.p1)) {
                return true;
            }
        } else {
            let n = 8;
            let mut prev = s.p0;
            for k in 1..=n {
                let a = s.start_rad + (s.end_rad - s.start_rad) * (k as f64 / n as f64);
                let cur = if k == n {
                    s.p1
                } else {
                    Vec2d::new(
                        s.center.x + a.cos() * s.radius,
                        s.center.y + a.sin() * s.radius,
                    )
                };
                if r.contains(cur)
                    || line_intersects_rect(r, Vec2f::from_vec2d(prev), Vec2f::from_vec2d(cur))
                {
                    return true;
                }
                prev = cur;
            }
        }
    }
    false
}
