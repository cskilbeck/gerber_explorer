use gerber_lib::{Rect, Vec2d};
use web_time::{Duration, Instant};

const ZOOM_LERP_MS: u64 = 700;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AspectCorrection {
    Shrink,
    Expand,
}

pub fn correct_aspect_ratio(
    new_aspect_ratio: f64,
    r: Rect,
    correction: AspectCorrection,
) -> Rect {
    if new_aspect_ratio <= 0.0 || !new_aspect_ratio.is_finite() {
        return r;
    }
    let mut n = r.size().scale(0.5);
    if n.x <= 0.0 && n.y <= 0.0 {
        return r;
    }
    let mut dir = if n.y > 0.0 {
        r.aspect_ratio() > new_aspect_ratio
    } else {
        true
    };
    if correction == AspectCorrection::Expand {
        dir = !dir;
    }
    if dir {
        n.x = n.y * new_aspect_ratio;
    } else {
        n.y = n.x / new_aspect_ratio;
    }
    let center = r.mid_point();
    Rect::from_points(center.subtract(n), center.add(n))
}

#[derive(Clone, Debug)]
pub struct CameraState {
    pub view_rect: Rect,
    pub viewport_size: Vec2d,
    pub board_extent: Rect,
    pub board_center: Vec2d,
    pub visible_board_extent: Rect,
    pub visible_board_center: Vec2d,
    pub flip_xy: Vec2d,
    pub should_fit_to_viewport: bool,

    pub target_view_rect: Rect,
    pub source_view_rect: Rect,
    pub zoom_anim: bool,
    pub target_view_time: Instant,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            view_rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            viewport_size: Vec2d::new(1000.0, 700.0),
            board_extent: Rect::new(0.0, 0.0, 100.0, 100.0),
            board_center: Vec2d::new(50.0, 50.0),
            visible_board_extent: Rect::new(0.0, 0.0, 100.0, 100.0),
            visible_board_center: Vec2d::new(50.0, 50.0),
            flip_xy: Vec2d::new(1.0, 1.0),
            should_fit_to_viewport: true,
            target_view_rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            source_view_rect: Rect::new(0.0, 0.0, 100.0, 100.0),
            zoom_anim: false,
            target_view_time: Instant::now(),
        }
    }
}

impl CameraState {
    #[inline]
    pub fn view_scale(&self) -> Vec2d {
        let s = self.view_rect.size();
        if s.x.abs() < 1e-12 || s.y.abs() < 1e-12 {
            return Vec2d::new(1.0, 1.0);
        }
        self.viewport_size.divide(s)
    }

    pub fn world_pos_from_viewport_pos(&self, p: Vec2d) -> Vec2d {
        p.divide(self.view_scale()).add(self.view_rect.min_pos)
    }

    pub fn world_rect_from_viewport_rect(&self, r: Rect) -> Rect {
        Rect::from_points(
            self.world_pos_from_viewport_pos(r.min_pos),
            self.world_pos_from_viewport_pos(r.max_pos),
        )
        .normalize()
    }

    pub fn viewport_pos_from_world_pos(&self, p: Vec2d) -> Vec2d {
        p.subtract(self.view_rect.min_pos).multiply(self.view_scale())
    }

    pub fn board_pos_from_world_pos(&self, p: Vec2d) -> Vec2d {
        p.subtract(self.board_center)
            .multiply(self.flip_xy)
            .add(self.board_center)
    }

    pub fn board_rect_from_world_rect(&self, r: Rect) -> Rect {
        Rect::from_points(
            self.board_pos_from_world_pos(r.min_pos),
            self.board_pos_from_world_pos(r.max_pos),
        )
        .normalize()
    }

    pub fn board_pos_from_viewport_pos(&self, p: Vec2d) -> Vec2d {
        self.board_pos_from_world_pos(self.world_pos_from_viewport_pos(p))
    }

    pub fn board_rect_from_viewport_rect(&self, r: Rect) -> Rect {
        self.board_rect_from_world_rect(self.world_rect_from_viewport_rect(r))
    }

    pub fn viewport_pos_from_board_pos(&self, p: Vec2d) -> Vec2d {
        self.viewport_pos_from_world_pos(self.board_pos_from_world_pos(p))
    }

    pub fn viewport_rect_from_board_rect(&self, r: Rect) -> Rect {
        Rect::from_points(
            self.viewport_pos_from_board_pos(r.min_pos),
            self.viewport_pos_from_board_pos(r.max_pos),
        )
        .normalize()
    }

    pub fn set_viewport_size(&mut self, width: f64, height: f64) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let old = self.viewport_size;
        if (old.x - width).abs() < 0.5 && (old.y - height).abs() < 0.5 {
            return;
        }
        self.viewport_size = Vec2d::new(width, height);
        if self.should_fit_to_viewport {
            self.zoom_to_rect(self.visible_board_extent, 1.1);
            self.view_rect = self.target_view_rect;
            self.zoom_anim = false;
        } else if old.x > 0.0 && old.y > 0.0 {
            let ratio = old.divide(self.viewport_size);
            self.view_rect.max_pos = self
                .view_rect
                .min_pos
                .add(self.view_rect.size().divide(ratio));
            self.zoom_anim = false;
        }
    }

    pub fn zoom_to_rect(&mut self, zoom_rect: Rect, border_ratio: f64) {
        if self.viewport_size.x <= 0.0 || self.viewport_size.y <= 0.0 {
            return;
        }
        let aspect = self.viewport_size.x / self.viewport_size.y;
        let new_rect = correct_aspect_ratio(aspect, zoom_rect, AspectCorrection::Expand);
        let mid = new_rect.mid_point();
        let siz = new_rect.size().scale(border_ratio * 0.5);
        self.target_view_rect = Rect::from_points(mid.subtract(siz), mid.add(siz));
        self.source_view_rect = self.view_rect;
        self.target_view_time = Instant::now() + Duration::from_millis(ZOOM_LERP_MS);
        self.zoom_anim = true;
    }

    pub fn zoom_at_point(&mut self, zoom_pos: Vec2d, zoom_scale: f64) {
        if self.view_rect.width() <= 0.0 || self.view_rect.height() <= 0.0 {
            return;
        }
        const MIN_DIM: f64 = 0.00254;
        const MAX_DIM: f64 = 10000.0;

        let bl = self
            .view_rect
            .min_pos
            .subtract(zoom_pos)
            .scale(zoom_scale)
            .add(zoom_pos);
        let tr = self
            .view_rect
            .max_pos
            .subtract(zoom_pos)
            .scale(zoom_scale)
            .add(zoom_pos);
        let mut size = tr.subtract(bl);
        let aspect = self.view_rect.width() / self.view_rect.height();

        if size.x < MIN_DIM {
            size.y = MIN_DIM / aspect;
        } else if size.x > MAX_DIM {
            size.y = MAX_DIM / aspect;
        } else {
            size.y = size.y.clamp(MIN_DIM, MAX_DIM);
        }
        size.x = size.y * aspect;

        let ratio = zoom_pos
            .subtract(self.view_rect.min_pos)
            .divide(self.view_rect.size());
        let new_bl = zoom_pos.subtract(size.multiply(ratio));
        let new_tr = new_bl.add(size);
        self.view_rect = Rect::from_points(new_bl, new_tr);
        self.zoom_anim = false;
        self.should_fit_to_viewport = false;
    }

    /// Advances smooth zoom animation; returns `true` if still animating.
    pub fn tick_zoom_anim(&mut self) -> bool {
        if !self.zoom_anim {
            return false;
        }
        let now = Instant::now();
        let remaining_ms = if self.target_view_time > now {
            (self.target_view_time - now).as_secs_f64() * 1000.0
        } else {
            0.0
        };
        let t = (remaining_ms / ZOOM_LERP_MS as f64).clamp(0.0, 1.0);
        let p = 10.0_f64;
        let x2 = t.powf(p - 1.0);
        let x1 = x2 * t;
        let d = 1.0 - (p * x2 - (p - 1.0) * x1);

        let dmin = self
            .target_view_rect
            .min_pos
            .subtract(self.source_view_rect.min_pos)
            .scale(d);
        let dmax = self
            .target_view_rect
            .max_pos
            .subtract(self.source_view_rect.max_pos)
            .scale(d);
        self.view_rect = Rect::from_points(
            self.source_view_rect.min_pos.add(dmin),
            self.source_view_rect.max_pos.add(dmax),
        );

        let wv = self.viewport_pos_from_world_pos(self.view_rect.min_pos);
        let tv = self.viewport_pos_from_world_pos(self.target_view_rect.min_pos);
        if wv.subtract(tv).length() <= 1.0 || remaining_ms <= 0.0 {
            self.view_rect = self.target_view_rect;
            self.zoom_anim = false;
        }
        self.zoom_anim
    }

    /// Column-major 4x4 orthographic matrix mapping viewport coords `[0, w] x [0, h]` (Y-up) -> NDC `[-1, 1] x [-1, 1]`.
    pub fn ortho_screen_matrix(&self) -> [[f32; 4]; 4] {
        let w = self.viewport_size.x as f32;
        let h = self.viewport_size.y as f32;
        if w <= 0.0 || h <= 0.0 {
            return [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ];
        }
        [
            [2.0 / w, 0.0, 0.0, 0.0],
            [0.0, 2.0 / h, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [-1.0, -1.0, 0.0, 1.0],
        ]
    }

    /// Column-major 4x4 world -> NDC matrix (Y-up board space -> Y-up wgpu NDC).
    pub fn world_matrix(&self) -> [[f32; 4]; 4] {
        let w = self.viewport_size.x;
        let h = self.viewport_size.y;
        if w <= 0.0 || h <= 0.0 {
            return self.ortho_screen_matrix();
        }
        let scale = self.view_scale();
        let fx = self.flip_xy.x;
        let fy = self.flip_xy.y;
        let cx = self.board_center.x;
        let cy = self.board_center.y;

        // world_x = (board_x - cx) * fx + cx = fx * board_x + (cx - fx * cx)
        // vp_x = (world_x - view_min_x) * scale.x
        // ndc_x = vp_x * (2 / w) - 1
        let sx = (fx * scale.x * (2.0 / w)) as f32;
        let sy = (fy * scale.y * (2.0 / h)) as f32;
        let tx = ((((cx - fx * cx) - self.view_rect.min_pos.x) * scale.x) * (2.0 / w) - 1.0) as f32;
        let ty = ((((cy - fy * cy) - self.view_rect.min_pos.y) * scale.y) * (2.0 / h) - 1.0) as f32;

        [
            [sx, 0.0, 0.0, 0.0],
            [0.0, sy, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [tx, ty, 0.0, 1.0],
        ]
    }
}
