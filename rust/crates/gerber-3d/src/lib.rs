//! 2D boolean resolution, 3D extrusion, 3D PCB substrate mesh generation, and STL/GLB export.

pub mod pcb_mesh;
pub mod pcb_model;
pub mod step;
pub mod wire;
pub use pcb_mesh::{
    PCB_KIND_BOTTOM, PCB_KIND_EDGE, PCB_KIND_PLATED_HOLE, PCB_KIND_TOP, PCB_KIND_UNPLATED_HOLE,
    PcbMeshData, PcbVertex, build_pcb_mesh, build_pcb_mesh_with_options, export_glb,
    export_glb_bytes,
};
pub use pcb_model::{
    COPPER_THICKNESS_MM, MASK_HEIGHT_MM, ModelMeshBucket, PASTE_THICKNESS_MM, PcbModelData,
    PcbModelInput, PcbStackupShapes, SILK_THICKNESS_MM, build_pcb_model, export_model_glb,
    export_model_glb_bytes, export_stackup_glb, export_stackup_glb_bytes,
    resolve_pcb_stackup_shapes,
};
pub use step::{
    StepExportColors, export_model_step, export_model_step_bytes, export_stackup_step_bytes,
};
pub use wire::{decode_pcb_mesh, decode_pcb_model, encode_pcb_mesh, encode_pcb_model};

use std::io::Write;
use std::path::Path;

use gerber_lib::{
    GerberDraw, GerberDrawElement, GerberFile, GerberNet, GerberPolarity, GerberResult, Rect,
    deg_to_rad,
};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_overlay::mesh::float::outline::offset::OutlineOffset;
use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
use i_triangle::float::triangulatable::Triangulatable;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TesselationQuality {
    Low = 0,
    #[default]
    Medium = 1,
    High = 2,
}

impl TesselationQuality {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Low,
            2 => Self::High,
            _ => Self::Medium,
        }
    }

    pub fn max_deviation_mm(self) -> f64 {
        match self {
            Self::Low => 0.004,
            Self::Medium => 0.002,
            Self::High => 0.0005,
        }
    }

    pub fn max_angle_deg(self) -> f64 {
        match self {
            Self::Low => 10.0,
            Self::Medium => 7.5,
            Self::High => 5.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Vec3f {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

struct ContourEntry {
    path: Vec<[f64; 2]>,
    polarity: GerberPolarity,
}

pub struct Gerber3dDrawer {
    pub quality: TesselationQuality,
    max_deviation_mm: f64,
    max_angle_deg: f64,
    clip_rect: Option<Rect>,
    pending_contours: Vec<ContourEntry>,
    pub resolved_shapes: Vec<Vec<Vec<[f64; 2]>>>,
    pub mesh_vertices: Vec<Vec3f>,
    pub mesh_indices: Vec<u32>,
    pub extruded_depth: f64,
    pub has_mesh: bool,
}

impl Default for Gerber3dDrawer {
    fn default() -> Self {
        Self::new(TesselationQuality::Medium)
    }
}

fn is_clockwise(points: &[[f64; 2]]) -> bool {
    let n = points.len();
    if n < 3 {
        return false;
    }
    let mut sum = 0.0;
    let mut prev = n - 1;
    for i in 0..n {
        sum += (points[prev][0] - points[i][0]) * (points[prev][1] + points[i][1]);
        prev = i;
    }
    sum < 0.0
}

fn point_to_segment_dist_sq(px: f64, py: f64, ax: f64, ay: f64, bx: f64, by: f64) -> f64 {
    let dx = bx - ax;
    let dy = by - ay;
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cx = ax + t * dx - px;
    let cy = ay + t * dy - py;
    cx * cx + cy * cy
}

struct EdgeGrid {
    origin_x: f64,
    origin_y: f64,
    cell_size: f64,
    query_radius: f64,
    search_r: i32,
    nx: usize,
    ny: usize,
    cells: Vec<Vec<[f64; 4]>>,
}

impl EdgeGrid {
    fn build(shapes: &[Vec<Vec<[f64; 2]>>], max_query_dist: f64) -> Self {
        const MAX_GRID_DIM: usize = 512;
        let mut grid = Self {
            origin_x: 0.0,
            origin_y: 0.0,
            cell_size: 0.0,
            query_radius: max_query_dist,
            search_r: 0,
            nx: 0,
            ny: 0,
            cells: Vec::new(),
        };
        if max_query_dist <= 0.0 || shapes.is_empty() {
            return grid;
        }
        let mut lo_x = f64::MAX;
        let mut lo_y = f64::MAX;
        let mut hi_x = -f64::MAX;
        let mut hi_y = -f64::MAX;
        let mut has_points = false;
        for shape in shapes {
            for contour in shape {
                for &pt in contour {
                    has_points = true;
                    lo_x = lo_x.min(pt[0]);
                    lo_y = lo_y.min(pt[1]);
                    hi_x = hi_x.max(pt[0]);
                    hi_y = hi_y.max(pt[1]);
                }
            }
        }
        if !has_points {
            return grid;
        }
        let span_x = hi_x - lo_x;
        let span_y = hi_y - lo_y;
        let max_span = span_x.max(span_y);
        if max_span <= 0.0 {
            return grid;
        }
        grid.cell_size = max_query_dist.max(max_span / MAX_GRID_DIM as f64);
        grid.search_r = (max_query_dist / grid.cell_size).ceil() as i32 + 1;
        grid.origin_x = lo_x;
        grid.origin_y = lo_y;
        grid.nx = ((span_x / grid.cell_size) as usize + 3).min(MAX_GRID_DIM);
        grid.ny = ((span_y / grid.cell_size) as usize + 3).min(MAX_GRID_DIM);
        grid.cells = vec![Vec::new(); grid.nx * grid.ny];

        for shape in shapes {
            for contour in shape {
                let n = contour.len();
                for i in 0..n {
                    let j = (i + 1) % n;
                    let seg = [contour[i][0], contour[i][1], contour[j][0], contour[j][1]];
                    let gx0 = (((seg[0].min(seg[2]) - grid.origin_x) / grid.cell_size).floor()
                        as isize)
                        .clamp(0, (grid.nx - 1) as isize) as usize;
                    let gy0 = (((seg[1].min(seg[3]) - grid.origin_y) / grid.cell_size).floor()
                        as isize)
                        .clamp(0, (grid.ny - 1) as isize) as usize;
                    let gx1 = (((seg[0].max(seg[2]) - grid.origin_x) / grid.cell_size).floor()
                        as isize)
                        .clamp(0, (grid.nx - 1) as isize) as usize;
                    let gy1 = (((seg[1].max(seg[3]) - grid.origin_y) / grid.cell_size).floor()
                        as isize)
                        .clamp(0, (grid.ny - 1) as isize) as usize;
                    for gy in gy0..=gy1 {
                        for gx in gx0..=gx1 {
                            grid.cells[gy * grid.nx + gx].push(seg);
                        }
                    }
                }
            }
        }
        grid
    }

    fn min_distance(&self, px: f64, py: f64) -> f64 {
        if self.cell_size <= 0.0 || self.nx == 0 || self.ny == 0 {
            return self.query_radius * 2.0;
        }
        let gx = ((px - self.origin_x) / self.cell_size).floor() as i32;
        let gy = ((py - self.origin_y) / self.cell_size).floor() as i32;
        let mut best_sq = self.query_radius * self.query_radius * 4.0;
        for dy in -self.search_r..=self.search_r {
            for dx in -self.search_r..=self.search_r {
                let cx = gx + dx;
                let cy = gy + dy;
                if cx < 0 || cx >= self.nx as i32 || cy < 0 || cy >= self.ny as i32 {
                    continue;
                }
                for seg in &self.cells[cy as usize * self.nx + cx as usize] {
                    let d = point_to_segment_dist_sq(px, py, seg[0], seg[1], seg[2], seg[3]);
                    if d < best_sq {
                        best_sq = d;
                    }
                }
            }
        }
        best_sq.sqrt()
    }
}

impl Gerber3dDrawer {
    pub fn new(quality: TesselationQuality) -> Self {
        Self {
            quality,
            max_deviation_mm: quality.max_deviation_mm(),
            max_angle_deg: quality.max_angle_deg(),
            clip_rect: None,
            pending_contours: Vec::new(),
            resolved_shapes: Vec::new(),
            mesh_vertices: Vec::new(),
            mesh_indices: Vec::new(),
            extruded_depth: 0.0,
            has_mesh: false,
        }
    }

    /// Creates a drawer with explicit chord deviation, angular step limit, and an optional
    /// board-space spatial clip window (for ultra-fast zoomed LOD patches).
    pub fn with_limits(max_deviation_mm: f64, max_angle_deg: f64, clip_rect: Option<Rect>) -> Self {
        Self {
            quality: TesselationQuality::High,
            max_deviation_mm: max_deviation_mm.max(1e-5),
            max_angle_deg: max_angle_deg.clamp(0.5, 45.0),
            clip_rect,
            pending_contours: Vec::new(),
            resolved_shapes: Vec::new(),
            mesh_vertices: Vec::new(),
            mesh_indices: Vec::new(),
            extruded_depth: 0.0,
            has_mesh: false,
        }
    }

    pub fn set_gerber(&mut self, file: &GerberFile) {
        self.pending_contours.clear();
        self.resolved_shapes.clear();
        self.mesh_vertices.clear();
        self.mesh_indices.clear();
        self.has_mesh = false;
        let _ = file.draw(self);
        self.resolve_2d();
        if let Some(roi) = self.clip_rect
            && !self.resolved_shapes.is_empty()
        {
            let r = roi.normalize();
            let clip_poly = vec![vec![
                [r.min_pos.x, r.min_pos.y],
                [r.max_pos.x, r.min_pos.y],
                [r.max_pos.x, r.max_pos.y],
                [r.min_pos.x, r.max_pos.y],
            ]];
            self.resolved_shapes = self.resolved_shapes.overlay_as::<i64>(
                &clip_poly,
                OverlayRule::Intersect,
                FillRule::NonZero,
            );
        }
    }

    pub fn resolve_2d(&mut self) {
        if self.pending_contours.is_empty() {
            return;
        }
        let mut result: Vec<Vec<Vec<[f64; 2]>>> = Vec::new();
        let pending = std::mem::take(&mut self.pending_contours);
        let mut i = 0;
        while i < pending.len() {
            let current_polarity = pending[i].polarity;
            let mut batch: Vec<Vec<[f64; 2]>> = Vec::new();
            while i < pending.len() && pending[i].polarity == current_polarity {
                batch.push(pending[i].path.clone());
                i += 1;
            }
            let should_fill = current_polarity != GerberPolarity::Clear;
            if result.is_empty() && should_fill {
                let empty: Vec<Vec<[f64; 2]>> = Vec::new();
                result = batch.overlay_as::<i64>(&empty, OverlayRule::Subject, FillRule::NonZero);
            } else if !batch.is_empty() {
                let rule = if current_polarity == GerberPolarity::Clear {
                    OverlayRule::Difference
                } else {
                    OverlayRule::Union
                };
                result = result.overlay_as::<i64>(&batch, rule, FillRule::NonZero);
            }
        }
        self.resolved_shapes = result;
    }

    pub fn extrude(&mut self, z_bot: f64, z_top: f64) {
        self.mesh_vertices.clear();
        self.mesh_indices.clear();
        self.extruded_depth = z_top - z_bot;
        let shapes = self.resolved_shapes.clone();
        self.extrude_flat_shapes(&shapes, z_bot as f32, z_top as f32);
        self.has_mesh = true;
    }

    fn extrude_flat_shapes(&mut self, shapes: &[Vec<Vec<[f64; 2]>>], z_bot: f32, z_top: f32) {
        for shape in shapes {
            if shape.is_empty() || shape[0].len() < 3 {
                continue;
            }
            let tri = shape.as_slice().triangulate_as::<i64>().to_triangulation::<u32>();
            if tri.points.is_empty() || tri.indices.is_empty() {
                continue;
            }
            let base_bot = self.mesh_vertices.len() as u32;
            for p in &tri.points {
                self.mesh_vertices.push(Vec3f {
                    x: p[0] as f32,
                    y: p[1] as f32,
                    z: z_bot,
                });
            }
            for t in tri.indices.as_chunks::<3>().0 {
                self.mesh_indices.push(base_bot + t[0]);
                self.mesh_indices.push(base_bot + t[2]);
                self.mesh_indices.push(base_bot + t[1]);
            }

            let base_top = self.mesh_vertices.len() as u32;
            for p in &tri.points {
                self.mesh_vertices.push(Vec3f {
                    x: p[0] as f32,
                    y: p[1] as f32,
                    z: z_top,
                });
            }
            for t in tri.indices.as_chunks::<3>().0 {
                self.mesh_indices.push(base_top + t[0]);
                self.mesh_indices.push(base_top + t[1]);
                self.mesh_indices.push(base_top + t[2]);
            }

            for contour in shape {
                let n = contour.len();
                for i in 0..n {
                    let j = (i + 1) % n;
                    let x0 = contour[i][0] as f32;
                    let y0 = contour[i][1] as f32;
                    let x1 = contour[j][0] as f32;
                    let y1 = contour[j][1] as f32;
                    let base = self.mesh_vertices.len() as u32;
                    self.mesh_vertices.extend_from_slice(&[
                        Vec3f { x: x0, y: y0, z: z_bot },
                        Vec3f { x: x1, y: y1, z: z_bot },
                        Vec3f { x: x1, y: y1, z: z_top },
                        Vec3f { x: x0, y: y0, z: z_top },
                    ]);
                    self.mesh_indices.extend_from_slice(&[
                        base,
                        base + 1,
                        base + 2,
                        base,
                        base + 2,
                        base + 3,
                    ]);
                }
            }
        }
    }

    pub fn extrude_two_shell(
        &mut self,
        reference_shapes: &[Vec<Vec<[f64; 2]>>],
        z_bot_on_ref: f64,
        z_top_on_ref: f64,
        z_bot_off_ref: f64,
        z_top_off_ref: f64,
    ) {
        self.mesh_vertices.clear();
        self.mesh_indices.clear();
        let layer_shapes = self.resolved_shapes.clone();
        if layer_shapes.is_empty() {
            self.has_mesh = true;
            return;
        }
        let draft_width = (z_top_on_ref - z_top_off_ref)
            .abs()
            .max((z_bot_on_ref - z_bot_off_ref).abs());
        let ref_vec: Vec<Vec<Vec<[f64; 2]>>> = reference_shapes.to_vec();
        let style = OutlineStyle::new(draft_width).line_join(LineJoin::Round(0.25));
        let inflated_ref = ref_vec.outline_as::<i64>(&style);

        let on_ref = layer_shapes.overlay_as::<i64>(
            &ref_vec,
            OverlayRule::Intersect,
            FillRule::NonZero,
        );
        self.extrude_flat_shapes(&on_ref, z_bot_on_ref as f32, z_top_on_ref as f32);

        let off_ref = layer_shapes.overlay_as::<i64>(
            &inflated_ref,
            OverlayRule::Difference,
            FillRule::NonZero,
        );
        self.extrude_flat_shapes(&off_ref, z_bot_off_ref as f32, z_top_off_ref as f32);

        let in_inflated = layer_shapes.overlay_as::<i64>(
            &inflated_ref,
            OverlayRule::Intersect,
            FillRule::NonZero,
        );
        let draft_band = in_inflated.overlay_as::<i64>(
            &ref_vec,
            OverlayRule::Difference,
            FillRule::NonZero,
        );
        self.extrude_conformal_shapes(
            &draft_band,
            reference_shapes,
            draft_width,
            z_bot_on_ref as f32,
            z_top_on_ref as f32,
            z_bot_off_ref as f32,
            z_top_off_ref as f32,
        );
        self.has_mesh = true;
    }

    #[allow(clippy::too_many_arguments)]
    fn extrude_conformal_shapes(
        &mut self,
        band_shapes: &[Vec<Vec<[f64; 2]>>],
        reference_shapes: &[Vec<Vec<[f64; 2]>>],
        draft_width: f64,
        z_bot_on: f32,
        z_top_on: f32,
        z_bot_off: f32,
        z_top_off: f32,
    ) {
        if band_shapes.is_empty() {
            return;
        }
        let grid = EdgeGrid::build(reference_shapes, draft_width);
        let compute_t = |x: f64, y: f64| -> f32 {
            if draft_width > 0.0 {
                (grid.min_distance(x, y) / draft_width).min(1.0) as f32
            } else {
                1.0
            }
        };
        let lerp = |a: f32, b: f32, t: f32| a + t * (b - a);

        for shape in band_shapes {
            if shape.is_empty() || shape[0].len() < 3 {
                continue;
            }
            let tri = shape.as_slice().triangulate_as::<i64>().to_triangulation::<u32>();
            if tri.points.is_empty() || tri.indices.is_empty() {
                continue;
            }
            let vt: Vec<f32> = tri.points.iter().map(|p| compute_t(p[0], p[1])).collect();

            let base_bot = self.mesh_vertices.len() as u32;
            for (p, &t) in tri.points.iter().zip(&vt) {
                self.mesh_vertices.push(Vec3f {
                    x: p[0] as f32,
                    y: p[1] as f32,
                    z: lerp(z_bot_on, z_bot_off, t),
                });
            }
            for t in tri.indices.as_chunks::<3>().0 {
                self.mesh_indices.push(base_bot + t[0]);
                self.mesh_indices.push(base_bot + t[2]);
                self.mesh_indices.push(base_bot + t[1]);
            }

            let base_top = self.mesh_vertices.len() as u32;
            for (p, &t) in tri.points.iter().zip(&vt) {
                self.mesh_vertices.push(Vec3f {
                    x: p[0] as f32,
                    y: p[1] as f32,
                    z: lerp(z_top_on, z_top_off, t),
                });
            }
            for t in tri.indices.as_chunks::<3>().0 {
                self.mesh_indices.push(base_top + t[0]);
                self.mesh_indices.push(base_top + t[1]);
                self.mesh_indices.push(base_top + t[2]);
            }

            for contour in shape {
                let n = contour.len();
                for i in 0..n {
                    let j = (i + 1) % n;
                    let t0 = compute_t(contour[i][0], contour[i][1]);
                    let t1 = compute_t(contour[j][0], contour[j][1]);
                    let x0 = contour[i][0] as f32;
                    let y0 = contour[i][1] as f32;
                    let x1 = contour[j][0] as f32;
                    let y1 = contour[j][1] as f32;
                    let base = self.mesh_vertices.len() as u32;
                    self.mesh_vertices.extend_from_slice(&[
                        Vec3f { x: x0, y: y0, z: lerp(z_bot_on, z_bot_off, t0) },
                        Vec3f { x: x1, y: y1, z: lerp(z_bot_on, z_bot_off, t1) },
                        Vec3f { x: x1, y: y1, z: lerp(z_top_on, z_top_off, t1) },
                        Vec3f { x: x0, y: y0, z: lerp(z_top_on, z_top_off, t0) },
                    ]);
                    self.mesh_indices.extend_from_slice(&[
                        base,
                        base + 1,
                        base + 2,
                        base,
                        base + 2,
                        base + 3,
                    ]);
                }
            }
        }
    }

    pub fn export_stl_bytes(&self) -> std::io::Result<Vec<u8>> {
        if !self.has_mesh {
            return Err(std::io::Error::other("no mesh data"));
        }
        let total_triangles = self.mesh_indices.len() / 3;
        let num_triangles = u32::try_from(total_triangles)
            .map_err(|_| std::io::Error::other("triangle count exceeds binary STL u32 limit"))?;

        let mut buf = Vec::with_capacity(84 + (num_triangles as usize) * 50);
        let mut header = [0u8; 80];
        let label = b"gerber_viewer STL export";
        header[..label.len()].copy_from_slice(label);
        buf.extend_from_slice(&header);
        buf.extend_from_slice(&num_triangles.to_le_bytes());

        for t in 0..(num_triangles as usize) {
            let v0 = self.mesh_vertices[self.mesh_indices[t * 3] as usize];
            let v1 = self.mesh_vertices[self.mesh_indices[t * 3 + 1] as usize];
            let v2 = self.mesh_vertices[self.mesh_indices[t * 3 + 2] as usize];

            let ax = v1.x - v0.x;
            let ay = v1.y - v0.y;
            let az = v1.z - v0.z;
            let bx = v2.x - v0.x;
            let by = v2.y - v0.y;
            let bz = v2.z - v0.z;
            let mut nx = ay * bz - az * by;
            let mut ny = az * bx - ax * bz;
            let mut nz = ax * by - ay * bx;
            let len = (nx * nx + ny * ny + nz * nz).sqrt();
            if len > 0.0 {
                nx /= len;
                ny /= len;
                nz /= len;
            }

            for f in [nx, ny, nz, v0.x, v0.y, v0.z, v1.x, v1.y, v1.z, v2.x, v2.y, v2.z] {
                buf.extend_from_slice(&f.to_le_bytes());
            }
            buf.extend_from_slice(&0u16.to_le_bytes());
        }
        Ok(buf)
    }

    pub fn export_stl(&self, filepath: &Path) -> std::io::Result<()> {
        let bytes = self.export_stl_bytes()?;
        let file = std::fs::File::create(filepath)?;
        let mut w = std::io::BufWriter::new(file);
        w.write_all(&bytes)?;
        w.flush()
    }
}

impl GerberDraw for Gerber3dDrawer {
    fn fill_elements(
        &mut self,
        elements: &[GerberDrawElement],
        polarity: GerberPolarity,
        _net: &GerberNet,
    ) -> GerberResult {
        const THRESHOLD: f64 = 1e-12;
        if let Some(roi) = self.clip_rect {
            let mut min_x = f64::INFINITY;
            let mut min_y = f64::INFINITY;
            let mut max_x = f64::NEG_INFINITY;
            let mut max_y = f64::NEG_INFINITY;
            for &el in elements {
                match el {
                    GerberDrawElement::Line { start, end } => {
                        min_x = min_x.min(start.x).min(end.x);
                        min_y = min_y.min(start.y).min(end.y);
                        max_x = max_x.max(start.x).max(end.x);
                        max_y = max_y.max(start.y).max(end.y);
                    }
                    GerberDrawElement::Arc { center, radius, .. } => {
                        let r = radius.abs();
                        min_x = min_x.min(center.x - r);
                        min_y = min_y.min(center.y - r);
                        max_x = max_x.max(center.x + r);
                        max_y = max_y.max(center.y + r);
                    }
                }
            }
            const PAD: f64 = 0.02;
            if max_x < roi.min_pos.x - PAD
                || min_x > roi.max_pos.x + PAD
                || max_y < roi.min_pos.y - PAD
                || min_y > roi.max_pos.y + PAD
            {
                return Ok(());
            }
        }

        let max_deviation = self.max_deviation_mm;
        let max_angle = self.max_angle_deg;
        let mut temp_points: Vec<[f64; 2]> = Vec::new();

        let add_point = |pts: &mut Vec<[f64; 2]>, x: f64, y: f64| {
            if pts
                .last()
                .is_none_or(|p| (p[0] - x).abs() > THRESHOLD || (p[1] - y).abs() > THRESHOLD)
            {
                pts.push([x, y]);
            }
        };

        for &el in elements {
            match el {
                GerberDrawElement::Line { end, .. } => {
                    add_point(&mut temp_points, end.x, end.y);
                }
                GerberDrawElement::Arc {
                    center,
                    start_degrees,
                    end_degrees,
                    radius,
                } => {
                    let span = (end_degrees - start_degrees).abs();
                    if span <= 0.0 {
                        let rad = deg_to_rad(start_degrees);
                        add_point(
                            &mut temp_points,
                            center.x + rad.cos() * radius,
                            center.y + rad.sin() * radius,
                        );
                    } else {
                        let r = radius.abs();
                        let chord_deg = if r > max_deviation && max_deviation > 0.0 {
                            let cos_val = (1.0 - max_deviation / r).clamp(-1.0, 1.0);
                            2.0 * gerber_lib::rad_to_deg(cos_val.acos())
                        } else {
                            span
                        };
                        let arc_deg = chord_deg.min(max_angle);
                        let min_steps = if span >= 359.0 { 16.0 } else { 2.0 };
                        let steps = if arc_deg > 0.0 && arc_deg.is_finite() {
                            (span / arc_deg).ceil().clamp(min_steps, 4096.0) as usize
                        } else {
                            min_steps as usize
                        };
                        for i in 0..=steps {
                            let t = start_degrees + (end_degrees - start_degrees) * (i as f64 / steps as f64);
                            let rad = deg_to_rad(t);
                            add_point(
                                &mut temp_points,
                                center.x + rad.cos() * radius,
                                center.y + rad.sin() * radius,
                            );
                        }
                    }
                }
            }
        }

        if temp_points.len() < 3 {
            return Ok(());
        }
        if temp_points.first() == temp_points.last() {
            temp_points.pop();
        }
        if temp_points.len() < 3 {
            return Ok(());
        }
        if is_clockwise(&temp_points) {
            temp_points.reverse();
        }
        self.pending_contours.push(ContourEntry {
            path: temp_points,
            polarity,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extrude_and_export_binary_stl() {
        let gbr = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,2.0*%\n%ADD11R,6.0X4.0*%\nD11*\nX0Y0D03*\n%LPC*%\nD10*\nX0Y0D03*\nM02*\n";
        let mut f = GerberFile::new();
        f.parse_memory(gbr).unwrap();

        let mut d3 = Gerber3dDrawer::new(TesselationQuality::Low);
        d3.set_gerber(&f);
        assert!(!d3.resolved_shapes.is_empty());
        d3.extrude(0.0, 1.6);
        assert!(d3.has_mesh);
        assert!(d3.mesh_indices.len() >= 12);

        let out_path = std::env::temp_dir().join("gerber_viewer_rust_test.stl");
        d3.export_stl(&out_path).unwrap();
        let meta = std::fs::metadata(&out_path).unwrap();
        let expected_size = 84 + (d3.mesh_indices.len() / 3) * 50;
        assert_eq!(meta.len() as usize, expected_size);
        let _ = std::fs::remove_file(&out_path);
    }
}
