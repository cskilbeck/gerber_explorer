use bytemuck::{Pod, Zeroable};
use std::fmt;

pub const DEG_TO_RAD: f64 = std::f64::consts::PI / 180.0;
pub const RAD_TO_DEG: f64 = 180.0 / std::f64::consts::PI;

#[inline]
pub fn deg_to_rad(deg: f64) -> f64 {
    deg * DEG_TO_RAD
}

#[inline]
pub fn rad_to_deg(rad: f64) -> f64 {
    rad * RAD_TO_DEG
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Vec2f {
    pub x: f32,
    pub y: f32,
}

impl Vec2f {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[inline]
    pub fn from_vec2d(v: Vec2d) -> Self {
        Self {
            x: v.x as f32,
            y: v.y as f32,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2d {
    pub x: f64,
    pub y: f64,
}

impl Vec2d {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn from_vec2f(v: Vec2f) -> Self {
        Self {
            x: v.x as f64,
            y: v.y as f64,
        }
    }

    #[inline]
    pub fn transform(self, m: &Matrix) -> Self {
        Self {
            x: self.x * m.a + self.y * m.c + m.x,
            y: self.x * m.b + self.y * m.d + m.y,
        }
    }

    #[inline]
    pub fn scale(self, s: f64) -> Self {
        Self {
            x: self.x * s,
            y: self.y * s,
        }
    }

    #[allow(clippy::should_implement_trait)]
    #[inline]
    pub fn add(self, v: Self) -> Self {
        Self {
            x: self.x + v.x,
            y: self.y + v.y,
        }
    }

    #[inline]
    pub fn subtract(self, v: Self) -> Self {
        Self {
            x: self.x - v.x,
            y: self.y - v.y,
        }
    }

    #[inline]
    pub fn multiply(self, v: Self) -> Self {
        Self {
            x: self.x * v.x,
            y: self.y * v.y,
        }
    }

    #[inline]
    pub fn divide(self, v: Self) -> Self {
        Self {
            x: self.x / v.x,
            y: self.y / v.y,
        }
    }

    #[inline]
    pub fn divide_scalar(self, d: f64) -> Self {
        Self {
            x: self.x / d,
            y: self.y / d,
        }
    }

    #[inline]
    pub fn length_squared(self) -> f64 {
        self.x * self.x + self.y * self.y
    }

    #[inline]
    pub fn length(self) -> f64 {
        self.length_squared().sqrt()
    }

    #[inline]
    pub fn negate(self) -> Self {
        Self {
            x: -self.x,
            y: -self.y,
        }
    }
}

impl fmt::Display for Vec2d {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "(X:{},Y:{})", self.x, self.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub min_pos: Vec2d,
    pub max_pos: Vec2d,
}

impl Rect {
    pub const INVERTED_SENTINEL: Self = Self {
        min_pos: Vec2d {
            x: f64::MAX,
            y: f64::MAX,
        },
        max_pos: Vec2d {
            x: -f64::MAX,
            y: -f64::MAX,
        },
    };

    pub const fn new(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        Self {
            min_pos: Vec2d { x: x1, y: y1 },
            max_pos: Vec2d { x: x2, y: y2 },
        }
    }

    pub const fn from_points(min: Vec2d, max: Vec2d) -> Self {
        Self {
            min_pos: min,
            max_pos: max,
        }
    }

    pub fn normalize(self) -> Self {
        Self {
            min_pos: Vec2d {
                x: self.min_pos.x.min(self.max_pos.x),
                y: self.min_pos.y.min(self.max_pos.y),
            },
            max_pos: Vec2d {
                x: self.min_pos.x.max(self.max_pos.x),
                y: self.min_pos.y.max(self.max_pos.y),
            },
        }
    }

    #[inline]
    pub fn contains(&self, p: Vec2d) -> bool {
        p.x >= self.min_pos.x
            && p.x <= self.max_pos.x
            && p.y >= self.min_pos.y
            && p.y <= self.max_pos.y
    }

    #[inline]
    pub fn contains_rect(&self, r: &Rect) -> bool {
        r.min_pos.x >= self.min_pos.x
            && r.max_pos.x <= self.max_pos.x
            && r.min_pos.y >= self.min_pos.y
            && r.max_pos.y <= self.max_pos.y
    }

    #[inline]
    pub fn is_normalized(&self) -> bool {
        self.min_pos.x <= self.max_pos.x && self.min_pos.y <= self.max_pos.y
    }

    #[inline]
    pub fn overlaps_rect(&self, b: &Rect) -> bool {
        self.max_pos.x >= b.min_pos.x
            && b.max_pos.x >= self.min_pos.x
            && self.max_pos.y >= b.min_pos.y
            && b.max_pos.y >= self.min_pos.y
    }

    #[inline]
    pub fn x(&self) -> f64 {
        self.min_pos.x
    }

    #[inline]
    pub fn y(&self) -> f64 {
        self.min_pos.y
    }

    #[inline]
    pub fn width(&self) -> f64 {
        self.max_pos.x - self.min_pos.x
    }

    #[inline]
    pub fn height(&self) -> f64 {
        self.max_pos.y - self.min_pos.y
    }

    #[inline]
    pub fn center(&self) -> Vec2d {
        Vec2d {
            x: (self.min_pos.x + self.max_pos.x) * 0.5,
            y: (self.min_pos.y + self.max_pos.y) * 0.5,
        }
    }

    #[inline]
    pub fn mid_point(&self) -> Vec2d {
        self.center()
    }

    #[inline]
    pub fn offset(&self, o: Vec2d) -> Self {
        Self {
            min_pos: self.min_pos.add(o),
            max_pos: self.max_pos.add(o),
        }
    }

    #[inline]
    pub fn size(&self) -> Vec2d {
        Vec2d {
            x: self.width(),
            y: self.height(),
        }
    }

    #[inline]
    pub fn is_empty_rect(&self) -> bool {
        !(self.max_pos.x > self.min_pos.x && self.max_pos.y > self.min_pos.y)
    }

    #[inline]
    pub fn expand_to_contain(&mut self, p: Vec2d) {
        if p.x < self.min_pos.x {
            self.min_pos.x = p.x;
        }
        if p.y < self.min_pos.y {
            self.min_pos.y = p.y;
        }
        if p.x > self.max_pos.x {
            self.max_pos.x = p.x;
        }
        if p.y > self.max_pos.y {
            self.max_pos.y = p.y;
        }
    }

    pub fn union_with(&self, o: &Rect) -> Self {
        Self {
            min_pos: Vec2d {
                x: self.min_pos.x.min(o.min_pos.x),
                y: self.min_pos.y.min(o.min_pos.y),
            },
            max_pos: Vec2d {
                x: self.max_pos.x.max(o.max_pos.x),
                y: self.max_pos.y.max(o.max_pos.y),
            },
        }
    }

    pub fn aspect_ratio(&self) -> f64 {
        if !self.is_normalized() {
            return 0.0;
        }
        let w = self.width();
        let h = self.height();
        if h > 0.0 && w.is_finite() && h.is_finite() {
            w / h
        } else {
            0.0
        }
    }
}

impl fmt::Display for Rect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "(MIN:{} MAX:{})", self.min_pos, self.max_pos)
    }
}

/// 2D row-vector affine matrix matching C++ `gerber_lib::matrix`:
/// `[x' y'] = [x y 1] * [[a b], [c d], [x y]]`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub x: f64,
    pub y: f64,
}

impl Default for Matrix {
    fn default() -> Self {
        Self::identity()
    }
}

impl Matrix {
    pub const fn new(a: f64, b: f64, c: f64, d: f64, x: f64, y: f64) -> Self {
        Self { a, b, c, d, x, y }
    }

    pub const fn identity() -> Self {
        Self::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0)
    }

    pub fn multiply(l: &Self, r: &Self) -> Self {
        Self::new(
            l.a * r.a + l.b * r.c,
            l.a * r.b + l.b * r.d,
            l.c * r.a + l.d * r.c,
            l.c * r.b + l.d * r.d,
            l.x * r.a + l.y * r.c + r.x,
            l.x * r.b + l.y * r.d + r.y,
        )
    }

    pub const fn translate(offset: Vec2d) -> Self {
        Self::new(1.0, 0.0, 0.0, 1.0, offset.x, offset.y)
    }

    pub fn rotate(angle_degrees: f64) -> Self {
        let radians = deg_to_rad(angle_degrees);
        let s = radians.sin();
        let c = radians.cos();
        Self::new(c, s, -s, c, 0.0, 0.0)
    }

    pub const fn scale(scale: Vec2d) -> Self {
        Self::new(scale.x, 0.0, 0.0, scale.y, 0.0, 0.0)
    }

    pub fn rotate_around(angle_degrees: f64, pos: Vec2d) -> Self {
        let m = Self::translate(Vec2d::new(-pos.x, -pos.y));
        let m = Self::multiply(&m, &Self::rotate(angle_degrees));
        Self::multiply(&m, &Self::translate(pos))
    }

    pub fn invert(m: &Self) -> Self {
        let det = m.a * m.d - m.b * m.c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return Self::identity();
        }
        Self::new(
            m.d / det,
            -m.b / det,
            -m.c / det,
            m.a / det,
            (m.c * m.y - m.d * m.x) / det,
            (m.b * m.x - m.a * m.y) / det,
        )
    }
}

#[inline]
pub fn transform_point(m: &Matrix, p: Vec2d) -> Vec2d {
    p.transform(m)
}

pub fn get_arc_extents(
    center: Vec2d,
    radius: f64,
    mut start_degrees: f64,
    mut end_degrees: f64,
) -> Rect {
    let radius = radius.abs();
    if (end_degrees - start_degrees).abs() >= 360.0 {
        let r = Vec2d::new(radius, radius);
        return Rect::from_points(center.subtract(r), center.add(r));
    }

    if start_degrees > end_degrees {
        std::mem::swap(&mut start_degrees, &mut end_degrees);
    }

    let arc_point = |d: f64| {
        let radians = deg_to_rad(d);
        Vec2d::new(
            center.x + radians.cos() * radius,
            center.y + radians.sin() * radius,
        )
    };

    let start_point = arc_point(start_degrees);
    let end_point = arc_point(end_degrees);

    let mut extent = Rect {
        min_pos: Vec2d::new(
            start_point.x.min(end_point.x),
            start_point.y.min(end_point.y),
        ),
        max_pos: Vec2d::new(
            start_point.x.max(end_point.x),
            start_point.y.max(end_point.y),
        ),
    };

    let mut s = start_degrees % 360.0;
    if s < 0.0 {
        s += 360.0;
    }
    let mut e = end_degrees % 360.0;
    if e < 0.0 {
        e += 360.0;
    }

    let crosses_cardinal = |d: f64| -> bool {
        if s <= e {
            s <= d && d <= e
        } else {
            s <= d || d <= e
        }
    };

    if crosses_cardinal(0.0) {
        extent.max_pos.x = center.x + radius;
    }
    if crosses_cardinal(90.0) {
        extent.max_pos.y = center.y + radius;
    }
    if crosses_cardinal(180.0) {
        extent.min_pos.x = center.x - radius;
    }
    if crosses_cardinal(270.0) {
        extent.min_pos.y = center.y - radius;
    }
    extent
}

pub fn line_intersects_rect(r: &Rect, p1: Vec2f, p2: Vec2f) -> bool {
    if !r.is_normalized()
        || !p1.x.is_finite()
        || !p1.y.is_finite()
        || !p2.x.is_finite()
        || !p2.y.is_finite()
    {
        return false;
    }
    let p1x = p1.x as f64;
    let p1y = p1.y as f64;
    let p2x = p2.x as f64;
    let p2y = p2.y as f64;

    let line_min_x = p1x.min(p2x);
    let line_max_x = p1x.max(p2x);
    if line_max_x < r.min_pos.x || line_min_x > r.max_pos.x {
        return false;
    }

    let line_min_y = p1y.min(p2y);
    let line_max_y = p1y.max(p2y);
    if line_max_y < r.min_pos.y || line_min_y > r.max_pos.y {
        return false;
    }

    let mut tmin = 0.0_f64;
    let mut tmax = 1.0_f64;
    let dx = p2x - p1x;
    let dy = p2y - p1y;

    let mut clip = |p: f64, q: f64| -> bool {
        if p == 0.0 {
            return q >= 0.0;
        }
        let t = q / p;
        if p < 0.0 {
            if t > tmax {
                return false;
            }
            if t > tmin {
                tmin = t;
            }
        } else {
            if t < tmin {
                return false;
            }
            if t < tmax {
                tmax = t;
            }
        }
        true
    };

    if !clip(-dx, p1x - r.min_pos.x) {
        return false;
    }
    if !clip(dx, r.max_pos.x - p1x) {
        return false;
    }
    if !clip(-dy, p1y - r.min_pos.y) {
        return false;
    }
    if !clip(dy, r.max_pos.y - p1y) {
        return false;
    }

    tmin <= tmax
}

pub fn point_in_poly(points: &[Vec2f], p: Vec2f) -> bool {
    let n = points.len();
    if n == 0 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        if ((points[i].y > p.y) != (points[j].y > p.y))
            && (p.x
                < (points[j].x - points[i].x) * (p.y - points[i].y)
                    / (points[j].y - points[i].y)
                    + points[i].x)
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}
