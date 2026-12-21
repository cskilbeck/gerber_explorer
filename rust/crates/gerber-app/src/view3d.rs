//! Interactive 3D PCB view state: turntable & freeform trackball orbit camera, perspective &
//! orthographic projection, ray-casting, material/resolution presets, and cached board mesh.

use std::sync::Arc;
use web_time::Instant;

use gerber_3d::{PcbMeshData, PcbModelData, TesselationQuality};
use gerber_lib::Rect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View3dMode {
    /// GPU-baked PBR textures + micro-relief bump maps over the watertight FR-4 substrate.
    #[default]
    Render,
    /// Altium-style physical extruded 3D vector geometry (traces, pads, cut-window soldermask, silk).
    Model,
}

impl View3dMode {
    pub const ALL: [Self; 2] = [Self::Render, Self::Model];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Render => "3D Render",
            Self::Model => "3D Model",
        }
    }

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Render => "render",
            Self::Model => "model",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "model" => Self::Model,
            _ => Self::Render,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CurveQuality {
    /// ≥ 36 segments/circle, 0.004 mm chord deviation (fastest build).
    Standard,
    /// ≥ 48 segments/circle, 0.002 mm chord deviation (smooth balanced default).
    #[default]
    High,
    /// ≥ 72 segments/circle, 0.0005 mm chord deviation (ultra-smooth baseline).
    Ultra,
}

impl CurveQuality {
    pub const ALL: [Self; 3] = [Self::Standard, Self::High, Self::Ultra];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard (36 seg)",
            Self::High => "High (48 seg)",
            Self::Ultra => "Ultra (72 seg)",
        }
    }

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "standard" => Self::Standard,
            "ultra" => Self::Ultra,
            _ => Self::High,
        }
    }

    pub const fn to_tesselation_quality(self) -> TesselationQuality {
        match self {
            Self::Standard => TesselationQuality::Low,
            Self::High => TesselationQuality::Medium,
            Self::Ultra => TesselationQuality::High,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SoldermaskPreset {
    #[default]
    Green,
    MatteBlack,
    Blue,
    Red,
    White,
    Purple,
    Yellow,
    FromLayer,
}

impl SoldermaskPreset {
    pub const ALL: [Self; 8] = [
        Self::Green,
        Self::MatteBlack,
        Self::Blue,
        Self::Red,
        Self::White,
        Self::Purple,
        Self::Yellow,
        Self::FromLayer,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Green => "Green",
            Self::MatteBlack => "Matte Black",
            Self::Blue => "Blue",
            Self::Red => "Red",
            Self::White => "White",
            Self::Purple => "Purple",
            Self::Yellow => "Yellow",
            Self::FromLayer => "From Layer Color",
        }
    }

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Green => "green",
            Self::MatteBlack => "matte_black",
            Self::Blue => "blue",
            Self::Red => "red",
            Self::White => "white",
            Self::Purple => "purple",
            Self::Yellow => "yellow",
            Self::FromLayer => "from_layer",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "matte_black" => Self::MatteBlack,
            "blue" => Self::Blue,
            "red" => Self::Red,
            "white" => Self::White,
            "purple" => Self::Purple,
            "yellow" => Self::Yellow,
            "from_layer" => Self::FromLayer,
            _ => Self::Green,
        }
    }

    pub fn rgba(self, layer_fallback_srgba: Option<[f32; 4]>) -> [f32; 4] {
        match self {
            Self::Green => [0.04, 0.36, 0.13, 1.0],
            Self::MatteBlack => [0.055, 0.058, 0.062, 1.0],
            Self::Blue => [0.04, 0.17, 0.48, 1.0],
            Self::Red => [0.54, 0.05, 0.06, 1.0],
            Self::White => [0.84, 0.85, 0.83, 1.0],
            Self::Purple => [0.25, 0.08, 0.38, 1.0],
            Self::Yellow => [0.76, 0.56, 0.04, 1.0],
            Self::FromLayer => match layer_fallback_srgba {
                Some(c) => [
                    srgb_to_linear(c[0]),
                    srgb_to_linear(c[1]),
                    srgb_to_linear(c[2]),
                    c[3].clamp(0.0, 1.0),
                ],
                None => [0.04, 0.36, 0.13, 1.0],
            },
        }
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceFinish {
    #[default]
    EnigGold,
    HaslSilver,
    BareCopper,
}

impl SurfaceFinish {
    pub const ALL: [Self; 3] = [Self::EnigGold, Self::HaslSilver, Self::BareCopper];

    pub const fn label(self) -> &'static str {
        match self {
            Self::EnigGold => "ENIG Gold",
            Self::HaslSilver => "HASL Silver",
            Self::BareCopper => "Bare Copper",
        }
    }

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::EnigGold => "enig_gold",
            Self::HaslSilver => "hasl_silver",
            Self::BareCopper => "bare_copper",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "hasl_silver" => Self::HaslSilver,
            "bare_copper" => Self::BareCopper,
            _ => Self::EnigGold,
        }
    }

    /// Returns `(albedo_rgb, roughness)`.
    pub const fn material(self) -> ([f32; 3], f32) {
        match self {
            Self::EnigGold => ([0.90, 0.72, 0.28], 0.18),
            Self::HaslSilver => ([0.82, 0.84, 0.86], 0.24),
            Self::BareCopper => ([0.88, 0.49, 0.31], 0.22),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MapResolution {
    Low1024,
    #[default]
    Medium2048,
    High4096,
    Ultra8192,
}

impl MapResolution {
    pub const ALL: [Self; 4] = [
        Self::Low1024,
        Self::Medium2048,
        Self::High4096,
        Self::Ultra8192,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low1024 => "1024 px (Fast)",
            Self::Medium2048 => "2048 px (Balanced)",
            Self::High4096 => "4096 px (High)",
            Self::Ultra8192 => "8192 px (Ultra)",
        }
    }

    pub const fn max_dim(self) -> u32 {
        match self {
            Self::Low1024 => 1024,
            Self::Medium2048 => 2048,
            Self::High4096 => 4096,
            Self::Ultra8192 => 8192,
        }
    }

    pub const fn from_dim(dim: u32) -> Self {
        match dim {
            0..=1536 => Self::Low1024,
            1537..=3072 => Self::Medium2048,
            3073..=6144 => Self::High4096,
            _ => Self::Ultra8192,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OrbitMode {
    #[default]
    Turntable,
    Freeform,
}

impl OrbitMode {
    pub const ALL: [Self; 2] = [Self::Turntable, Self::Freeform];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Turntable => "Turntable",
            Self::Freeform => "Freeform",
        }
    }

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Turntable => "turntable",
            Self::Freeform => "freeform",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "freeform" => Self::Freeform,
            _ => Self::Turntable,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProjectionMode {
    #[default]
    Perspective,
    Orthographic,
}

impl ProjectionMode {
    pub const ALL: [Self; 2] = [Self::Perspective, Self::Orthographic];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Perspective => "Perspective",
            Self::Orthographic => "Orthographic",
        }
    }

    pub const fn as_key(self) -> &'static str {
        match self {
            Self::Perspective => "perspective",
            Self::Orthographic => "orthographic",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s {
            "orthographic" => Self::Orthographic,
            _ => Self::Perspective,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Camera3dPreset {
    Isometric,
    Top,
    Bottom,
    FrontEdge,
}

#[derive(Clone, Debug)]
pub struct Pcb3dSettings {
    pub mode: View3dMode,
    pub curve_quality: CurveQuality,
    pub thickness_mm: f32,
    pub soldermask: SoldermaskPreset,
    pub finish: SurfaceFinish,
    pub map_resolution: MapResolution,
    pub orbit_mode: OrbitMode,
    pub projection: ProjectionMode,
    pub silkscreen_color: [f32; 3],
    pub substrate_color: [f32; 3],
    pub show_paste: bool,
    pub explode_mm: f32,
}

impl Default for Pcb3dSettings {
    fn default() -> Self {
        Self {
            mode: View3dMode::Render,
            curve_quality: CurveQuality::High,
            thickness_mm: 1.6,
            soldermask: SoldermaskPreset::Green,
            finish: SurfaceFinish::EnigGold,
            map_resolution: MapResolution::Medium2048,
            orbit_mode: OrbitMode::Turntable,
            projection: ProjectionMode::Perspective,
            silkscreen_color: [0.95, 0.95, 0.94],
            substrate_color: [0.56, 0.50, 0.28],
            show_paste: false,
            explode_mm: 0.0,
        }
    }
}

/// 3D PCB camera supporting both Z-up Turntable and 3-DOF quaternion Freeform orbit,
/// as well as Perspective and Orthographic projections.
#[derive(Clone, Debug)]
pub struct Camera3d {
    pub target: [f32; 3],
    /// Azimuth in radians (`0` looks from `-Y` toward `+Y`) for Turntable mode.
    pub yaw: f32,
    /// Elevation in radians (`+PI/2` = straight down from `+Z` top, `-PI/2` = bottom) for Turntable mode.
    pub pitch: f32,
    /// Unit quaternion `[x, y, z, w]` rotating camera local basis `(right=+X, up=+Y, back=+Z)` to world space
    /// for Freeform trackball mode.
    pub orientation: [f32; 4],
    /// Distance from target in mm.
    pub distance: f32,
    pub fov_y_deg: f32,
    pub orbit_mode: OrbitMode,
    pub projection: ProjectionMode,
}

impl Default for Camera3d {
    fn default() -> Self {
        let mut cam = Self {
            target: [0.0, 0.0, 0.0],
            yaw: -0.45,
            pitch: 0.88,
            orientation: [0.0, 0.0, 0.0, 1.0],
            distance: 120.0,
            fov_y_deg: 38.0,
            orbit_mode: OrbitMode::Turntable,
            projection: ProjectionMode::Perspective,
        };
        cam.sync_orientation_from_turntable();
        cam
    }
}

impl Camera3d {
    pub fn set_orbit_mode(&mut self, mode: OrbitMode) {
        if self.orbit_mode == mode {
            return;
        }
        match mode {
            OrbitMode::Freeform => {
                self.sync_orientation_from_turntable();
            }
            OrbitMode::Turntable => {
                // Recover nearest yaw/pitch from current freeform orientation so view stays continuous
                let back = quat_rotate(self.orientation, [0.0, 0.0, 1.0]);
                self.pitch = back[2].clamp(-0.9999, 0.9999).asin().clamp(-1.555, 1.555);
                let horiz = back[0].hypot(back[1]);
                if horiz > 1e-4 {
                    self.yaw = back[0].atan2(-back[1]);
                }
            }
        }
        self.orbit_mode = mode;
    }

    pub fn set_projection(&mut self, proj: ProjectionMode) {
        self.projection = proj;
    }

    fn sync_orientation_from_turntable(&mut self) {
        let (fwd, right, up) = self.turntable_basis();
        let back = [-fwd[0], -fwd[1], -fwd[2]];
        self.orientation = quat_from_basis(right, up, back);
    }

    pub fn fit_board(&mut self, board_w: f64, board_h: f64) {
        let diag = board_w.hypot(board_h).max(10.0) as f32;
        let half_fov = (self.fov_y_deg * 0.5).to_radians();
        self.target = [0.0, 0.0, 0.0];
        self.distance = (diag * 0.62 / half_fov.tan()).clamp(8.0, 5000.0);
    }

    pub fn apply_preset(&mut self, preset: Camera3dPreset, board_w: f64, board_h: f64) {
        self.fit_board(board_w, board_h);
        match preset {
            Camera3dPreset::Isometric => {
                self.yaw = -0.45;
                self.pitch = 0.88;
            }
            Camera3dPreset::Top => {
                self.yaw = 0.0;
                self.pitch = 1.555;
            }
            Camera3dPreset::Bottom => {
                self.yaw = std::f32::consts::PI;
                self.pitch = -1.555;
            }
            Camera3dPreset::FrontEdge => {
                self.yaw = 0.0;
                self.pitch = 0.16;
            }
        }
        self.sync_orientation_from_turntable();
    }

    pub fn orbit(&mut self, dx_px: f32, dy_px: f32) {
        let pivot = self.target;
        self.orbit_around(dx_px, dy_px, pivot);
    }

    /// Orbits the camera around an arbitrary world-space `pivot` point while keeping `pivot`
    /// pinned to the exact same screen pixel in both Perspective and Orthographic projections
    /// and in both Turntable and Freeform orbit modes.
    pub fn orbit_around(&mut self, dx_px: f32, dy_px: f32, pivot: [f32; 3]) {
        const SENS: f32 = 0.0075;
        let q_delta = match self.orbit_mode {
            OrbitMode::Turntable => {
                let (fwd_old, right_old, up_old) = self.turntable_basis();
                let q_old = quat_from_basis(right_old, up_old, [-fwd_old[0], -fwd_old[1], -fwd_old[2]]);
                self.yaw -= dx_px * SENS;
                self.pitch = (self.pitch + dy_px * SENS).clamp(-1.555, 1.555);
                let (fwd_new, right_new, up_new) = self.turntable_basis();
                let q_new = quat_from_basis(right_new, up_new, [-fwd_new[0], -fwd_new[1], -fwd_new[2]]);
                self.orientation = q_new;
                quat_normalize(quat_mul(q_new, quat_conjugate(q_old)))
            }
            OrbitMode::Freeform => {
                let (_, right, up) = self.basis();
                let q_yaw = quat_from_axis_angle(up, -dx_px * SENS);
                let q_pitch = quat_from_axis_angle(right, -dy_px * SENS);
                let delta = quat_normalize(quat_mul(q_yaw, q_pitch));
                self.orientation = quat_normalize(quat_mul(delta, self.orientation));
                delta
            }
        };

        // Rigidly rotate `target` (and therefore `eye = target - fwd * distance`) around `pivot`.
        let rel = [
            self.target[0] - pivot[0],
            self.target[1] - pivot[1],
            self.target[2] - pivot[2],
        ];
        let rot_rel = quat_rotate(q_delta, rel);
        self.target = [
            pivot[0] + rot_rel[0],
            pivot[1] + rot_rel[1],
            pivot[2] + rot_rel[2],
        ];

        // In Perspective projection, moving `target` along the view ray to match `pivot`'s depth
        // leaves the camera eye and projection identical while keeping `distance` (pan speed and
        // near/far planes) calibrated to the PCB after off-center pans.
        // (In Orthographic projection, `distance` controls zoom scale, so keep it unchanged.)
        if self.projection == ProjectionMode::Perspective {
            let eye_new = self.camera_pos();
            let (fwd_new, _, _) = self.basis();
            let depth_p = dot3(
                [
                    pivot[0] - eye_new[0],
                    pivot[1] - eye_new[1],
                    pivot[2] - eye_new[2],
                ],
                fwd_new,
            );
            if (2.5..=8000.0).contains(&depth_p) {
                self.distance = depth_p;
                self.target = [
                    eye_new[0] + fwd_new[0] * depth_p,
                    eye_new[1] + fwd_new[1] * depth_p,
                    eye_new[2] + fwd_new[2] * depth_p,
                ];
            }
        }
    }

    /// Computes the 3D orbit pivot on the PCB bounding box `[-half_x..half_x] × [-half_y..half_y] × [-half_z..half_z]`
    /// under viewport pixel `(vp_x, vp_y)` (top-left origin):
    /// - If the cursor ray hits the PCB box, returns that exact surface hit point.
    /// - If the cursor is off in space, returns the nearest point on the PCB box to the cursor ray.
    pub fn pick_orbit_pivot(
        &self,
        vp_x: f32,
        vp_y: f32,
        vp_w: f32,
        vp_h: f32,
        board_half_extents: [f32; 3],
    ) -> [f32; 3] {
        let half = [
            board_half_extents[0].max(1e-3),
            board_half_extents[1].max(1e-3),
            board_half_extents[2].max(1e-3),
        ];
        let (orig, dir) = self.screen_ray(vp_x, vp_y, vp_w, vp_h);
        let allow_negative_t = self.projection == ProjectionMode::Orthographic;

        // 1. Direct ray hit against the 3D PCB bounding box (top, bottom, or side edges).
        if let Some(hit) = ray_hit_aabb(orig, dir, half, allow_negative_t) {
            return hit;
        }

        // 2. Cursor is off in space: when looking at a non-grazing angle and the ray hits the
        //    z = 0 board plane in front of the camera, clamp that hit to the board rectangle so
        //    the pivot tracks the visually nearest edge/corner without perspective corner bias.
        if dir[2].abs() > 0.08 {
            let t = -orig[2] / dir[2];
            if allow_negative_t || t > 0.0 {
                return [
                    (orig[0] + dir[0] * t).clamp(-half[0], half[0]),
                    (orig[1] + dir[1] * t).clamp(-half[1], half[1]),
                    0.0,
                ];
            }
        }

        // 3. Edge-on or cursor pointing above the horizon: exact closest point on the PCB box
        //    to the 3D ray.
        nearest_point_on_aabb_to_ray(orig, dir, half, allow_negative_t)
    }

    pub fn pan(&mut self, dx_px: f32, dy_px: f32, vp_h: f32) {
        let (_, right, up) = self.basis();
        let half_fov = (self.fov_y_deg * 0.5).to_radians();
        let world_per_px = (2.0 * self.distance * half_fov.tan()) / vp_h.max(1.0);
        for i in 0..3 {
            self.target[i] += (-dx_px * right[i] + dy_px * up[i]) * world_per_px;
        }
    }

    pub fn zoom(&mut self, scroll_notches: f32) {
        let factor = 0.88f32.powf(scroll_notches);
        self.distance = (self.distance * factor).clamp(2.5, 8000.0);
    }

    /// Zooms smoothly toward/away from the 3D point under viewport pixel `(vp_x, vp_y)`
    /// (top-left origin), keeping that anchor point locked under the cursor in both
    /// Perspective and Orthographic projections.
    pub fn zoom_at(
        &mut self,
        scroll_notches: f32,
        vp_x: f32,
        vp_y: f32,
        vp_w: f32,
        vp_h: f32,
    ) {
        let factor = 0.88f32.powf(scroll_notches);
        self.zoom_factor_at(factor, vp_x, vp_y, vp_w, vp_h);
    }

    pub fn zoom_factor_at(
        &mut self,
        factor: f32,
        vp_x: f32,
        vp_y: f32,
        vp_w: f32,
        vp_h: f32,
    ) {
        let old_dist = self.distance;
        let new_dist = (old_dist * factor).clamp(2.5, 8000.0);
        let ratio = new_dist / old_dist.max(1e-6);
        if (ratio - 1.0).abs() < 1e-6 {
            return;
        }

        let (orig, dir) = self.screen_ray(vp_x, vp_y, vp_w, vp_h);
        let (fwd, _, _) = self.basis();

        // Intersect z = 0 board plane when viewing at a reasonable angle; fall back to
        // the camera-facing plane through `self.target` when looking edge-on.
        let anchor = if dir[2].abs() > 0.08 {
            let t = -orig[2] / dir[2];
            if t > 0.0 && t < old_dist * 4.0 {
                [orig[0] + dir[0] * t, orig[1] + dir[1] * t, 0.0]
            } else {
                plane_hit_through_target(orig, dir, self.target, fwd)
            }
        } else {
            plane_hit_through_target(orig, dir, self.target, fwd)
        };

        for i in 0..3 {
            self.target[i] = anchor[i] + (self.target[i] - anchor[i]) * ratio;
        }
        self.distance = new_dist;
    }

    fn turntable_basis(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let cp = self.pitch.cos();
        let sp = self.pitch.sin();
        let sy = self.yaw.sin();
        let cy = self.yaw.cos();
        let back = normalize3([cp * sy, -cp * cy, sp]);
        let fwd = [-back[0], -back[1], -back[2]];
        let world_up = [0.0f32, 0.0, 1.0];
        let right = normalize3(cross3(fwd, world_up));
        let up = cross3(right, fwd);
        (fwd, right, up)
    }

    /// Returns `(forward, right, up)` unit basis vectors in world space.
    pub fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        match self.orbit_mode {
            OrbitMode::Turntable => self.turntable_basis(),
            OrbitMode::Freeform => {
                let right = normalize3(quat_rotate(self.orientation, [1.0, 0.0, 0.0]));
                let up = normalize3(quat_rotate(self.orientation, [0.0, 1.0, 0.0]));
                let fwd = normalize3(quat_rotate(self.orientation, [0.0, 0.0, -1.0]));
                (fwd, right, up)
            }
        }
    }

    pub fn camera_pos(&self) -> [f32; 3] {
        let (fwd, _, _) = self.basis();
        [
            self.target[0] - fwd[0] * self.distance,
            self.target[1] - fwd[1] * self.distance,
            self.target[2] - fwd[2] * self.distance,
        ]
    }

    /// Column-major wgpu clip-space (`z in [0, 1]`) view-projection matrix.
    pub fn view_proj_matrix(&self, aspect: f32) -> [[f32; 4]; 4] {
        let eye = self.camera_pos();
        let (fwd, right, up) = self.basis();
        let aspect = aspect.max(1e-3);
        let half_fov = (self.fov_y_deg * 0.5).to_radians();

        let view = [
            [right[0], up[0], -fwd[0], 0.0],
            [right[1], up[1], -fwd[1], 0.0],
            [right[2], up[2], -fwd[2], 0.0],
            [-dot3(right, eye), -dot3(up, eye), dot3(fwd, eye), 1.0],
        ];

        let proj = match self.projection {
            ProjectionMode::Perspective => {
                let f = 1.0 / half_fov.tan();
                let near = (self.distance * 0.005).clamp(0.05, 5.0);
                let far = (self.distance * 12.0).max(500.0);
                [
                    [f / aspect, 0.0, 0.0, 0.0],
                    [0.0, f, 0.0, 0.0],
                    [0.0, 0.0, far / (near - far), -1.0],
                    [0.0, 0.0, (near * far) / (near - far), 0.0],
                ]
            }
            ProjectionMode::Orthographic => {
                let half_h = (self.distance * half_fov.tan()).max(0.5);
                let half_w = half_h * aspect;
                let near = -(self.distance * 4.0).max(200.0);
                let far = (self.distance * 8.0).max(500.0);
                // Right-handed view space has visible geometry at z_view = -distance (negative Z),
                // so map z_view in [-near, -far] -> clip z in [0, 1]:
                let inv_range = 1.0 / (far - near);
                [
                    [1.0 / half_w, 0.0, 0.0, 0.0],
                    [0.0, 1.0 / half_h, 0.0, 0.0],
                    [0.0, 0.0, -inv_range, 0.0],
                    [0.0, 0.0, -near * inv_range, 1.0],
                ]
            }
        };

        mat4_mul(proj, view)
    }

    /// Column-major Reverse-Z (`near -> 1.0`, `far -> 0.0`) view-projection matrix for
    /// `Depth32Float` rendering of thin coplanar PCB layers (35 µm copper / 55 µm mask)
    /// without Z-fighting at any zoom level.
    pub fn view_proj_matrix_reverse_z(&self, aspect: f32) -> [[f32; 4]; 4] {
        let eye = self.camera_pos();
        let (fwd, right, up) = self.basis();
        let aspect = aspect.max(1e-3);
        let half_fov = (self.fov_y_deg * 0.5).to_radians();

        let view = [
            [right[0], up[0], -fwd[0], 0.0],
            [right[1], up[1], -fwd[1], 0.0],
            [right[2], up[2], -fwd[2], 0.0],
            [-dot3(right, eye), -dot3(up, eye), dot3(fwd, eye), 1.0],
        ];

        let proj = match self.projection {
            ProjectionMode::Perspective => {
                let f = 1.0 / half_fov.tan();
                let near = (self.distance * 0.005).clamp(0.05, 5.0);
                let far = (self.distance * 12.0).max(500.0);
                // Right-handed view z = -near -> clip z/w = 1.0, z = -far -> clip z/w = 0.0
                let inv = 1.0 / (far - near);
                [
                    [f / aspect, 0.0, 0.0, 0.0],
                    [0.0, f, 0.0, 0.0],
                    [0.0, 0.0, near * inv, -1.0],
                    [0.0, 0.0, (near * far) * inv, 0.0],
                ]
            }
            ProjectionMode::Orthographic => {
                let half_h = (self.distance * half_fov.tan()).max(0.5);
                let half_w = half_h * aspect;
                let near = -(self.distance * 4.0).max(200.0);
                let far = (self.distance * 8.0).max(500.0);
                // z_view = -near -> 1.0, z_view = -far -> 0.0
                let inv = 1.0 / (far - near);
                [
                    [1.0 / half_w, 0.0, 0.0, 0.0],
                    [0.0, 1.0 / half_h, 0.0, 0.0],
                    [0.0, 0.0, inv, 0.0],
                    [0.0, 0.0, far * inv, 1.0],
                ]
            }
        };

        mat4_mul(proj, view)
    }

    /// Casts a world-space ray `(origin, unit_dir)` through viewport pixel `(vp_x, vp_y)`
    /// where `(0, 0)` is top-left of the viewport of size `(vp_w, vp_h)`.
    pub fn screen_ray(&self, vp_x: f32, vp_y: f32, vp_w: f32, vp_h: f32) -> ([f32; 3], [f32; 3]) {
        let eye = self.camera_pos();
        let (fwd, right, up) = self.basis();
        let aspect = (vp_w / vp_h.max(1.0)).max(1e-3);
        let tan_half = (self.fov_y_deg * 0.5).to_radians().tan();
        let ndc_x = (vp_x / vp_w.max(1.0)) * 2.0 - 1.0;
        let ndc_y = 1.0 - (vp_y / vp_h.max(1.0)) * 2.0;

        match self.projection {
            ProjectionMode::Perspective => {
                let dir = normalize3([
                    fwd[0] + right[0] * (ndc_x * aspect * tan_half) + up[0] * (ndc_y * tan_half),
                    fwd[1] + right[1] * (ndc_x * aspect * tan_half) + up[1] * (ndc_y * tan_half),
                    fwd[2] + right[2] * (ndc_x * aspect * tan_half) + up[2] * (ndc_y * tan_half),
                ]);
                (eye, dir)
            }
            ProjectionMode::Orthographic => {
                let half_h = (self.distance * tan_half).max(0.5);
                let half_w = half_h * aspect;
                let ox = eye[0] + right[0] * (ndc_x * half_w) + up[0] * (ndc_y * half_h);
                let oy = eye[1] + right[1] * (ndc_x * half_w) + up[1] * (ndc_y * half_h);
                let oz = eye[2] + right[2] * (ndc_x * half_w) + up[2] * (ndc_y * half_h);
                ([ox, oy, oz], fwd)
            }
        }
    }
}

pub struct Pcb3dState {
    pub enabled: bool,
    pub camera: Camera3d,
    pub settings: Pcb3dSettings,
    pub mesh: Arc<PcbMeshData>,
    pub mesh_rev: u64,
    pub mesh_dirty: bool,
    pub model: Arc<PcbModelData>,
    pub model_rev: u64,
    pub model_dirty: bool,
    pub model_building: bool,
    /// Zoom-adaptive ultra-high-res viewport ROI patch (seamless LOD for close-up inspection).
    pub model_lod: Option<Arc<PcbModelData>>,
    pub model_lod_rev: u64,
    pub model_lod_building: bool,
    pub model_lod_gen: u64,
    pub model_lod_mm_per_px: f32,
    pub model_lod_rect_board: Option<Rect>,
    pub lod_camera_sig: [f32; 8],
    pub lod_last_moved: Option<Instant>,
    pub fitted_once: bool,
    /// Locked 3D world-space orbit pivot for the currently active left-drag orbit gesture.
    pub orbit_pivot: Option<[f32; 3]>,
    /// Highlighted picked entity UV box `[min_u, min_v, max_u, max_v]` (active when `max_u > min_u`).
    pub picked_uv: [f32; 4],
}

impl Default for Pcb3dState {
    fn default() -> Self {
        Self {
            enabled: false,
            camera: Camera3d::default(),
            settings: Pcb3dSettings::default(),
            mesh: Arc::new(PcbMeshData::default()),
            mesh_rev: 0,
            mesh_dirty: true,
            model: Arc::new(PcbModelData::default()),
            model_rev: 0,
            model_dirty: true,
            model_building: false,
            model_lod: None,
            model_lod_rev: 0,
            model_lod_building: false,
            model_lod_gen: 1,
            model_lod_mm_per_px: f32::INFINITY,
            model_lod_rect_board: None,
            lod_camera_sig: [f32::NAN; 8],
            lod_last_moved: None,
            fitted_once: false,
            orbit_pivot: None,
            picked_uv: [0.0; 4],
        }
    }
}

impl Pcb3dState {
    pub fn invalidate_model_lod(&mut self) {
        self.model_lod = None;
        self.model_lod_rect_board = None;
        self.model_lod_mm_per_px = f32::INFINITY;
        self.model_lod_gen = self.model_lod_gen.wrapping_add(1).max(1);
    }
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-7);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3])
        .sqrt()
        .max(1e-7);
    [q[0] / l, q[1] / l, q[2] / l, q[3] / l]
}

fn quat_conjugate(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_from_axis_angle(axis: [f32; 3], angle: f32) -> [f32; 4] {
    let a = normalize3(axis);
    let half = angle * 0.5;
    let s = half.sin();
    [a[0] * s, a[1] * s, a[2] * s, half.cos()]
}

fn quat_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let u = [q[0], q[1], q[2]];
    let w = q[3];
    let t = cross3(u, v);
    let t2 = [t[0] * 2.0, t[1] * 2.0, t[2] * 2.0];
    let uxt = cross3(u, t2);
    [
        v[0] + w * t2[0] + uxt[0],
        v[1] + w * t2[1] + uxt[1],
        v[2] + w * t2[2] + uxt[2],
    ]
}

/// Converts an orthonormal column basis `(x_axis, y_axis, z_axis)` to a unit quaternion `[x, y, z, w]`.
fn quat_from_basis(x: [f32; 3], y: [f32; 3], z: [f32; 3]) -> [f32; 4] {
    let m00 = x[0];
    let m01 = y[0];
    let m02 = z[0];
    let m10 = x[1];
    let m11 = y[1];
    let m12 = z[1];
    let m20 = x[2];
    let m21 = y[2];
    let m22 = z[2];
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
    };
    quat_normalize(q)
}

fn mat4_mul(a: [[f32; 4]; 4], b: [[f32; 4]; 4]) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for c in 0..4 {
        for r in 0..4 {
            out[c][r] = (0..4).map(|k| a[k][r] * b[c][k]).sum();
        }
    }
    out
}

fn ray_hit_aabb(
    orig: [f32; 3],
    dir: [f32; 3],
    half: [f32; 3],
    allow_negative_t: bool,
) -> Option<[f32; 3]> {
    let mut t_min = if allow_negative_t {
        f32::NEG_INFINITY
    } else {
        0.0
    };
    let mut t_max = f32::INFINITY;
    for i in 0..3 {
        let min_b = -half[i];
        let max_b = half[i];
        if dir[i].abs() < 1e-7 {
            if orig[i] < min_b || orig[i] > max_b {
                return None;
            }
        } else {
            let inv = 1.0 / dir[i];
            let mut t0 = (min_b - orig[i]) * inv;
            let mut t1 = (max_b - orig[i]) * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            t_min = t_min.max(t0);
            t_max = t_max.min(t1);
            if t_min > t_max {
                return None;
            }
        }
    }
    let t = if allow_negative_t || t_min >= 0.0 {
        t_min
    } else if t_max >= 0.0 {
        t_max
    } else {
        return None;
    };
    Some([
        orig[0] + dir[0] * t,
        orig[1] + dir[1] * t,
        orig[2] + dir[2] * t,
    ])
}

/// Finds the exact point on axis-aligned box `[-half..half]` closest to the ray `orig + t * dir`
/// (`t >= 0` when `!allow_negative_t`, unbounded when `allow_negative_t`).
fn nearest_point_on_aabb_to_ray(
    orig: [f32; 3],
    dir: [f32; 3],
    half: [f32; 3],
    allow_negative_t: bool,
) -> [f32; 3] {
    let mut breaks = Vec::with_capacity(8);
    if !allow_negative_t {
        breaks.push(0.0f32);
    }
    for i in 0..3 {
        if dir[i].abs() > 1e-7 {
            let inv = 1.0 / dir[i];
            for bound in [-half[i], half[i]] {
                let t = (bound - orig[i]) * inv;
                if t.is_finite() && (allow_negative_t || t >= 0.0) {
                    breaks.push(t);
                }
            }
        }
    }
    breaks.sort_by(|a, b| a.total_cmp(b));
    breaks.dedup_by(|a, b| (*a - *b).abs() < 1e-5);

    let min_t = if allow_negative_t {
        f32::NEG_INFINITY
    } else {
        0.0
    };
    let mut intervals: Vec<(f32, f32)> = Vec::with_capacity(breaks.len() + 2);
    if breaks.is_empty() {
        intervals.push((min_t, f32::INFINITY));
    } else {
        if allow_negative_t {
            intervals.push((f32::NEG_INFINITY, breaks[0]));
        }
        for w in breaks.windows(2) {
            intervals.push((w[0], w[1]));
        }
        if let Some(&last) = breaks.last() {
            intervals.push((last, f32::INFINITY));
        }
    }

    let mut best_d2 = f32::INFINITY;
    let mut best_pt = [0.0f32; 3];

    for (lo, hi) in intervals {
        let mid = match (lo.is_finite(), hi.is_finite()) {
            (true, true) => 0.5 * (lo + hi),
            (false, true) => hi - 1.0,
            (true, false) => lo + 1.0,
            (false, false) => 0.0,
        };
        // On `(lo, hi)`, each coordinate outside `[-half[i], half[i]]` contributes `(o_i - c_i + t * d_i)^2`.
        let mut a = 0.0f32;
        let mut b = 0.0f32;
        for i in 0..3 {
            let p_mid = orig[i] + mid * dir[i];
            if p_mid < -half[i] {
                let c = -half[i];
                a += dir[i] * dir[i];
                b += dir[i] * (orig[i] - c);
            } else if p_mid > half[i] {
                let c = half[i];
                a += dir[i] * dir[i];
                b += dir[i] * (orig[i] - c);
            }
        }
        let t_cand = if a > 1e-12 {
            (-b / a).clamp(lo, hi)
        } else if lo.is_finite() {
            lo
        } else if hi.is_finite() {
            hi
        } else {
            0.0
        };
        let ray_pt = [
            orig[0] + dir[0] * t_cand,
            orig[1] + dir[1] * t_cand,
            orig[2] + dir[2] * t_cand,
        ];
        let clamped = [
            ray_pt[0].clamp(-half[0], half[0]),
            ray_pt[1].clamp(-half[1], half[1]),
            ray_pt[2].clamp(-half[2], half[2]),
        ];
        let dx = ray_pt[0] - clamped[0];
        let dy = ray_pt[1] - clamped[1];
        let dz = ray_pt[2] - clamped[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 < best_d2 {
            best_d2 = d2;
            best_pt = clamped;
        }
    }

    best_pt
}

fn plane_hit_through_target(
    orig: [f32; 3],
    dir: [f32; 3],
    target: [f32; 3],
    normal: [f32; 3],
) -> [f32; 3] {
    let denom = dot3(dir, normal);
    if denom.abs() < 1e-6 {
        return target;
    }
    let to_target = [
        target[0] - orig[0],
        target[1] - orig[1],
        target[2] - orig[2],
    ];
    let t = dot3(to_target, normal) / denom;
    [
        orig[0] + dir[0] * t,
        orig[1] + dir[1] * t,
        orig[2] + dir[2] * t,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_ndc(vp: [[f32; 4]; 4], p: [f32; 3]) -> [f32; 2] {
        let x = vp[0][0] * p[0] + vp[1][0] * p[1] + vp[2][0] * p[2] + vp[3][0];
        let y = vp[0][1] * p[0] + vp[1][1] * p[1] + vp[2][1] * p[2] + vp[3][1];
        let w = vp[0][3] * p[0] + vp[1][3] * p[1] + vp[2][3] * p[2] + vp[3][3];
        [x / w, y / w]
    }

    #[test]
    fn camera3d_center_ray_hits_origin_in_both_projections_and_orbit_modes() {
        for proj in ProjectionMode::ALL {
            for orbit in OrbitMode::ALL {
                let mut cam = Camera3d::default();
                cam.set_projection(proj);
                cam.set_orbit_mode(orbit);
                cam.apply_preset(Camera3dPreset::Isometric, 40.0, 30.0);
                if orbit == OrbitMode::Freeform {
                    cam.orbit(45.0, -30.0);
                }
                let (orig, dir) = cam.screen_ray(400.0, 300.0, 800.0, 600.0);
                let t = -orig[2] / dir[2];
                assert!(t > 0.0, "{proj:?}/{orbit:?}: t={t}");
                let hx = orig[0] + dir[0] * t;
                let hy = orig[1] + dir[1] * t;
                assert!(
                    hx.abs() < 1e-2 && hy.abs() < 1e-2,
                    "{proj:?}/{orbit:?}: center ray hit ({hx}, {hy})"
                );
            }
        }
    }

    #[test]
    fn camera3d_zoom_at_keeps_cursor_anchor_fixed() {
        for proj in ProjectionMode::ALL {
            for orbit in OrbitMode::ALL {
                let mut cam = Camera3d::default();
                cam.set_projection(proj);
                cam.set_orbit_mode(orbit);
                cam.apply_preset(Camera3dPreset::Isometric, 60.0, 40.0);
                if orbit == OrbitMode::Freeform {
                    cam.orbit(25.0, -18.0);
                }

                let (vp_x, vp_y, vp_w, vp_h) = (610.0, 180.0, 800.0, 600.0);
                let aspect = vp_w / vp_h;
                let (orig, dir) = cam.screen_ray(vp_x, vp_y, vp_w, vp_h);
                let t = -orig[2] / dir[2];
                let anchor = [orig[0] + dir[0] * t, orig[1] + dir[1] * t, 0.0];

                let ndc_before = project_ndc(cam.view_proj_matrix(aspect), anchor);
                cam.zoom_at(3.0, vp_x, vp_y, vp_w, vp_h);
                let ndc_after = project_ndc(cam.view_proj_matrix(aspect), anchor);

                assert!(
                    (ndc_before[0] - ndc_after[0]).abs() < 1e-3
                        && (ndc_before[1] - ndc_after[1]).abs() < 1e-3,
                    "{proj:?}/{orbit:?}: anchor moved from {ndc_before:?} to {ndc_after:?}"
                );
            }
        }
    }

    #[test]
    fn camera3d_reverse_z_orders_closer_points_with_greater_depth() {
        for proj in ProjectionMode::ALL {
            let mut cam = Camera3d::default();
            cam.set_projection(proj);
            cam.apply_preset(Camera3dPreset::Isometric, 50.0, 40.0);
            let vp = cam.view_proj_matrix_reverse_z(4.0 / 3.0);
            let eye = cam.camera_pos();
            let (fwd, _, _) = cam.basis();
            let p_near = [
                eye[0] + fwd[0] * (cam.distance - 1.0),
                eye[1] + fwd[1] * (cam.distance - 1.0),
                eye[2] + fwd[2] * (cam.distance - 1.0),
            ];
            let p_far = [
                eye[0] + fwd[0] * (cam.distance + 1.0),
                eye[1] + fwd[1] * (cam.distance + 1.0),
                eye[2] + fwd[2] * (cam.distance + 1.0),
            ];
            let ndc_z = |p: [f32; 3]| {
                let z = vp[0][2] * p[0] + vp[1][2] * p[1] + vp[2][2] * p[2] + vp[3][2];
                let w = vp[0][3] * p[0] + vp[1][3] * p[1] + vp[2][3] * p[2] + vp[3][3];
                z / w
            };
            let zn = ndc_z(p_near);
            let zf = ndc_z(p_far);
            assert!(
                zn > zf && zn <= 1.0 && zf >= 0.0,
                "{proj:?}: expected 0 <= zf < zn <= 1, got zn={zn}, zf={zf}"
            );
        }
    }

    #[test]
    fn camera3d_orbit_around_keeps_pivot_fixed_after_panning() {
        let board_half = [30.0f32, 20.0, 0.8];
        let (vp_w, vp_h) = (800.0f32, 600.0f32);
        let aspect = vp_w / vp_h;
        for proj in ProjectionMode::ALL {
            for orbit in OrbitMode::ALL {
                let mut cam = Camera3d::default();
                cam.set_projection(proj);
                cam.set_orbit_mode(orbit);
                cam.apply_preset(Camera3dPreset::Isometric, 60.0, 40.0);

                // Pan far off-center first (the exact scenario that used to throw rotation off)
                cam.pan(180.0, -140.0, vp_h);

                // Pick a point on the PCB (e.g. near a corner) and project it to screen pixels
                let target_pt = [20.0f32, -12.0, 0.8];
                let ndc_pt = project_ndc(cam.view_proj_matrix(aspect), target_pt);
                let vp_x = (ndc_pt[0] + 1.0) * 0.5 * vp_w;
                let vp_y = (1.0 - ndc_pt[1]) * 0.5 * vp_h;

                let pivot = cam.pick_orbit_pivot(vp_x, vp_y, vp_w, vp_h, board_half);
                assert!(
                    (pivot[0] - target_pt[0]).abs() < 0.2
                        && (pivot[1] - target_pt[1]).abs() < 0.2
                        && (pivot[2] - target_pt[2]).abs() < 0.2,
                    "{proj:?}/{orbit:?}: picked pivot {pivot:?} != {target_pt:?}"
                );

                let ndc_before = project_ndc(cam.view_proj_matrix(aspect), pivot);
                cam.orbit_around(65.0, -35.0, pivot);
                cam.orbit_around(-25.0, 20.0, pivot);
                let ndc_after = project_ndc(cam.view_proj_matrix(aspect), pivot);

                assert!(
                    (ndc_before[0] - ndc_after[0]).abs() < 1e-3
                        && (ndc_before[1] - ndc_after[1]).abs() < 1e-3,
                    "{proj:?}/{orbit:?}: pivot drifted on screen from {ndc_before:?} to {ndc_after:?}"
                );
            }
        }
    }

    #[test]
    fn camera3d_pick_orbit_pivot_in_empty_space_clamps_to_nearest_point_on_pcb() {
        let board_half = [30.0f32, 20.0, 0.8];
        let (vp_w, vp_h) = (800.0f32, 600.0f32);
        for proj in ProjectionMode::ALL {
            let mut cam = Camera3d::default();
            cam.set_projection(proj);
            cam.apply_preset(Camera3dPreset::Isometric, 60.0, 40.0);
            cam.pan(220.0, -160.0, vp_h);

            // Click far off in empty space in all four viewport corners
            for (vp_x, vp_y) in [(10.0, 10.0), (790.0, 10.0), (10.0, 590.0), (790.0, 590.0)] {
                let pivot = cam.pick_orbit_pivot(vp_x, vp_y, vp_w, vp_h, board_half);
                assert!(
                    pivot[0].abs() <= board_half[0] + 1e-3
                        && pivot[1].abs() <= board_half[1] + 1e-3
                        && pivot[2].abs() <= board_half[2] + 1e-3,
                    "{proj:?} at ({vp_x},{vp_y}): pivot {pivot:?} outside PCB box"
                );
            }

            // Also test edge-on view clicking above the horizon (where ray misses z=0 plane)
            cam.apply_preset(Camera3dPreset::FrontEdge, 60.0, 40.0);
            let pivot = cam.pick_orbit_pivot(400.0, 10.0, vp_w, vp_h, board_half);
            assert!(
                pivot[0].abs() <= board_half[0] + 1e-3
                    && pivot[1].abs() <= board_half[1] + 1e-3
                    && pivot[2].abs() <= board_half[2] + 1e-3,
                "{proj:?} edge-on above horizon: pivot {pivot:?} outside PCB box"
            );
        }
    }
}
