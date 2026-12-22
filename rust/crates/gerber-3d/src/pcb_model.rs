//! Altium-style physical 3D PCB stackup geometry builder (extruded vector traces, exposed
//! metallic pads, cut-window translucent soldermask, silkscreen, solder paste bricks, inner
//! copper layers, and multi-material glTF 2.0 `.glb` export).

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use gerber_geom::LayerGeometry;
use gerber_geom::mask::{collect_solid_contours_ex, extract_outline_hull_contours_ex};
use gerber_lib::{GerberFile, Rect};
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_triangle::float::triangulatable::Triangulatable;
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

#[cfg(not(target_arch = "wasm32"))]
fn join_pair<A, B, FA, FB>(fa: FA, fb: FB) -> (A, B)
where
    FA: FnOnce() -> A + Send,
    FB: FnOnce() -> B + Send,
    A: Send,
    B: Send,
{
    rayon::join(fa, fb)
}

#[cfg(target_arch = "wasm32")]
fn join_pair<A, B, FA, FB>(fa: FA, fb: FB) -> (A, B)
where
    FA: FnOnce() -> A,
    FB: FnOnce() -> B,
{
    (fa(), fb())
}

use crate::pcb_mesh::{
    PCB_KIND_BOTTOM, PCB_KIND_PLATED_HOLE, PCB_KIND_TOP, PcbMeshData, PcbVertex,
    build_pcb_mesh_with_options,
};
use crate::{Gerber3dDrawer, TesselationQuality};

/// Physical stackup elevations above/below the FR-4 core surfaces (in mm).
pub const COPPER_THICKNESS_MM: f32 = 0.035;
pub const MASK_HEIGHT_MM: f32 = 0.055;
pub const SILK_THICKNESS_MM: f32 = 0.015;
pub const PASTE_THICKNESS_MM: f32 = 0.080;

pub type Shapes2d = Vec<Vec<Vec<[f64; 2]>>>;

/// Boolean-resolved 2D polygon-with-holes contours for every classified PCB stackup layer.
/// Shared by both the triangle-mesh 3D Model builder (`build_pcb_model`) and the exact
/// ISO 10303-21 STEP AP214 B-Rep exporter (`export_model_step_bytes`).
#[derive(Clone, Debug, Default)]
pub struct PcbStackupShapes {
    pub board_rect: Rect,
    pub thickness_mm: f32,
    pub substrate: Shapes2d,
    /// Exact circular drill holes `[cx, cy, radius]` in board coordinates (used to emit true
    /// analytic STEP `CYLINDRICAL_SURFACE` + `CIRCLE` geometry instead of faceted polygons).
    pub circular_drills: Vec<[f64; 3]>,
    pub top_copper: Shapes2d,
    pub top_pads: Shapes2d,
    pub top_mask: Shapes2d,
    pub top_silk: Shapes2d,
    pub top_paste: Shapes2d,
    pub bottom_copper: Shapes2d,
    pub bottom_pads: Shapes2d,
    pub bottom_mask: Shapes2d,
    pub bottom_silk: Shapes2d,
    pub bottom_paste: Shapes2d,
    pub inner_copper: Vec<Shapes2d>,
}

#[derive(Clone, Debug, Default)]
pub struct ModelMeshBucket {
    pub vertices: Vec<PcbVertex>,
    pub indices: Vec<u32>,
}

impl ModelMeshBucket {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn tri_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// Input specification for building a complete physical 3D PCB model on a worker thread.
pub struct PcbModelInput {
    pub outline_geom: Option<Arc<LayerGeometry>>,
    pub drill_geoms: Vec<Arc<LayerGeometry>>,
    pub fallback_extent: Rect,
    pub thickness_mm: f32,
    pub quality: TesselationQuality,
    /// Optional explicit `(max_deviation_mm, max_angle_deg)` override (used for ultra-res Zoom LOD).
    pub custom_limits: Option<(f64, f64)>,
    /// Optional board-space ROI window; when set, builds a fast ultra-high-res patch clipped to this region.
    pub clip_rect: Option<Rect>,
    pub top_copper: Vec<Arc<GerberFile>>,
    pub top_mask: Vec<Arc<GerberFile>>,
    pub top_silk: Vec<Arc<GerberFile>>,
    pub top_paste: Vec<Arc<GerberFile>>,
    pub bottom_copper: Vec<Arc<GerberFile>>,
    pub bottom_mask: Vec<Arc<GerberFile>>,
    pub bottom_silk: Vec<Arc<GerberFile>>,
    pub bottom_paste: Vec<Arc<GerberFile>>,
    pub inner_copper: Vec<Arc<GerberFile>>,
}

/// Complete physical 3D vector PCB stackup ready for Reverse-Z GPU rendering and GLB export.
#[derive(Clone, Debug, Default)]
pub struct PcbModelData {
    pub board_rect: Rect,
    pub thickness_mm: f32,
    pub drill_count: usize,
    /// Centered XY `[min_x, min_y, max_x, max_y]` when this model is a zoomed-in ROI LOD patch.
    pub roi_centered: Option<[f32; 4]>,

    /// FR-4 substrate core (top/bottom faces, FR-4 edges, plated/unplated hole barrels).
    pub substrate: PcbMeshData,

    /// Extruded bare copper traces & pours covered by soldermask.
    pub top_copper: ModelMeshBucket,
    pub bottom_copper: ModelMeshBucket,

    /// Extruded exposed metallic pads (inside soldermask openings, or all copper if no mask).
    pub top_pads: ModelMeshBucket,
    pub bottom_pads: ModelMeshBucket,

    /// Extruded soldermask sheets with physical window cutouts and side walls around every pad.
    pub top_mask: ModelMeshBucket,
    pub bottom_mask: ModelMeshBucket,

    /// Extruded silkscreen ink clipped away from pads and board edge.
    pub top_silk: ModelMeshBucket,
    pub bottom_silk: ModelMeshBucket,

    /// Extruded solder paste bricks sitting on pads.
    pub top_paste: ModelMeshBucket,
    pub bottom_paste: ModelMeshBucket,

    /// Extruded inner copper layers (centered at z = 0, positioned by explode slider / core depth).
    pub inner_copper: Vec<ModelMeshBucket>,
}

impl PcbModelData {
    pub fn total_triangles(&self) -> usize {
        self.substrate.indices.len() / 3
            + self.top_copper.tri_count()
            + self.bottom_copper.tri_count()
            + self.top_pads.tri_count()
            + self.bottom_pads.tri_count()
            + self.top_mask.tri_count()
            + self.bottom_mask.tri_count()
            + self.top_silk.tri_count()
            + self.bottom_silk.tri_count()
            + self.top_paste.tri_count()
            + self.bottom_paste.tri_count()
            + self.inner_copper.iter().map(ModelMeshBucket::tri_count).sum::<usize>()
    }
}

fn signed_area(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    let mut prev = n - 1;
    for i in 0..n {
        sum += pts[prev][0] * pts[i][1] - pts[i][0] * pts[prev][1];
        prev = i;
    }
    0.5 * sum
}

fn resolve_gerber_group(
    files: &[Arc<GerberFile>],
    dev_mm: f64,
    max_angle_deg: f64,
    clip_rect: Option<Rect>,
) -> Shapes2d {
    if files.is_empty() {
        return Vec::new();
    }
    let build_one = |f: &Arc<GerberFile>| {
        let mut drawer = Gerber3dDrawer::with_limits(dev_mm, max_angle_deg, clip_rect);
        drawer.set_gerber(f);
        drawer.resolved_shapes
    };
    #[cfg(not(target_arch = "wasm32"))]
    let per_file: Vec<Shapes2d> = files.par_iter().map(build_one).collect();
    #[cfg(target_arch = "wasm32")]
    let per_file: Vec<Shapes2d> = files.iter().map(build_one).collect();

    let mut combined: Shapes2d = Vec::new();
    for shapes in per_file {
        if shapes.is_empty() {
            continue;
        }
        if combined.is_empty() {
            combined = shapes;
        } else {
            combined = combined.overlay_as::<i64>(&shapes, OverlayRule::Union, FillRule::NonZero);
        }
    }
    combined
}

/// Extrudes 2D boolean-resolved shapes into a watertight 3D mesh bucket centered at `(cx, cy)`.
/// When `include_back_cap` is `false`, omits the inner face resting against the board (ideal for
/// translucent soldermask sheets so only one translucent cap is drawn per pixel).
#[allow(clippy::too_many_arguments)]
fn extrude_shapes_to_bucket(
    shapes: &Shapes2d,
    z_bot: f32,
    z_top: f32,
    board_rect: Rect,
    kind: u32,
    include_top_cap: bool,
    include_bot_cap: bool,
    clip_rect: Option<Rect>,
) -> ModelMeshBucket {
    if shapes.is_empty() {
        return ModelMeshBucket::default();
    }
    let cx = board_rect.center().x;
    let cy = board_rect.center().y;
    let bw = board_rect.width().max(1e-4);
    let bh = board_rect.height().max(1e-4);

    let uv_of = |x: f64, y: f64| -> [f32; 2] {
        [
            ((x - board_rect.min_pos.x) / bw) as f32,
            ((y - board_rect.min_pos.y) / bh) as f32,
        ]
    };

    let mut vertices: Vec<PcbVertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();

    for shape in shapes {
        if shape.is_empty() || shape[0].len() < 3 {
            continue;
        }
        let tri = shape
            .as_slice()
            .triangulate_as::<i64>()
            .to_triangulation::<u32>();
        if tri.points.is_empty() || tri.indices.is_empty() {
            continue;
        }

        // Normalize winding to CCW when looking down from +Z
        let mut ccw_tris: Vec<[u32; 3]> = Vec::with_capacity(tri.indices.len() / 3);
        for &[t0, t1, t2] in tri.indices.as_chunks::<3>().0 {
            let p0 = tri.points[t0 as usize];
            let p1 = tri.points[t1 as usize];
            let p2 = tri.points[t2 as usize];
            let cross = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0]);
            if cross >= 0.0 {
                ccw_tris.push([t0, t1, t2]);
            } else {
                ccw_tris.push([t0, t2, t1]);
            }
        }

        if include_top_cap {
            let base = vertices.len() as u32;
            for &[x, y] in &tri.points {
                vertices.push(PcbVertex {
                    pos: [(x - cx) as f32, (y - cy) as f32, z_top],
                    normal: [0.0, 0.0, 1.0],
                    uv: uv_of(x, y),
                    kind,
                    _pad: 0,
                });
            }
            for &[t0, t1, t2] in &ccw_tris {
                indices.extend_from_slice(&[base + t0, base + t1, base + t2]);
            }
        }

        if include_bot_cap {
            let base = vertices.len() as u32;
            for &[x, y] in &tri.points {
                vertices.push(PcbVertex {
                    pos: [(x - cx) as f32, (y - cy) as f32, z_bot],
                    normal: [0.0, 0.0, -1.0],
                    uv: uv_of(x, y),
                    kind,
                    _pad: 0,
                });
            }
            for &[t0, t1, t2] in &ccw_tris {
                indices.extend_from_slice(&[base + t0, base + t2, base + t1]);
            }
        }

        // Side walls along every outer contour and inner hole cutout
        for (c_idx, contour) in shape.iter().enumerate() {
            let n = contour.len();
            if n < 3 {
                continue;
            }
            let is_hole = c_idx > 0;
            let area = signed_area(contour);
            let pts: Vec<[f64; 2]> = if (!is_hole && area < 0.0) || (is_hole && area > 0.0) {
                contour.iter().rev().copied().collect()
            } else {
                contour.clone()
            };

            let mut edge_normals: Vec<[f32; 2]> = Vec::with_capacity(n);
            for i in 0..n {
                let a = pts[i];
                let b = pts[(i + 1) % n];
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let len = dx.hypot(dy);
                if len > 1e-9 {
                    edge_normals.push([(dy / len) as f32, (-dx / len) as f32]);
                } else {
                    edge_normals.push([1.0, 0.0]);
                }
            }

            let is_cut_edge = |a: [f64; 2], b: [f64; 2]| -> bool {
                let Some(roi) = clip_rect else {
                    return false;
                };
                const EPS: f64 = 1e-3;
                ((a[0] - roi.min_pos.x).abs() < EPS && (b[0] - roi.min_pos.x).abs() < EPS)
                    || ((a[0] - roi.max_pos.x).abs() < EPS && (b[0] - roi.max_pos.x).abs() < EPS)
                    || ((a[1] - roi.min_pos.y).abs() < EPS && (b[1] - roi.min_pos.y).abs() < EPS)
                    || ((a[1] - roi.max_pos.y).abs() < EPS && (b[1] - roi.max_pos.y).abs() < EPS)
            };

            for i in 0..n {
                let j = (i + 1) % n;
                let a = pts[i];
                let b = pts[j];
                if (b[0] - a[0]).hypot(b[1] - a[1]) < 1e-6 || is_cut_edge(a, b) {
                    continue;
                }
                let en = edge_normals[i];
                let prev_en = edge_normals[(i + n - 1) % n];
                let next_en = edge_normals[j];

                let smooth_n = |u: [f32; 2], v: [f32; 2]| -> [f32; 3] {
                    if u[0] * v[0] + u[1] * v[1] > 0.78 {
                        let sx = u[0] + v[0];
                        let sy = u[1] + v[1];
                        let l = sx.hypot(sy).max(1e-6);
                        [sx / l, sy / l, 0.0]
                    } else {
                        [u[0], u[1], 0.0]
                    }
                };
                let n0 = smooth_n(en, prev_en);
                let n1 = smooth_n(en, next_en);

                let ax = (a[0] - cx) as f32;
                let ay = (a[1] - cy) as f32;
                let bx = (b[0] - cx) as f32;
                let by = (b[1] - cy) as f32;
                let uv_a = uv_of(a[0], a[1]);
                let uv_b = uv_of(b[0], b[1]);

                let base = vertices.len() as u32;
                vertices.push(PcbVertex {
                    pos: [ax, ay, z_bot],
                    normal: n0,
                    uv: uv_a,
                    kind,
                    _pad: 0,
                });
                vertices.push(PcbVertex {
                    pos: [bx, by, z_bot],
                    normal: n1,
                    uv: uv_b,
                    kind,
                    _pad: 0,
                });
                vertices.push(PcbVertex {
                    pos: [bx, by, z_top],
                    normal: n1,
                    uv: uv_b,
                    kind,
                    _pad: 0,
                });
                vertices.push(PcbVertex {
                    pos: [ax, ay, z_top],
                    normal: n0,
                    uv: uv_a,
                    kind,
                    _pad: 0,
                });
                indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
    }

    ModelMeshBucket { vertices, indices }
}

/// Resolves exact boolean-clipped 2D contours (`Shapes2d`) for every classified PCB stackup layer.
pub fn resolve_pcb_stackup_shapes(input: &PcbModelInput) -> PcbStackupShapes {
    let thickness = input.thickness_mm.clamp(0.1, 10.0);
    let (dev_mm, max_angle_deg) = input
        .custom_limits
        .unwrap_or((input.quality.max_deviation_mm(), input.quality.max_angle_deg()));
    let poly_clip = input.clip_rect.map(|r| {
        let r = r.normalize();
        const OVERLAP: f64 = 0.25;
        Rect::new(
            r.min_pos.x - OVERLAP,
            r.min_pos.y - OVERLAP,
            r.max_pos.x + OVERLAP,
            r.max_pos.y + OVERLAP,
        )
    });

    let mut board_outers: Vec<Vec<[f64; 2]>> = input
        .outline_geom
        .as_deref()
        .map(|g| {
            extract_outline_hull_contours_ex(
                &g.sdf_primitives,
                &g.pick_contours,
                &g.pick_segments,
                dev_mm,
                max_angle_deg,
            )
        })
        .unwrap_or_default();

    let mut board_rect = Rect::INVERTED_SENTINEL;
    for c in &board_outers {
        for &[x, y] in c {
            board_rect.min_pos.x = board_rect.min_pos.x.min(x);
            board_rect.min_pos.y = board_rect.min_pos.y.min(y);
            board_rect.max_pos.x = board_rect.max_pos.x.max(x);
            board_rect.max_pos.y = board_rect.max_pos.y.max(y);
        }
    }
    if board_outers.is_empty() || !board_rect.is_normalized() {
        let r = input.fallback_extent.normalize();
        if r.width() <= 1e-4 || r.height() <= 1e-4 {
            return PcbStackupShapes {
                thickness_mm: thickness,
                ..Default::default()
            };
        }
        board_rect = r;
        board_outers = vec![vec![
            [r.min_pos.x, r.min_pos.y],
            [r.max_pos.x, r.min_pos.y],
            [r.max_pos.x, r.max_pos.y],
            [r.min_pos.x, r.max_pos.y],
        ]];
    }

    let mut drill_contours: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut circular_drills: Vec<[f64; 3]> = Vec::new();
    for dg in &input.drill_geoms {
        for p in &dg.sdf_primitives {
            if p.prim_type == 0 && p.is_clear == 0 && p.param0 > 1e-4 {
                circular_drills.push([p.p0[0] as f64, p.p0[1] as f64, p.param0 as f64]);
            }
        }
        drill_contours.extend(collect_solid_contours_ex(
            &dg.sdf_primitives,
            &dg.pick_contours,
            &dg.pick_segments,
            dev_mm,
            max_angle_deg,
            poly_clip,
        ));
    }

    let clipped_outers: Shapes2d = if let Some(roi) = poly_clip {
        let clip_poly = vec![vec![
            [roi.min_pos.x, roi.min_pos.y],
            [roi.max_pos.x, roi.min_pos.y],
            [roi.max_pos.x, roi.max_pos.y],
            [roi.min_pos.x, roi.max_pos.y],
        ]];
        board_outers.overlay_as::<i64>(&clip_poly, OverlayRule::Intersect, FillRule::NonZero)
    } else {
        let empty: Vec<Vec<[f64; 2]>> = Vec::new();
        board_outers.overlay_as::<i64>(&empty, OverlayRule::Subject, FillRule::NonZero)
    };
    let board_poly: Shapes2d = if drill_contours.is_empty() {
        clipped_outers
    } else {
        clipped_outers.overlay_as::<i64>(&drill_contours, OverlayRule::Difference, FillRule::NonZero)
    };

    // Resolve all Gerber layer groups in parallel on native (sequential on wasm32)
    let (
        (top_cu_raw, top_mask_open, top_silk_raw, top_paste_raw),
        (bot_cu_raw, bot_mask_open, bot_silk_raw, bot_paste_raw),
    ) = join_pair(
        || {
            let ((cu, mask), (silk, paste)) = join_pair(
                || {
                    join_pair(
                        || resolve_gerber_group(&input.top_copper, dev_mm, max_angle_deg, poly_clip),
                        || resolve_gerber_group(&input.top_mask, dev_mm, max_angle_deg, poly_clip),
                    )
                },
                || {
                    join_pair(
                        || resolve_gerber_group(&input.top_silk, dev_mm, max_angle_deg, poly_clip),
                        || resolve_gerber_group(&input.top_paste, dev_mm, max_angle_deg, poly_clip),
                    )
                },
            );
            (cu, mask, silk, paste)
        },
        || {
            let ((cu, mask), (silk, paste)) = join_pair(
                || {
                    join_pair(
                        || {
                            resolve_gerber_group(
                                &input.bottom_copper,
                                dev_mm,
                                max_angle_deg,
                                poly_clip,
                            )
                        },
                        || {
                            resolve_gerber_group(
                                &input.bottom_mask,
                                dev_mm,
                                max_angle_deg,
                                poly_clip,
                            )
                        },
                    )
                },
                || {
                    join_pair(
                        || {
                            resolve_gerber_group(
                                &input.bottom_silk,
                                dev_mm,
                                max_angle_deg,
                                poly_clip,
                            )
                        },
                        || {
                            resolve_gerber_group(
                                &input.bottom_paste,
                                dev_mm,
                                max_angle_deg,
                                poly_clip,
                            )
                        },
                    )
                },
            );
            (cu, mask, silk, paste)
        },
    );

    let has_top_mask_layer = !input.top_mask.is_empty();
    let has_bot_mask_layer = !input.bottom_mask.is_empty();

    let resolve_side = |cu_raw: Shapes2d,
                        mask_open: Shapes2d,
                        has_mask: bool,
                        silk_raw: Shapes2d,
                        paste_raw: Shapes2d|
     -> (Shapes2d, Shapes2d, Shapes2d, Shapes2d, Shapes2d) {
        let cu_clipped: Shapes2d = if cu_raw.is_empty() {
            Vec::new()
        } else {
            cu_raw.overlay_as::<i64>(&board_poly, OverlayRule::Intersect, FillRule::NonZero)
        };
        let (pads_shapes, covered_cu_shapes) = if !has_mask {
            (cu_clipped, Vec::new())
        } else if mask_open.is_empty() {
            (Vec::new(), cu_clipped)
        } else {
            let pads = cu_clipped.overlay_as::<i64>(
                &mask_open,
                OverlayRule::Intersect,
                FillRule::NonZero,
            );
            let covered = cu_clipped.overlay_as::<i64>(
                &mask_open,
                OverlayRule::Difference,
                FillRule::NonZero,
            );
            (pads, covered)
        };
        let mask_shapes: Shapes2d = if !has_mask {
            Vec::new()
        } else if mask_open.is_empty() {
            board_poly.clone()
        } else {
            board_poly.overlay_as::<i64>(&mask_open, OverlayRule::Difference, FillRule::NonZero)
        };
        let silk_shapes: Shapes2d = if silk_raw.is_empty() {
            Vec::new()
        } else {
            let on_board =
                silk_raw.overlay_as::<i64>(&board_poly, OverlayRule::Intersect, FillRule::NonZero);
            if has_mask && !mask_open.is_empty() {
                on_board.overlay_as::<i64>(&mask_open, OverlayRule::Difference, FillRule::NonZero)
            } else {
                on_board
            }
        };
        let paste_shapes: Shapes2d = if paste_raw.is_empty() {
            Vec::new()
        } else {
            paste_raw.overlay_as::<i64>(&board_poly, OverlayRule::Intersect, FillRule::NonZero)
        };
        (
            covered_cu_shapes,
            pads_shapes,
            mask_shapes,
            silk_shapes,
            paste_shapes,
        )
    };

    let (
        ((top_copper, top_pads, top_mask, top_silk, top_paste),
         (bottom_copper, bottom_pads, bottom_mask, bottom_silk, bottom_paste)),
        inner_copper,
    ) = join_pair(
        || {
            join_pair(
                || {
                    resolve_side(
                        top_cu_raw,
                        top_mask_open,
                        has_top_mask_layer,
                        top_silk_raw,
                        top_paste_raw,
                    )
                },
                || {
                    resolve_side(
                        bot_cu_raw,
                        bot_mask_open,
                        has_bot_mask_layer,
                        bot_silk_raw,
                        bot_paste_raw,
                    )
                },
            )
        },
        || {
            let resolve_inner = |f: &Arc<GerberFile>| {
                let mut drawer = Gerber3dDrawer::with_limits(dev_mm, max_angle_deg, poly_clip);
                drawer.set_gerber(f);
                if drawer.resolved_shapes.is_empty() {
                    Vec::new()
                } else {
                    drawer.resolved_shapes.overlay_as::<i64>(
                        &board_poly,
                        OverlayRule::Intersect,
                        FillRule::NonZero,
                    )
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                input
                    .inner_copper
                    .par_iter()
                    .take(6)
                    .map(resolve_inner)
                    .collect::<Vec<_>>()
            }
            #[cfg(target_arch = "wasm32")]
            {
                input
                    .inner_copper
                    .iter()
                    .take(6)
                    .map(resolve_inner)
                    .collect::<Vec<_>>()
            }
        },
    );

    PcbStackupShapes {
        board_rect,
        thickness_mm: thickness,
        substrate: board_poly,
        circular_drills,
        top_copper,
        top_pads,
        top_mask,
        top_silk,
        top_paste,
        bottom_copper,
        bottom_pads,
        bottom_mask,
        bottom_silk,
        bottom_paste,
        inner_copper,
    }
}

/// Builds the complete Altium-style physical 3D PCB stackup in parallel across CPU cores.
pub fn build_pcb_model(input: &PcbModelInput) -> PcbModelData {
    let thickness = input.thickness_mm.clamp(0.1, 10.0);
    let half_z = thickness * 0.5;
    let (dev_mm, max_angle_deg) = input
        .custom_limits
        .unwrap_or((input.quality.max_deviation_mm(), input.quality.max_angle_deg()));

    // Pad geometry clip_poly slightly beyond the exact shader ROI so patch triangles cleanly span
    // across the ROI boundary with zero floating-point seam, and expand past board edges so real
    // outer FR-4 walls are never suppressed as cut edges.
    let raw_roi = input.clip_rect.map(|r| r.normalize());
    let poly_clip = raw_roi.map(|r| {
        const OVERLAP: f64 = 0.25;
        Rect::new(
            r.min_pos.x - OVERLAP,
            r.min_pos.y - OVERLAP,
            r.max_pos.x + OVERLAP,
            r.max_pos.y + OVERLAP,
        )
    });

    // 1. Build substrate mesh (with plated/unplated drill barrel tagging) + resolve stackup shapes
    let drill_refs: Vec<&LayerGeometry> = input.drill_geoms.iter().map(|g| g.as_ref()).collect();
    let (substrate, shapes) = join_pair(
        || {
            build_pcb_mesh_with_options(
                input.outline_geom.as_deref(),
                &drill_refs,
                input.fallback_extent,
                thickness,
                dev_mm,
                max_angle_deg,
                poly_clip,
            )
        },
        || resolve_pcb_stackup_shapes(input),
    );
    let board_rect = substrate.board_rect;
    let drill_count = substrate.drill_count;
    let roi_centered = raw_roi.map(|r| {
        let cx = board_rect.center().x;
        let cy = board_rect.center().y;
        [
            (r.min_pos.x - cx) as f32,
            (r.min_pos.y - cy) as f32,
            (r.max_pos.x - cx) as f32,
            (r.max_pos.y - cy) as f32,
        ]
    });
    if substrate.vertices.is_empty() {
        return PcbModelData {
            board_rect,
            thickness_mm: thickness,
            drill_count,
            roi_centered,
            substrate,
            ..Default::default()
        };
    }

    let extrude_side = |is_top: bool,
                        cu_shapes: &Shapes2d,
                        pads_shapes: &Shapes2d,
                        mask_shapes: &Shapes2d,
                        silk_shapes: &Shapes2d,
                        paste_shapes: &Shapes2d| {
        let kind = if is_top { PCB_KIND_TOP } else { PCB_KIND_BOTTOM };
        let (cu_z0, cu_z1, mask_z0, mask_z1, silk_z0, silk_z1, paste_z0, paste_z1) = if is_top {
            (
                half_z,
                half_z + COPPER_THICKNESS_MM,
                half_z,
                half_z + MASK_HEIGHT_MM,
                half_z + MASK_HEIGHT_MM,
                half_z + MASK_HEIGHT_MM + SILK_THICKNESS_MM,
                half_z + COPPER_THICKNESS_MM,
                half_z + COPPER_THICKNESS_MM + PASTE_THICKNESS_MM,
            )
        } else {
            (
                -half_z - COPPER_THICKNESS_MM,
                -half_z,
                -half_z - MASK_HEIGHT_MM,
                -half_z,
                -half_z - MASK_HEIGHT_MM - SILK_THICKNESS_MM,
                -half_z - MASK_HEIGHT_MM,
                -half_z - COPPER_THICKNESS_MM - PASTE_THICKNESS_MM,
                -half_z - COPPER_THICKNESS_MM,
            )
        };
        (
            extrude_shapes_to_bucket(
                cu_shapes, cu_z0, cu_z1, board_rect, kind, is_top, !is_top, poly_clip,
            ),
            extrude_shapes_to_bucket(
                pads_shapes, cu_z0, cu_z1, board_rect, kind, is_top, !is_top, poly_clip,
            ),
            extrude_shapes_to_bucket(
                mask_shapes, mask_z0, mask_z1, board_rect, kind, is_top, !is_top, poly_clip,
            ),
            extrude_shapes_to_bucket(
                silk_shapes, silk_z0, silk_z1, board_rect, kind, is_top, !is_top, poly_clip,
            ),
            extrude_shapes_to_bucket(
                paste_shapes, paste_z0, paste_z1, board_rect, kind, is_top, !is_top, poly_clip,
            ),
        )
    };

    let (
        ((top_copper, top_pads, top_mask, top_silk, top_paste),
         (bottom_copper, bottom_pads, bottom_mask, bottom_silk, bottom_paste)),
        inner_copper,
    ) = join_pair(
        || {
            join_pair(
                || {
                    extrude_side(
                        true,
                        &shapes.top_copper,
                        &shapes.top_pads,
                        &shapes.top_mask,
                        &shapes.top_silk,
                        &shapes.top_paste,
                    )
                },
                || {
                    extrude_side(
                        false,
                        &shapes.bottom_copper,
                        &shapes.bottom_pads,
                        &shapes.bottom_mask,
                        &shapes.bottom_silk,
                        &shapes.bottom_paste,
                    )
                },
            )
        },
        || {
            let h = COPPER_THICKNESS_MM * 0.5;
            shapes
                .inner_copper
                .iter()
                .map(|clipped| {
                    extrude_shapes_to_bucket(
                        clipped,
                        -h,
                        h,
                        board_rect,
                        PCB_KIND_TOP,
                        true,
                        true,
                        poly_clip,
                    )
                })
                .collect::<Vec<_>>()
        },
    );

    PcbModelData {
        board_rect,
        thickness_mm: thickness,
        drill_count,
        roi_centered,
        substrate,
        top_copper,
        bottom_copper,
        top_pads,
        bottom_pads,
        top_mask,
        bottom_mask,
        top_silk,
        bottom_silk,
        top_paste,
        bottom_paste,
        inner_copper,
    }
}

/// Exports the full physical 3D vector PCB stackup to an in-memory glTF 2.0 `.glb` buffer.
/// Returns `(glb_bytes, total_triangles)`.
#[allow(clippy::too_many_arguments)]
pub fn export_model_glb_bytes(
    model: &PcbModelData,
    top_mask_rgba: [f32; 4],
    bot_mask_rgba: [f32; 4],
    finish_rgb: [f32; 3],
    silk_rgb: [f32; 3],
    substrate_rgb: [f32; 3],
    show_paste: bool,
) -> std::io::Result<(Vec<u8>, usize)> {
    if model.substrate.vertices.is_empty() {
        return Err(std::io::Error::other("no 3D model mesh to export"));
    }

    // Material palette:
    // 0 = FR4_Substrate, 1 = Plated_Finish, 2 = Bare_Copper, 3 = Top_Soldermask,
    // 4 = Bottom_Soldermask, 5 = Silkscreen, 6 = Solder_Paste
    let mut sub_fr4_v = Vec::new();
    let mut sub_fr4_i = Vec::new();
    let mut sub_hole_v = Vec::new();
    let mut sub_hole_i = Vec::new();
    {
        let push_tri = |dst_v: &mut Vec<PcbVertex>, dst_i: &mut Vec<u32>, tri: &[u32; 3]| {
            let base = dst_v.len() as u32;
            for &idx in tri {
                dst_v.push(model.substrate.vertices[idx as usize]);
            }
            dst_i.extend_from_slice(&[base, base + 1, base + 2]);
        };
        for tri in model.substrate.indices.as_chunks::<3>().0 {
            let k = model.substrate.vertices[tri[0] as usize].kind;
            if k == PCB_KIND_PLATED_HOLE {
                push_tri(&mut sub_hole_v, &mut sub_hole_i, tri);
            } else {
                push_tri(&mut sub_fr4_v, &mut sub_fr4_i, tri);
            }
        }
    }

    let mut parts: Vec<(&str, usize, &[PcbVertex], &[u32])> = vec![
        ("FR4_Core", 0, &sub_fr4_v, &sub_fr4_i),
        ("Plated_Holes", 1, &sub_hole_v, &sub_hole_i),
        ("Top_Copper", 2, &model.top_copper.vertices, &model.top_copper.indices),
        ("Bottom_Copper", 2, &model.bottom_copper.vertices, &model.bottom_copper.indices),
        ("Top_Pads", 1, &model.top_pads.vertices, &model.top_pads.indices),
        ("Bottom_Pads", 1, &model.bottom_pads.vertices, &model.bottom_pads.indices),
        ("Top_Soldermask", 3, &model.top_mask.vertices, &model.top_mask.indices),
        ("Bottom_Soldermask", 4, &model.bottom_mask.vertices, &model.bottom_mask.indices),
        ("Top_Silkscreen", 5, &model.top_silk.vertices, &model.top_silk.indices),
        ("Bottom_Silkscreen", 5, &model.bottom_silk.vertices, &model.bottom_silk.indices),
    ];
    if show_paste {
        parts.push(("Top_Paste", 6, &model.top_paste.vertices, &model.top_paste.indices));
        parts.push(("Bottom_Paste", 6, &model.bottom_paste.vertices, &model.bottom_paste.indices));
    }

    let mut bin: Vec<u8> = Vec::new();
    let pad4 = |buf: &mut Vec<u8>| {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    };

    let mut buffer_views = Vec::new();
    let mut accessors = Vec::new();
    let mut meshes = Vec::new();
    let mut child_nodes = Vec::new();
    let mut nodes = vec![serde_json::json!({ "name": "PCB", "children": [] })];
    let mut total_tris = 0usize;

    for (name, mat_idx, verts, inds) in parts {
        if verts.is_empty() || inds.is_empty() {
            continue;
        }
        total_tris += inds.len() / 3;

        let mut min_p = [f32::INFINITY; 3];
        let mut max_p = [f32::NEG_INFINITY; 3];
        let pos_off = bin.len();
        for v in verts {
            let p = [v.pos[0] * 0.001, v.pos[2] * 0.001, -v.pos[1] * 0.001];
            for k in 0..3 {
                min_p[k] = min_p[k].min(p[k]);
                max_p[k] = max_p[k].max(p[k]);
                bin.extend_from_slice(&p[k].to_le_bytes());
            }
        }
        let pos_len = bin.len() - pos_off;
        pad4(&mut bin);

        let norm_off = bin.len();
        for v in verts {
            for c in [v.normal[0], v.normal[2], -v.normal[1]] {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let norm_len = bin.len() - norm_off;
        pad4(&mut bin);

        let idx_off = bin.len();
        for &idx in inds {
            bin.extend_from_slice(&idx.to_le_bytes());
        }
        let idx_len = bin.len() - idx_off;
        pad4(&mut bin);

        let bv_pos = buffer_views.len();
        buffer_views.push(serde_json::json!({ "buffer": 0, "byteOffset": pos_off, "byteLength": pos_len, "target": 34962 }));
        let bv_norm = buffer_views.len();
        buffer_views.push(serde_json::json!({ "buffer": 0, "byteOffset": norm_off, "byteLength": norm_len, "target": 34962 }));
        let bv_idx = buffer_views.len();
        buffer_views.push(serde_json::json!({ "buffer": 0, "byteOffset": idx_off, "byteLength": idx_len, "target": 34963 }));

        let acc_pos = accessors.len();
        accessors.push(serde_json::json!({ "bufferView": bv_pos, "componentType": 5126, "count": verts.len(), "type": "VEC3", "min": min_p, "max": max_p }));
        let acc_norm = accessors.len();
        accessors.push(serde_json::json!({ "bufferView": bv_norm, "componentType": 5126, "count": verts.len(), "type": "VEC3" }));
        let acc_idx = accessors.len();
        accessors.push(serde_json::json!({ "bufferView": bv_idx, "componentType": 5125, "count": inds.len(), "type": "SCALAR" }));

        let mesh_idx = meshes.len();
        meshes.push(serde_json::json!({
            "name": name,
            "primitives": [{
                "attributes": { "POSITION": acc_pos, "NORMAL": acc_norm },
                "indices": acc_idx,
                "material": mat_idx
            }]
        }));
        let node_idx = nodes.len();
        nodes.push(serde_json::json!({ "name": name, "mesh": mesh_idx }));
        child_nodes.push(node_idx);
    }
    nodes[0] = serde_json::json!({ "name": "PCB", "children": child_nodes });

    let make_mask_mat = |name: &str, rgba: [f32; 4]| {
        let a = rgba[3].clamp(0.0, 1.0);
        if a < 0.99 {
            serde_json::json!({
                "name": name,
                "alphaMode": "BLEND",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [rgba[0], rgba[1], rgba[2], a],
                    "metallicFactor": 0.04,
                    "roughnessFactor": 0.30
                }
            })
        } else {
            serde_json::json!({
                "name": name,
                "pbrMetallicRoughness": {
                    "baseColorFactor": [rgba[0], rgba[1], rgba[2], 1.0],
                    "metallicFactor": 0.04,
                    "roughnessFactor": 0.30
                }
            })
        }
    };

    let gltf = serde_json::json!({
        "asset": { "version": "2.0", "generator": "Gerber Viewer 3D Model (Rust)" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": nodes,
        "meshes": meshes,
        "materials": [
            {
                "name": "FR4_Substrate",
                "pbrMetallicRoughness": { "baseColorFactor": [substrate_rgb[0], substrate_rgb[1], substrate_rgb[2], 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.72 }
            },
            {
                "name": "Surface_Finish",
                "pbrMetallicRoughness": { "baseColorFactor": [finish_rgb[0], finish_rgb[1], finish_rgb[2], 1.0], "metallicFactor": 0.92, "roughnessFactor": 0.22 }
            },
            {
                "name": "Bare_Copper",
                "pbrMetallicRoughness": { "baseColorFactor": [0.86, 0.50, 0.30, 1.0], "metallicFactor": 0.90, "roughnessFactor": 0.26 }
            },
            make_mask_mat("Top_Soldermask", top_mask_rgba),
            make_mask_mat("Bottom_Soldermask", bot_mask_rgba),
            {
                "name": "Silkscreen",
                "pbrMetallicRoughness": { "baseColorFactor": [silk_rgb[0], silk_rgb[1], silk_rgb[2], 1.0], "metallicFactor": 0.0, "roughnessFactor": 0.80 }
            },
            {
                "name": "Solder_Paste",
                "pbrMetallicRoughness": { "baseColorFactor": [0.72, 0.74, 0.77, 1.0], "metallicFactor": 0.76, "roughnessFactor": 0.44 }
            }
        ],
        "buffers": [{ "byteLength": bin.len() }],
        "bufferViews": buffer_views,
        "accessors": accessors
    });

    let mut json_bytes = serde_json::to_vec(&gltf)
        .map_err(|e| std::io::Error::other(format!("gltf json error: {e}")))?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    Ok((out, total_tris))
}

/// Exports the full physical 3D vector PCB stackup (FR-4 substrate, plated holes, copper traces,
/// metallic pads, cut-window soldermask, silkscreen, and optional paste) to glTF 2.0 `.glb`.
#[allow(clippy::too_many_arguments)]
pub fn export_model_glb(
    path: &Path,
    model: &PcbModelData,
    top_mask_rgba: [f32; 4],
    bot_mask_rgba: [f32; 4],
    finish_rgb: [f32; 3],
    silk_rgb: [f32; 3],
    substrate_rgb: [f32; 3],
    show_paste: bool,
) -> std::io::Result<usize> {
    let (bytes, total_tris) = export_model_glb_bytes(
        model,
        top_mask_rgba,
        bot_mask_rgba,
        finish_rgb,
        silk_rgb,
        substrate_rgb,
        show_paste,
    )?;
    let file = std::fs::File::create(path)?;
    let mut w = std::io::BufWriter::new(file);
    w.write_all(&bytes)?;
    w.flush()?;
    Ok(total_tris)
}

/// Builds a glTF-viewer-optimized physical 3D PCB stackup and exports it to an in-memory `.glb`
/// buffer. Subtracts silkscreen footprints from translucent soldermask sheets (and extrudes
/// silkscreen solidly from the board surface) so external glTF viewers with 24-bit/ortho depth
/// buffers or `BLEND`-after-`OPAQUE` depth bias render silkscreen crisp pure white instead of
/// tinting it through the soldermask.
#[allow(clippy::too_many_arguments)]
pub fn export_stackup_glb_bytes(
    input: &PcbModelInput,
    top_mask_rgba: [f32; 4],
    bot_mask_rgba: [f32; 4],
    finish_rgb: [f32; 3],
    silk_rgb: [f32; 3],
    substrate_rgb: [f32; 3],
    show_paste: bool,
) -> std::io::Result<(Vec<u8>, usize)> {
    let thickness = input.thickness_mm.clamp(0.1, 10.0);
    let half_z = thickness * 0.5;
    let (dev_mm, max_angle_deg) = input
        .custom_limits
        .unwrap_or((input.quality.max_deviation_mm(), input.quality.max_angle_deg()));

    let drill_refs: Vec<&LayerGeometry> = input.drill_geoms.iter().map(|g| g.as_ref()).collect();
    let (substrate, shapes) = join_pair(
        || {
            build_pcb_mesh_with_options(
                input.outline_geom.as_deref(),
                &drill_refs,
                input.fallback_extent,
                thickness,
                dev_mm,
                max_angle_deg,
                None,
            )
        },
        || resolve_pcb_stackup_shapes(input),
    );
    if substrate.vertices.is_empty() {
        return Err(std::io::Error::other("no 3D board mesh to export"));
    }
    let board_rect = substrate.board_rect;

    let extrude_side = |is_top: bool,
                        cu_shapes: &Shapes2d,
                        pads_shapes: &Shapes2d,
                        mask_shapes: &Shapes2d,
                        silk_shapes: &Shapes2d,
                        paste_shapes: &Shapes2d| {
        let kind = if is_top { PCB_KIND_TOP } else { PCB_KIND_BOTTOM };
        // Cut silkscreen footprint out of translucent soldermask so external glTF viewers
        // never alpha-blend soldermask on top of silkscreen!
        let mask_no_silk: Shapes2d = if !mask_shapes.is_empty() && !silk_shapes.is_empty() {
            mask_shapes.overlay_as::<i64>(silk_shapes, OverlayRule::Difference, FillRule::NonZero)
        } else {
            mask_shapes.clone()
        };
        let (cu_z0, cu_z1, mask_z0, mask_z1, silk_z0, silk_z1, paste_z0, paste_z1) = if is_top {
            (
                half_z,
                half_z + COPPER_THICKNESS_MM,
                half_z,
                half_z + MASK_HEIGHT_MM,
                half_z,
                half_z + MASK_HEIGHT_MM + SILK_THICKNESS_MM,
                half_z + COPPER_THICKNESS_MM,
                half_z + COPPER_THICKNESS_MM + PASTE_THICKNESS_MM,
            )
        } else {
            (
                -half_z - COPPER_THICKNESS_MM,
                -half_z,
                -half_z - MASK_HEIGHT_MM,
                -half_z,
                -half_z - MASK_HEIGHT_MM - SILK_THICKNESS_MM,
                -half_z,
                -half_z - COPPER_THICKNESS_MM - PASTE_THICKNESS_MM,
                -half_z - COPPER_THICKNESS_MM,
            )
        };
        (
            extrude_shapes_to_bucket(
                cu_shapes, cu_z0, cu_z1, board_rect, kind, is_top, !is_top, None,
            ),
            extrude_shapes_to_bucket(
                pads_shapes, cu_z0, cu_z1, board_rect, kind, is_top, !is_top, None,
            ),
            extrude_shapes_to_bucket(
                &mask_no_silk, mask_z0, mask_z1, board_rect, kind, is_top, !is_top, None,
            ),
            extrude_shapes_to_bucket(
                silk_shapes, silk_z0, silk_z1, board_rect, kind, is_top, !is_top, None,
            ),
            extrude_shapes_to_bucket(
                paste_shapes, paste_z0, paste_z1, board_rect, kind, is_top, !is_top, None,
            ),
        )
    };

    let (
        (top_copper, top_pads, top_mask, top_silk, top_paste),
        (bottom_copper, bottom_pads, bottom_mask, bottom_silk, bottom_paste),
    ) = join_pair(
        || {
            extrude_side(
                true,
                &shapes.top_copper,
                &shapes.top_pads,
                &shapes.top_mask,
                &shapes.top_silk,
                &shapes.top_paste,
            )
        },
        || {
            extrude_side(
                false,
                &shapes.bottom_copper,
                &shapes.bottom_pads,
                &shapes.bottom_mask,
                &shapes.bottom_silk,
                &shapes.bottom_paste,
            )
        },
    );

    let model = PcbModelData {
        board_rect,
        thickness_mm: thickness,
        drill_count: substrate.drill_count,
        roi_centered: None,
        substrate,
        top_copper,
        bottom_copper,
        top_pads,
        bottom_pads,
        top_mask,
        bottom_mask,
        top_silk,
        bottom_silk,
        top_paste,
        bottom_paste,
        inner_copper: Vec::new(),
    };

    export_model_glb_bytes(
        &model,
        top_mask_rgba,
        bot_mask_rgba,
        finish_rgb,
        silk_rgb,
        substrate_rgb,
        show_paste,
    )
}

/// Writes the glTF-viewer-optimized physical 3D PCB stackup `.glb` file to disk.
#[allow(clippy::too_many_arguments)]
pub fn export_stackup_glb(
    path: &Path,
    input: &PcbModelInput,
    top_mask_rgba: [f32; 4],
    bot_mask_rgba: [f32; 4],
    finish_rgb: [f32; 3],
    silk_rgb: [f32; 3],
    substrate_rgb: [f32; 3],
    show_paste: bool,
) -> std::io::Result<usize> {
    let (bytes, total_tris) = export_stackup_glb_bytes(
        input,
        top_mask_rgba,
        bot_mask_rgba,
        finish_rgb,
        silk_rgb,
        substrate_rgb,
        show_paste,
    )?;
    let file = std::fs::File::create(path)?;
    let mut w = std::io::BufWriter::new(file);
    w.write_all(&bytes)?;
    w.flush()?;
    Ok(total_tris)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_physical_pcb_model_on_real_gerbers_and_export_glb() {
        let base_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../gerber_test_files");

        let load = |name: &str| -> Arc<GerberFile> {
            let mut f = GerberFile::new();
            f.parse_file(&base_dir.join(name)).expect(name);
            Arc::new(f)
        };

        let profile = load("wch554g_Profile.gbr");
        let profile_geom = Arc::new(LayerGeometry::build(&profile, true));
        let cu = load("wch554g_Copper_Signal_Bot.gbr");
        let mask = load("wch554g_Soldermask_Bot.gbr");

        let model = build_pcb_model(&PcbModelInput {
            outline_geom: Some(profile_geom),
            drill_geoms: vec![],
            fallback_extent: Rect::default(),
            thickness_mm: 1.6,
            quality: TesselationQuality::Medium,
            custom_limits: None,
            clip_rect: None,
            top_copper: vec![Arc::clone(&cu)],
            top_mask: vec![Arc::clone(&mask)],
            top_silk: vec![],
            top_paste: vec![],
            bottom_copper: vec![cu],
            bottom_mask: vec![mask],
            bottom_silk: vec![],
            bottom_paste: vec![],
            inner_copper: vec![],
        });

        assert!(!model.substrate.vertices.is_empty());
        assert!(!model.top_copper.is_empty(), "covered top copper should have triangles");
        assert!(!model.top_pads.is_empty(), "exposed top pads should have triangles");
        assert!(!model.top_mask.is_empty(), "cut-window top soldermask should have triangles");
        assert!(!model.bottom_copper.is_empty(), "covered bottom copper should have triangles");
        assert!(!model.bottom_pads.is_empty(), "exposed bottom pads should have triangles");
        assert!(!model.bottom_mask.is_empty(), "cut-window bottom soldermask should have triangles");

        let out = std::env::temp_dir().join("gerber_viewer_test_model.glb");
        let tris = export_model_glb(
            &out,
            &model,
            [0.04, 0.36, 0.13, 0.82],
            [0.04, 0.36, 0.13, 0.82],
            [0.88, 0.72, 0.30],
            [0.95, 0.95, 0.94],
            [0.56, 0.50, 0.28],
            false,
        )
        .unwrap();
        assert!(tris > 100);
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[0..4], b"glTF");
        let _ = std::fs::remove_file(&out);

        // Also test viewport-clipped ultra-high-res ROI LOD patch on the center quarter of the board
        let br = model.board_rect;
        let roi = Rect::new(
            br.min_pos.x + br.width() * 0.25,
            br.min_pos.y + br.height() * 0.25,
            br.min_pos.x + br.width() * 0.75,
            br.min_pos.y + br.height() * 0.75,
        );
        let lod = build_pcb_model(&PcbModelInput {
            outline_geom: Some(Arc::new(LayerGeometry::build(&profile, true))),
            drill_geoms: vec![],
            fallback_extent: Rect::default(),
            thickness_mm: 1.6,
            quality: TesselationQuality::High,
            custom_limits: Some((0.0001, 2.0)),
            clip_rect: Some(roi),
            top_copper: vec![load("wch554g_Copper_Signal_Bot.gbr")],
            top_mask: vec![load("wch554g_Soldermask_Bot.gbr")],
            top_silk: vec![],
            top_paste: vec![],
            bottom_copper: vec![],
            bottom_mask: vec![],
            bottom_silk: vec![],
            bottom_paste: vec![],
            inner_copper: vec![],
        });
        assert!(lod.roi_centered.is_some());
        assert!(!lod.substrate.vertices.is_empty());
        assert!(!lod.top_mask.is_empty());
        // Verify dual-criterion small-via tessellation produces smooth circles (>= 48 sides, not octagons!)
        let small_via_gbr = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,0.30*%\nD10*\nX0Y0D03*\nM02*\n";
        let mut via_file = GerberFile::new();
        via_file.parse_memory(small_via_gbr).unwrap();
        let mut d = Gerber3dDrawer::new(TesselationQuality::Medium);
        d.set_gerber(&via_file);
        let verts = d.resolved_shapes[0][0].len();
        assert!(
            verts >= 48,
            "0.3 mm via at Medium quality should have >= 48 segments (not an octagon), got {verts}"
        );
    }
}
