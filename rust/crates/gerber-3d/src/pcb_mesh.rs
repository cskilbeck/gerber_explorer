//! Watertight 3D PCB substrate mesh builder (board outline minus drill holes/slots + plated barrels)
//! and self-contained glTF 2.0 binary (`.glb`) exporter.

use std::io::Write;
use std::path::Path;

use bytemuck::{Pod, Zeroable};
use gerber_geom::LayerGeometry;
use gerber_geom::mask::{collect_solid_contours_ex, extract_outline_hull_contours_ex};
use gerber_lib::Rect;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use i_triangle::float::triangulatable::Triangulatable;

/// Surface material kind stored per vertex for the 3D PBR PCB shader.
pub const PCB_KIND_TOP: u32 = 0;
pub const PCB_KIND_BOTTOM: u32 = 1;
pub const PCB_KIND_EDGE: u32 = 2;
pub const PCB_KIND_PLATED_HOLE: u32 = 3;
pub const PCB_KIND_UNPLATED_HOLE: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct PcbVertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub kind: u32,
    pub _pad: u32,
}

#[derive(Clone, Debug, Default)]
pub struct PcbMeshData {
    /// World-space 2D bounding rectangle of the board (used for UV mapping & GPU texture baking).
    pub board_rect: Rect,
    /// Board thickness in mm.
    pub thickness_mm: f32,
    /// Complete 3D board mesh (top cap, bottom cap, FR-4 side walls, plated/unplated hole barrels).
    pub vertices: Vec<PcbVertex>,
    pub indices: Vec<u32>,
    /// Single-sided flat board sheet at z = 0 (with drill holes cut out) used for exploded stackup layers.
    pub cap_vertices: Vec<PcbVertex>,
    pub cap_indices: Vec<u32>,
    /// Number of drill hole/slot contours cut out of the substrate.
    pub drill_count: usize,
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

fn contour_bounds(pts: &[[f64; 2]]) -> Rect {
    let mut r = Rect::INVERTED_SENTINEL;
    for &[x, y] in pts {
        r.min_pos.x = r.min_pos.x.min(x);
        r.min_pos.y = r.min_pos.y.min(y);
        r.max_pos.x = r.max_pos.x.max(x);
        r.max_pos.y = r.max_pos.y.max(y);
    }
    if r.is_normalized() {
        r
    } else {
        Rect::default()
    }
}

/// Builds a watertight 3D PCB substrate mesh from an optional board outline layer and zero or more
/// drill layers, centered in XY around the board's bounding-box center and centered in Z around 0
/// (`-thickness_mm/2 .. +thickness_mm/2`).
pub fn build_pcb_mesh(
    outline_geom: Option<&LayerGeometry>,
    drill_geoms: &[&LayerGeometry],
    fallback_extent: Rect,
    thickness_mm: f32,
) -> PcbMeshData {
    build_pcb_mesh_with_options(
        outline_geom,
        drill_geoms,
        fallback_extent,
        thickness_mm,
        0.002,
        7.5,
        None,
    )
}

/// Builds a 3D PCB substrate mesh with explicit dual-criterion curve tolerances (`dev_mm`,
/// `max_angle_deg`) and an optional board-space spatial clip window (`clip_rect`) for fast
/// zoomed-in LOD refinement. Coordinates and UVs always stay anchored to the full board's center.
pub fn build_pcb_mesh_with_options(
    outline_geom: Option<&LayerGeometry>,
    drill_geoms: &[&LayerGeometry],
    fallback_extent: Rect,
    thickness_mm: f32,
    dev_mm: f64,
    max_angle_deg: f64,
    clip_rect: Option<Rect>,
) -> PcbMeshData {
    let thickness = thickness_mm.clamp(0.1, 10.0);
    let half_z = thickness * 0.5;

    // 1. Determine outer board hull contours (full board, so center/UVs match base mesh identically)
    let mut board_outers: Vec<Vec<[f64; 2]>> = outline_geom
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

    if board_outers.is_empty() {
        let r = fallback_extent.normalize();
        if r.width() > 1e-4 && r.height() > 1e-4 {
            board_outers.push(vec![
                [r.min_pos.x, r.min_pos.y],
                [r.max_pos.x, r.min_pos.y],
                [r.max_pos.x, r.max_pos.y],
                [r.min_pos.x, r.max_pos.y],
            ]);
        } else {
            return PcbMeshData::default();
        }
    }

    // Compute exact board rect from outer contours
    let mut board_rect = Rect::INVERTED_SENTINEL;
    for c in &board_outers {
        for &[x, y] in c {
            board_rect.min_pos.x = board_rect.min_pos.x.min(x);
            board_rect.min_pos.y = board_rect.min_pos.y.min(y);
            board_rect.max_pos.x = board_rect.max_pos.x.max(x);
            board_rect.max_pos.y = board_rect.max_pos.y.max(y);
        }
    }
    if !board_rect.is_normalized() {
        board_rect = Rect::default();
    }
    let board_w = board_rect.width().max(1e-4);
    let board_h = board_rect.height().max(1e-4);
    let cx = board_rect.center().x;
    let cy = board_rect.center().y;

    // 2. Collect drill hole & slot contours from all drill layers (spatially culled when clip_rect is set)
    let mut drill_contours: Vec<Vec<[f64; 2]>> = Vec::new();
    for dg in drill_geoms {
        let mut c = collect_solid_contours_ex(
            &dg.sdf_primitives,
            &dg.pick_contours,
            &dg.pick_segments,
            dev_mm,
            max_angle_deg,
            clip_rect,
        );
        drill_contours.append(&mut c);
    }
    let drill_count = drill_contours.len();

    // 3. Optionally clip outer board hull to clip_rect, then boolean-subtract drills
    let clipped_outers: Vec<Vec<Vec<[f64; 2]>>> = if let Some(roi) = clip_rect {
        let r = roi.normalize();
        let clip_poly = vec![vec![
            [r.min_pos.x, r.min_pos.y],
            [r.max_pos.x, r.min_pos.y],
            [r.max_pos.x, r.max_pos.y],
            [r.min_pos.x, r.max_pos.y],
        ]];
        board_outers.overlay_as::<i64>(&clip_poly, OverlayRule::Intersect, FillRule::NonZero)
    } else {
        let empty: Vec<Vec<[f64; 2]>> = Vec::new();
        board_outers.overlay_as::<i64>(&empty, OverlayRule::Subject, FillRule::NonZero)
    };

    let final_shapes: Vec<Vec<Vec<[f64; 2]>>> = if drill_contours.is_empty() {
        clipped_outers
    } else {
        clipped_outers.overlay_as::<i64>(&drill_contours, OverlayRule::Difference, FillRule::NonZero)
    };

    if final_shapes.is_empty() {
        return PcbMeshData {
            board_rect,
            thickness_mm: thickness,
            drill_count,
            ..Default::default()
        };
    }

    // 4. Triangulate the holed 2D board polygon
    let tri = final_shapes
        .as_slice()
        .triangulate_as::<i64>()
        .to_triangulation::<u32>();

    let uv_of = |x: f64, y: f64| -> [f32; 2] {
        [
            ((x - board_rect.min_pos.x) / board_w) as f32,
            ((y - board_rect.min_pos.y) / board_h) as f32,
        ]
    };

    let mut vertices: Vec<PcbVertex> = Vec::with_capacity(tri.points.len() * 2 + 1024);
    let mut indices: Vec<u32> = Vec::with_capacity(tri.indices.len() * 2 + 2048);
    let mut cap_vertices: Vec<PcbVertex> = Vec::with_capacity(tri.points.len());
    let mut cap_indices: Vec<u32> = Vec::with_capacity(tri.indices.len());

    // Flat sheet cap (z = 0) for exploded inner layers
    for &[x, y] in &tri.points {
        cap_vertices.push(PcbVertex {
            pos: [(x - cx) as f32, (y - cy) as f32, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: uv_of(x, y),
            kind: PCB_KIND_TOP,
            _pad: 0,
        });
    }
    for &[t0, t1, t2] in tri.indices.as_chunks::<3>().0 {
        let p0 = tri.points[t0 as usize];
        let p1 = tri.points[t1 as usize];
        let p2 = tri.points[t2 as usize];
        let cross = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0]);
        if cross >= 0.0 {
            cap_indices.extend_from_slice(&[t0, t1, t2]);
        } else {
            cap_indices.extend_from_slice(&[t0, t2, t1]);
        }
    }

    // Top face (z = +half_z, normal = +Z, CCW looking down from +Z)
    let top_base = vertices.len() as u32;
    for &[x, y] in &tri.points {
        vertices.push(PcbVertex {
            pos: [(x - cx) as f32, (y - cy) as f32, half_z],
            normal: [0.0, 0.0, 1.0],
            uv: uv_of(x, y),
            kind: PCB_KIND_TOP,
            _pad: 0,
        });
    }
    for &[t0, t1, t2] in cap_indices.as_chunks::<3>().0 {
        indices.extend_from_slice(&[top_base + t0, top_base + t1, top_base + t2]);
    }

    // Bottom face (z = -half_z, normal = -Z, reversed winding so front face points toward -Z)
    let bot_base = vertices.len() as u32;
    for &[x, y] in &tri.points {
        vertices.push(PcbVertex {
            pos: [(x - cx) as f32, (y - cy) as f32, -half_z],
            normal: [0.0, 0.0, -1.0],
            uv: uv_of(x, y),
            kind: PCB_KIND_BOTTOM,
            _pad: 0,
        });
    }
    for &[t0, t1, t2] in cap_indices.as_chunks::<3>().0 {
        indices.extend_from_slice(&[bot_base + t0, bot_base + t2, bot_base + t1]);
    }

    // 5. Extrude outer perimeter walls and inner hole barrel walls
    for shape in &final_shapes {
        for (c_idx, contour) in shape.iter().enumerate() {
            let n = contour.len();
            if n < 3 {
                continue;
            }
            let is_hole = c_idx > 0;
            // Ensure consistent orientation: outer CCW (area > 0), hole CW (area < 0)
            let area = signed_area(contour);
            let pts: Vec<[f64; 2]> = if (!is_hole && area < 0.0) || (is_hole && area > 0.0) {
                contour.iter().rev().copied().collect()
            } else {
                contour.clone()
            };

            // Distinguish standard plated drill holes (diameter <= 5.5 mm) from large unplated cutouts
            let kind = if !is_hole {
                PCB_KIND_EDGE
            } else {
                let b = contour_bounds(&pts);
                if b.width() <= 5.5 && b.height() <= 5.5 {
                    PCB_KIND_PLATED_HOLE
                } else {
                    PCB_KIND_UNPLATED_HOLE
                }
            };

            // Precompute edge normals for smooth shading on curved arcs & drill barrels
            let mut edge_normals: Vec<[f32; 2]> = Vec::with_capacity(n);
            for i in 0..n {
                let a = pts[i];
                let b = pts[(i + 1) % n];
                let dx = b[0] - a[0];
                let dy = b[1] - a[1];
                let len = (dx * dx + dy * dy).hypot(0.0);
                // For CCW outer contour, outward normal is (+dy, -dx).
                // For CW hole contour, inward (toward hole center) normal is ALSO (+dy, -dx)!
                if len > 1e-9 {
                    edge_normals.push([(dy / len) as f32, (-dx / len) as f32]);
                } else {
                    edge_normals.push([1.0, 0.0]);
                }
            }

            // Smooth vertex normals when adjacent edges meet at <= 40 deg (curved holes & rounded corners)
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
            let mut arc_u = 0.0f32;
            for i in 0..n {
                let j = (i + 1) % n;
                let a = pts[i];
                let b = pts[j];
                let seg_len = ((b[0] - a[0]).hypot(b[1] - a[1])) as f32;
                if seg_len < 1e-6 || is_cut_edge(a, b) {
                    continue;
                }

                let en = edge_normals[i];
                let prev_en = edge_normals[(i + n - 1) % n];
                let next_en = edge_normals[j];

                let n0 = if en[0] * prev_en[0] + en[1] * prev_en[1] > 0.75 {
                    let sx = en[0] + prev_en[0];
                    let sy = en[1] + prev_en[1];
                    let l = sx.hypot(sy).max(1e-6);
                    [sx / l, sy / l, 0.0]
                } else {
                    [en[0], en[1], 0.0]
                };
                let n1 = if en[0] * next_en[0] + en[1] * next_en[1] > 0.75 {
                    let sx = en[0] + next_en[0];
                    let sy = en[1] + next_en[1];
                    let l = sx.hypot(sy).max(1e-6);
                    [sx / l, sy / l, 0.0]
                } else {
                    [en[0], en[1], 0.0]
                };

                let u0 = arc_u * 0.25;
                let u1 = (arc_u + seg_len) * 0.25;
                arc_u += seg_len;

                let base = vertices.len() as u32;
                let ax = (a[0] - cx) as f32;
                let ay = (a[1] - cy) as f32;
                let bx = (b[0] - cx) as f32;
                let by = (b[1] - cy) as f32;

                vertices.push(PcbVertex {
                    pos: [ax, ay, -half_z],
                    normal: n0,
                    uv: [u0, 0.0],
                    kind,
                    _pad: 0,
                });
                vertices.push(PcbVertex {
                    pos: [bx, by, -half_z],
                    normal: n1,
                    uv: [u1, 0.0],
                    kind,
                    _pad: 0,
                });
                vertices.push(PcbVertex {
                    pos: [bx, by, half_z],
                    normal: n1,
                    uv: [u1, 1.0],
                    kind,
                    _pad: 0,
                });
                vertices.push(PcbVertex {
                    pos: [ax, ay, half_z],
                    normal: n0,
                    uv: [u0, 1.0],
                    kind,
                    _pad: 0,
                });

                indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
    }

    PcbMeshData {
        board_rect,
        thickness_mm: thickness,
        vertices,
        indices,
        cap_vertices,
        cap_indices,
        drill_count,
    }
}

/// Exports the 3D PCB mesh to an in-memory glTF 2.0 binary (`.glb`) buffer with PBR materials.
/// Returns `(glb_bytes, total_triangles)`.
pub fn export_glb_bytes(
    mesh: &PcbMeshData,
    soldermask_rgb: [f32; 3],
    finish_rgb: [f32; 3],
    substrate_rgb: [f32; 3],
) -> std::io::Result<(Vec<u8>, usize)> {
    if mesh.vertices.is_empty() || mesh.indices.is_empty() {
        return Err(std::io::Error::other("no 3D board mesh to export"));
    }

    // Group triangles into 3 material buckets: 0 = Board Faces, 1 = FR-4 Edge/Unplated, 2 = Plated Holes
    let mut groups: [Vec<u32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for tri in mesh.indices.as_chunks::<3>().0 {
        let k = mesh.vertices[tri[0] as usize].kind;
        let bucket = match k {
            PCB_KIND_TOP | PCB_KIND_BOTTOM => 0,
            PCB_KIND_PLATED_HOLE => 2,
            _ => 1,
        };
        groups[bucket].extend_from_slice(tri);
    }

    // glTF uses Y-up right-handed coordinates in meters (convert mm -> meters: * 0.001, and map (x, y, z) -> (x, z, -y))
    let mut bin: Vec<u8> = Vec::new();
    let pad4 = |buf: &mut Vec<u8>| {
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    };

    let mut min_pos = [f32::INFINITY; 3];
    let mut max_pos = [f32::NEG_INFINITY; 3];

    let pos_offset = bin.len();
    for v in &mesh.vertices {
        let p = [v.pos[0] * 0.001, v.pos[2] * 0.001, -v.pos[1] * 0.001];
        for i in 0..3 {
            min_pos[i] = min_pos[i].min(p[i]);
            max_pos[i] = max_pos[i].max(p[i]);
            bin.extend_from_slice(&p[i].to_le_bytes());
        }
    }
    let pos_len = bin.len() - pos_offset;
    pad4(&mut bin);

    let norm_offset = bin.len();
    for v in &mesh.vertices {
        let n = [v.normal[0], v.normal[2], -v.normal[1]];
        for c in n {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let norm_len = bin.len() - norm_offset;
    pad4(&mut bin);

    let uv_offset = bin.len();
    for v in &mesh.vertices {
        bin.extend_from_slice(&v.uv[0].to_le_bytes());
        bin.extend_from_slice(&(1.0 - v.uv[1]).to_le_bytes());
    }
    let uv_len = bin.len() - uv_offset;
    pad4(&mut bin);

    let mut buffer_views = vec![
        serde_json::json!({ "buffer": 0, "byteOffset": pos_offset, "byteLength": pos_len, "target": 34962 }),
        serde_json::json!({ "buffer": 0, "byteOffset": norm_offset, "byteLength": norm_len, "target": 34962 }),
        serde_json::json!({ "buffer": 0, "byteOffset": uv_offset, "byteLength": uv_len, "target": 34962 }),
    ];

    let vert_count = mesh.vertices.len();
    let mut accessors = vec![
        serde_json::json!({
            "bufferView": 0,
            "componentType": 5126,
            "count": vert_count,
            "type": "VEC3",
            "min": min_pos,
            "max": max_pos
        }),
        serde_json::json!({
            "bufferView": 1,
            "componentType": 5126,
            "count": vert_count,
            "type": "VEC3"
        }),
        serde_json::json!({
            "bufferView": 2,
            "componentType": 5126,
            "count": vert_count,
            "type": "VEC2"
        }),
    ];

    let mut primitives = Vec::new();
    let mut total_tris = 0usize;
    for (mat_idx, idx_list) in groups.iter().enumerate() {
        if idx_list.is_empty() {
            continue;
        }
        total_tris += idx_list.len() / 3;
        let off = bin.len();
        for &idx in idx_list {
            bin.extend_from_slice(&idx.to_le_bytes());
        }
        let len = bin.len() - off;
        pad4(&mut bin);

        let bv_idx = buffer_views.len();
        buffer_views.push(serde_json::json!({
            "buffer": 0,
            "byteOffset": off,
            "byteLength": len,
            "target": 34963
        }));
        let acc_idx = accessors.len();
        accessors.push(serde_json::json!({
            "bufferView": bv_idx,
            "componentType": 5125,
            "count": idx_list.len(),
            "type": "SCALAR"
        }));
        primitives.push(serde_json::json!({
            "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 },
            "indices": acc_idx,
            "material": mat_idx
        }));
    }

    let gltf = serde_json::json!({
        "asset": { "version": "2.0", "generator": "Gerber Viewer (Rust)" },
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "mesh": 0, "name": "PCB" }],
        "meshes": [{ "name": "PCB_Board", "primitives": primitives }],
        "materials": [
            {
                "name": "Soldermask",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [soldermask_rgb[0], soldermask_rgb[1], soldermask_rgb[2], 1.0],
                    "metallicFactor": 0.05,
                    "roughnessFactor": 0.30
                }
            },
            {
                "name": "FR4_Substrate",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [substrate_rgb[0], substrate_rgb[1], substrate_rgb[2], 1.0],
                    "metallicFactor": 0.0,
                    "roughnessFactor": 0.72
                }
            },
            {
                "name": "Plated_Finish",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [finish_rgb[0], finish_rgb[1], finish_rgb[2], 1.0],
                    "metallicFactor": 0.92,
                    "roughnessFactor": 0.22
                }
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

    // GLB header: magic "glTF", version 2, total byte length
    out.extend_from_slice(&0x4654_6C67u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());

    // JSON chunk
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_bytes);

    // BIN chunk
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);

    Ok((out, total_tris))
}

/// Exports the 3D PCB mesh to a self-contained glTF 2.0 binary (`.glb`) file with PBR materials
/// for Top/Bottom soldermask, FR-4 edges, and metallic plated through-hole barrels.
/// Returns the total triangle count written.
pub fn export_glb(
    path: &Path,
    mesh: &PcbMeshData,
    soldermask_rgb: [f32; 3],
    finish_rgb: [f32; 3],
    substrate_rgb: [f32; 3],
) -> std::io::Result<usize> {
    let (bytes, total_tris) = export_glb_bytes(mesh, soldermask_rgb, finish_rgb, substrate_rgb)?;
    let file = std::fs::File::create(path)?;
    let mut w = std::io::BufWriter::new(file);
    w.write_all(&bytes)?;
    w.flush()?;
    Ok(total_tris)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gerber_lib::GerberFile;

    #[test]
    fn build_pcb_mesh_cuts_holes_and_exports_valid_glb() {
        let outline_gbr = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,0.1*%\nD10*\nX0Y0D02*\nX20000000Y0D01*\nX20000000Y10000000D01*\nX0Y10000000D01*\nX0Y0D01*\nM02*\n";
        let drill_gbr = b"%FSLAX26Y26*%\n%MOMM*%\n%ADD10C,1.5*%\nD10*\nX5000000Y5000000D03*\nX15000000Y5000000D03*\nM02*\n";

        let mut of = GerberFile::new();
        of.parse_memory(outline_gbr).unwrap();
        let og = LayerGeometry::build(&of, true);

        let mut df = GerberFile::new();
        df.parse_memory(drill_gbr).unwrap();
        let dg = LayerGeometry::build(&df, false);

        let mesh = build_pcb_mesh(Some(&og), &[&dg], Rect::default(), 1.6);
        assert_eq!(mesh.drill_count, 2);
        assert!(!mesh.vertices.is_empty());
        assert!(!mesh.indices.is_empty());
        assert!(!mesh.cap_indices.is_empty());
        // Must contain top, bottom, edge, AND plated hole barrel vertices
        assert!(mesh.vertices.iter().any(|v| v.kind == PCB_KIND_TOP));
        assert!(mesh.vertices.iter().any(|v| v.kind == PCB_KIND_BOTTOM));
        assert!(mesh.vertices.iter().any(|v| v.kind == PCB_KIND_EDGE));
        assert!(mesh.vertices.iter().any(|v| v.kind == PCB_KIND_PLATED_HOLE));

        let out = std::env::temp_dir().join("gerber_viewer_test_board.glb");
        let tris = export_glb(&out, &mesh, [0.05, 0.35, 0.12], [0.85, 0.72, 0.32], [0.65, 0.58, 0.35]).unwrap();
        assert_eq!(tris, mesh.indices.len() / 3);
        let bytes = std::fs::read(&out).unwrap();
        assert_eq!(&bytes[0..4], b"glTF");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 2);
        let _ = std::fs::remove_file(&out);
    }
}
