//! Pure safe Rust ISO 10303-21 STEP AP214 (`AUTOMOTIVE_DESIGN`) colored B-Rep exporter for the
//! physical 3D PCB stackup.
//!
//! Each classified PCB layer (FR-4 core with drill holes, top/bottom/inner copper, exposed
//! metallic pads, top/bottom soldermask, top/bottom silkscreen, and top/bottom solder paste) is
//! emitted as watertight `MANIFOLD_SOLID_BREP` solids with flat `PLANE` caps, shared manifold
//! edges, AP214 per-layer `COLOUR_RGB` styling, and true analytic `CYLINDRICAL_SURFACE` + `CIRCLE`
//! geometry for circular drill holes.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use crate::pcb_model::{
    COPPER_THICKNESS_MM, MASK_HEIGHT_MM, PASTE_THICKNESS_MM, PcbModelInput, PcbStackupShapes,
    SILK_THICKNESS_MM, Shapes2d, resolve_pcb_stackup_shapes,
};

/// Color palette (linear RGB 0..1 matching the 3D viewport) used to style exported STEP solids.
#[derive(Clone, Copy, Debug)]
pub struct StepExportColors {
    pub substrate_rgb: [f32; 3],
    pub top_mask_rgb: [f32; 3],
    pub bottom_mask_rgb: [f32; 3],
    pub finish_rgb: [f32; 3],
    pub silk_rgb: [f32; 3],
}

fn linear_to_srgb(c: f32) -> f64 {
    let c = c.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    s.clamp(0.0, 1.0) as f64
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

/// Cleans a 2D closed polygon contour for exact B-Rep emission:
/// - removes near-duplicate consecutive vertices (`< 1e-4 mm`)
/// - removes redundant collinear vertices (`perp_err < 1e-6 mm`)
/// - enforces CCW orientation for outer boundaries (`want_ccw = true`) or CW for holes (`false`).
fn clean_contour(raw: &[[f64; 2]], want_ccw: bool) -> Option<Vec<[f64; 2]>> {
    const MIN_EDGE_SQ: f64 = 1e-8; // (1e-4 mm)^2
    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(raw.len());
    for &p in raw {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        if let Some(&last) = pts.last() {
            let dx = p[0] - last[0];
            let dy = p[1] - last[1];
            if dx * dx + dy * dy < MIN_EDGE_SQ {
                continue;
            }
        }
        pts.push(p);
    }
    while pts.len() >= 2 {
        let first = pts[0];
        let last = *pts.last().unwrap();
        let dx = first[0] - last[0];
        let dy = first[1] - last[1];
        if dx * dx + dy * dy < MIN_EDGE_SQ {
            pts.pop();
        } else {
            break;
        }
    }
    if pts.len() < 3 {
        return None;
    }

    // Collapse collinear vertices so no zero-angle sliver faces or degenerate lines are emitted
    let mut simplified: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    let n = pts.len();
    for i in 0..n {
        let prev = pts[(i + n - 1) % n];
        let curr = pts[i];
        let next = pts[(i + 1) % n];
        let ax = curr[0] - prev[0];
        let ay = curr[1] - prev[1];
        let bx = next[0] - curr[0];
        let by = next[1] - curr[1];
        let la = ax.hypot(ay);
        let lb = bx.hypot(by);
        if la < 1e-4 || lb < 1e-4 {
            continue;
        }
        let cross = (ax * by - ay * bx).abs();
        let dot = ax * bx + ay * by;
        // Skip only if nearly straight forward (dot > 0 and perpendicular deviation < 1e-6 mm)
        if dot > 0.0 && cross / (la + lb) < 1e-6 {
            continue;
        }
        simplified.push(curr);
    }
    if simplified.len() < 3 {
        return None;
    }

    let area = signed_area(&simplified);
    if area.abs() < 1e-6 {
        return None;
    }
    if (want_ccw && area < 0.0) || (!want_ccw && area > 0.0) {
        simplified.reverse();
    }
    Some(simplified)
}

/// Checks whether a cleaned CW hole contour matches one of the exact circular drills `[cx, cy, r]`
/// (in board coordinates). Returns centered `(hx, hy, radius)` when matched.
fn match_circular_drill(
    contour: &[[f64; 2]],
    drills: &[[f64; 3]],
    cx_board: f64,
    cy_board: f64,
) -> Option<[f64; 3]> {
    if contour.len() < 12 || drills.is_empty() {
        return None;
    }
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for &[x, y] in contour {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let bx = 0.5 * (min_x + max_x);
    let by = 0.5 * (min_y + max_y);
    let rx = 0.5 * (max_x - min_x);
    let ry = 0.5 * (max_y - min_y);
    if (rx - ry).abs() > (rx.max(ry) * 0.06).max(0.02) {
        return None;
    }

    for &[dx, dy, dr] in drills {
        if (bx - dx).hypot(by - dy) > (dr * 0.08).max(0.025) {
            continue;
        }
        if (rx - dr).abs() > (dr * 0.08).max(0.025) || (ry - dr).abs() > (dr * 0.08).max(0.025) {
            continue;
        }
        let tol = (dr * 0.04).max(0.015);
        let mut qmask = 0u8;
        let mut all_on_circle = true;
        for &[px, py] in contour {
            let ox = px - dx;
            let oy = py - dy;
            if (ox.hypot(oy) - dr).abs() > tol {
                all_on_circle = false;
                break;
            }
            let q = match (ox >= 0.0, oy >= 0.0) {
                (true, true) => 1u8,
                (false, true) => 2u8,
                (false, false) => 4u8,
                (true, false) => 8u8,
            };
            qmask |= q;
        }
        if all_on_circle && qmask == 0x0F {
            return Some([dx - cx_board, dy - cy_board, dr]);
        }
    }
    None
}

/// Formats an ISO 10303-21 compliant `REAL` literal (always includes a decimal point, never `-0.`).
fn fmt_real(buf: &mut String, v: f64) {
    let v = if !v.is_finite() || v.abs() < 5e-7 {
        0.0
    } else {
        v
    };
    let start = buf.len();
    let _ = write!(buf, "{v:.6}");
    while buf.len() > start + 1 && buf.ends_with('0') {
        buf.pop();
    }
    // Keep the trailing '.' so STEP parsers always read a REAL (not INTEGER)
    if !buf[start..].contains('.') {
        buf.push('.');
    }
}

fn push_point_coords(buf: &mut String, p: [f64; 3]) {
    buf.push('(');
    fmt_real(buf, p[0]);
    buf.push(',');
    fmt_real(buf, p[1]);
    buf.push(',');
    fmt_real(buf, p[2]);
    buf.push(')');
}

struct StepWriter {
    out: String,
    next_id: u32,
    dir_x: u32,
    dir_z: u32,
    dir_neg_z: u32,
    root_axis: u32,
    geom_ctx: u32,
    pds: u32,
    solids: Vec<u32>,
    styled_items: Vec<u32>,
}

impl StepWriter {
    fn new(product_name: &str) -> Self {
        let mut w = Self {
            out: String::with_capacity(256 * 1024),
            next_id: 1,
            dir_x: 0,
            dir_z: 0,
            dir_neg_z: 0,
            root_axis: 0,
            geom_ctx: 0,
            pds: 0,
            solids: Vec::new(),
            styled_items: Vec::new(),
        };

        let safe_name = product_name.replace('\'', "");
        let _ = writeln!(w.out, "ISO-10303-21;");
        let _ = writeln!(w.out, "HEADER;");
        let _ = writeln!(
            w.out,
            "FILE_DESCRIPTION(('Gerber Viewer 3D PCB Stackup'),'2;1');"
        );
        let _ = writeln!(
            w.out,
            "FILE_NAME('{safe_name}.step','2026-01-01T00:00:00',('Gerber Viewer'),('Gerber Viewer'),'gerber-3d STEP AP214','gerber-viewer','');"
        );
        let _ = writeln!(
            w.out,
            "FILE_SCHEMA(('AUTOMOTIVE_DESIGN {{ 1 0 10303 214 1 1 1 1 }}'));"
        );
        let _ = writeln!(w.out, "ENDSEC;");
        let _ = writeln!(w.out, "DATA;");

        let app_ctx = w.emit("APPLICATION_CONTEXT('automotive design')");
        let _ = w.emit(&format!(
            "APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#{app_ctx})"
        ));
        let prod_ctx = w.emit(&format!("PRODUCT_CONTEXT('',#{app_ctx},'mechanical')"));
        let prod = w.emit(&format!(
            "PRODUCT('{safe_name}','{safe_name}','',(#{prod_ctx}))"
        ));
        let pdf = w.emit(&format!("PRODUCT_DEFINITION_FORMATION('','',#{prod})"));
        let pdc = w.emit(&format!(
            "PRODUCT_DEFINITION_CONTEXT('part definition',#{app_ctx},'design')"
        ));
        let pd = w.emit(&format!("PRODUCT_DEFINITION('design','',#{pdf},#{pdc})"));
        let pds = w.emit(&format!("PRODUCT_DEFINITION_SHAPE('','',#{pd})"));
        let _ = w.emit(&format!(
            "PRODUCT_RELATED_PRODUCT_CATEGORY('part',$,(#{prod}))"
        ));

        let len_unit = w.emit("( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )");
        let ang_unit = w.emit("( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) )");
        let sa_unit = w.emit("( NAMED_UNIT(*) SI_UNIT($,.STERADIAN.) SOLID_ANGLE_UNIT() )");
        let unc = w.emit(&format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-04),#{len_unit},'distance_accuracy_value','confusion accuracy')"
        ));
        let geom_ctx = w.emit(&format!(
            "( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{unc})) GLOBAL_UNIT_ASSIGNED_CONTEXT((#{len_unit},#{ang_unit},#{sa_unit})) REPRESENTATION_CONTEXT('Context #1','3D Context with UNIT and UNCERTAINTY') )"
        ));

        let origin = w.cartesian_point([0.0, 0.0, 0.0]);
        let dir_x = w.direction([1.0, 0.0, 0.0]);
        let dir_z = w.direction([0.0, 0.0, 1.0]);
        let dir_neg_z = w.direction([0.0, 0.0, -1.0]);
        let root_axis = w.axis2_placement_3d(origin, dir_z, dir_x);

        w.dir_x = dir_x;
        w.dir_z = dir_z;
        w.dir_neg_z = dir_neg_z;
        w.root_axis = root_axis;
        w.geom_ctx = geom_ctx;
        w.pds = pds;
        w
    }

    fn alloc(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn emit(&mut self, body: &str) -> u32 {
        let id = self.alloc();
        let _ = writeln!(self.out, "#{id}={body};");
        id
    }

    fn cartesian_point(&mut self, p: [f64; 3]) -> u32 {
        let id = self.alloc();
        let _ = write!(self.out, "#{id}=CARTESIAN_POINT('',");
        push_point_coords(&mut self.out, p);
        self.out.push_str(");\n");
        id
    }

    fn direction(&mut self, d: [f64; 3]) -> u32 {
        let id = self.alloc();
        let _ = write!(self.out, "#{id}=DIRECTION('',");
        push_point_coords(&mut self.out, d);
        self.out.push_str(");\n");
        id
    }

    fn vector(&mut self, dir: u32, mag: f64) -> u32 {
        let id = self.alloc();
        let _ = write!(self.out, "#{id}=VECTOR('',#{dir},");
        fmt_real(&mut self.out, mag);
        self.out.push_str(");\n");
        id
    }

    fn axis2_placement_3d(&mut self, loc: u32, axis: u32, ref_dir: u32) -> u32 {
        let id = self.alloc();
        let _ = writeln!(
            self.out,
            "#{id}=AXIS2_PLACEMENT_3D('',#{loc},#{axis},#{ref_dir});"
        );
        id
    }

    fn plane(&mut self, axis: u32) -> u32 {
        let id = self.alloc();
        let _ = writeln!(self.out, "#{id}=PLANE('',#{axis});");
        id
    }

    fn line(&mut self, pt: u32, vec_id: u32) -> u32 {
        let id = self.alloc();
        let _ = writeln!(self.out, "#{id}=LINE('',#{pt},#{vec_id});");
        id
    }

    fn circle(&mut self, axis: u32, radius: f64) -> u32 {
        let id = self.alloc();
        let _ = write!(self.out, "#{id}=CIRCLE('',#{axis},");
        fmt_real(&mut self.out, radius);
        self.out.push_str(");\n");
        id
    }

    fn cylindrical_surface(&mut self, axis: u32, radius: f64) -> u32 {
        let id = self.alloc();
        let _ = write!(self.out, "#{id}=CYLINDRICAL_SURFACE('',#{axis},");
        fmt_real(&mut self.out, radius);
        self.out.push_str(");\n");
        id
    }

    fn vertex_point(&mut self, pt: u32) -> u32 {
        let id = self.alloc();
        let _ = writeln!(self.out, "#{id}=VERTEX_POINT('',#{pt});");
        id
    }

    fn edge_curve(&mut self, v0: u32, v1: u32, geom: u32, same_sense: bool) -> u32 {
        let id = self.alloc();
        let sense = if same_sense { ".T." } else { ".F." };
        let _ = writeln!(self.out, "#{id}=EDGE_CURVE('',#{v0},#{v1},#{geom},{sense});");
        id
    }

    fn oriented_edge(&mut self, edge: u32, orientation: bool) -> u32 {
        let id = self.alloc();
        let flag = if orientation { ".T." } else { ".F." };
        let _ = writeln!(self.out, "#{id}=ORIENTED_EDGE('',*,*,#{edge},{flag});");
        id
    }

    fn edge_loop(&mut self, edges: &[u32]) -> u32 {
        let id = self.alloc();
        let _ = write!(self.out, "#{id}=EDGE_LOOP('',(");
        for (i, e) in edges.iter().enumerate() {
            if i > 0 {
                self.out.push(',');
            }
            let _ = write!(self.out, "#{e}");
        }
        self.out.push_str("));\n");
        id
    }

    fn face_bound(&mut self, loop_id: u32, is_outer: bool) -> u32 {
        let id = self.alloc();
        let kw = if is_outer {
            "FACE_OUTER_BOUND"
        } else {
            "FACE_BOUND"
        };
        let _ = writeln!(self.out, "#{id}={kw}('',#{loop_id},.T.);");
        id
    }

    fn advanced_face(&mut self, bounds: &[u32], surf: u32, same_sense: bool) -> u32 {
        let id = self.alloc();
        let sense = if same_sense { ".T." } else { ".F." };
        let _ = write!(self.out, "#{id}=ADVANCED_FACE('',(");
        for (i, b) in bounds.iter().enumerate() {
            if i > 0 {
                self.out.push(',');
            }
            let _ = write!(self.out, "#{b}");
        }
        let _ = writeln!(self.out, "),#{surf},{sense});");
        id
    }

    fn create_color_style(&mut self, rgb_srgb: [f64; 3]) -> u32 {
        let col = self.alloc();
        let _ = write!(self.out, "#{col}=COLOUR_RGB('',");
        fmt_real(&mut self.out, rgb_srgb[0]);
        self.out.push(',');
        fmt_real(&mut self.out, rgb_srgb[1]);
        self.out.push(',');
        fmt_real(&mut self.out, rgb_srgb[2]);
        self.out.push_str(");\n");
        let fac = self.emit(&format!("FILL_AREA_STYLE_COLOUR('',#{col})"));
        let fas = self.emit(&format!("FILL_AREA_STYLE('',(#{fac}))"));
        let ssfa = self.emit(&format!("SURFACE_STYLE_FILL_AREA(#{fas})"));
        let sss = self.emit(&format!("SURFACE_SIDE_STYLE('',(#{ssfa}))"));
        let ssu = self.emit(&format!("SURFACE_STYLE_USAGE(.BOTH.,#{sss})"));
        self.emit(&format!("PRESENTATION_STYLE_ASSIGNMENT((#{ssu}))"))
    }

    /// Emits a vertical planar-walled loop (outer CCW or hole CW) between `z0` and `z1`.
    /// Returns `(top_bound_id, bot_bound_id)` and appends all side wall faces to `wall_faces`.
    fn emit_polygonal_loop(
        &mut self,
        pts_centered: &[[f64; 2]],
        z0: f64,
        z1: f64,
        is_outer: bool,
        wall_faces: &mut Vec<u32>,
    ) -> (u32, u32) {
        let n = pts_centered.len();
        let height = z1 - z0;
        let v_up = self.vector(self.dir_z, height);

        let mut p_bot = Vec::with_capacity(n);
        let mut p_top = Vec::with_capacity(n);
        let mut v_bot = Vec::with_capacity(n);
        let mut v_top = Vec::with_capacity(n);
        let mut e_vert = Vec::with_capacity(n);

        for &[x, y] in pts_centered {
            let pb = self.cartesian_point([x, y, z0]);
            let pt = self.cartesian_point([x, y, z1]);
            let vb = self.vertex_point(pb);
            let vt = self.vertex_point(pt);
            let vl = self.line(pb, v_up);
            let ev = self.edge_curve(vb, vt, vl, true);
            p_bot.push(pb);
            p_top.push(pt);
            v_bot.push(vb);
            v_top.push(vt);
            e_vert.push(ev);
        }

        let mut e_bot = Vec::with_capacity(n);
        let mut e_top = Vec::with_capacity(n);

        for i in 0..n {
            let j = (i + 1) % n;
            let a = pts_centered[i];
            let b = pts_centered[j];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy).max(1e-9);
            let tx = dx / len;
            let ty = dy / len;

            let dir_t = self.direction([tx, ty, 0.0]);
            let vec_t = self.vector(dir_t, len);

            let lb = self.line(p_bot[i], vec_t);
            let eb = self.edge_curve(v_bot[i], v_bot[j], lb, true);
            e_bot.push(eb);

            let lt = self.line(p_top[i], vec_t);
            let et = self.edge_curve(v_top[i], v_top[j], lt, true);
            e_top.push(et);

            // Outward wall normal points to the RIGHT of directed edge A -> B:
            // N_out = T x +Z = (ty, -tx, 0) for both CCW outer loops and CW hole loops.
            let dir_n = self.direction([ty, -tx, 0.0]);
            let wall_ax = self.axis2_placement_3d(p_bot[i], dir_n, dir_t);
            let wall_plane = self.plane(wall_ax);

            let oe0 = self.oriented_edge(eb, true);
            let oe1 = self.oriented_edge(e_vert[j], true);
            let oe2 = self.oriented_edge(et, false);
            let oe3 = self.oriented_edge(e_vert[i], false);
            let wloop = self.edge_loop(&[oe0, oe1, oe2, oe3]);
            let wbound = self.face_bound(wloop, true);
            let wface = self.advanced_face(&[wbound], wall_plane, true);
            wall_faces.push(wface);
        }

        // Top face (+Z): traverse edges forward (CCW for outer, CW for hole)
        let mut top_oes = Vec::with_capacity(n);
        for &et in &e_top {
            top_oes.push(self.oriented_edge(et, true));
        }
        let top_loop = self.edge_loop(&top_oes);
        let top_bound = self.face_bound(top_loop, is_outer);

        // Bottom face (-Z): traverse edges in reverse with orientation .F.
        let mut bot_oes = Vec::with_capacity(n);
        for &eb in e_bot.iter().rev() {
            bot_oes.push(self.oriented_edge(eb, false));
        }
        let bot_loop = self.edge_loop(&bot_oes);
        let bot_bound = self.face_bound(bot_loop, is_outer);

        (top_bound, bot_bound)
    }

    /// Emits a true analytic circular drill hole as two 180° `CYLINDRICAL_SURFACE` faces with
    /// exact `CIRCLE` curves (shared by top cap, bottom cap, and both semicylinders with exact
    /// opposite manifold edge orientations).
    fn emit_analytic_cylindrical_hole(
        &mut self,
        hx: f64,
        hy: f64,
        radius: f64,
        z0: f64,
        z1: f64,
        wall_faces: &mut Vec<u32>,
    ) -> (u32, u32) {
        let height = z1 - z0;
        let v_up = self.vector(self.dir_z, height);

        let c_bot = self.cartesian_point([hx, hy, z0]);
        let c_top = self.cartesian_point([hx, hy, z1]);
        let ax_bot = self.axis2_placement_3d(c_bot, self.dir_z, self.dir_x);
        let ax_top = self.axis2_placement_3d(c_top, self.dir_z, self.dir_x);

        let circ_bot = self.circle(ax_bot, radius);
        let circ_top = self.circle(ax_top, radius);
        let cyl_surf = self.cylindrical_surface(ax_bot, radius);

        let pb0 = self.cartesian_point([hx + radius, hy, z0]);
        let pb1 = self.cartesian_point([hx - radius, hy, z0]);
        let pt0 = self.cartesian_point([hx + radius, hy, z1]);
        let pt1 = self.cartesian_point([hx - radius, hy, z1]);

        let vb0 = self.vertex_point(pb0);
        let vb1 = self.vertex_point(pb1);
        let vt0 = self.vertex_point(pt0);
        let vt1 = self.vertex_point(pt1);

        // Two vertical seam edges
        let lv0 = self.line(pb0, v_up);
        let lv1 = self.line(pb1, v_up);
        let ev0 = self.edge_curve(vb0, vt0, lv0, true);
        let ev1 = self.edge_curve(vb1, vt1, lv1, true);

        // Four CCW semicircular arc edges (+Y upper half: 0 -> PI; -Y lower half: PI -> 2PI)
        let eb_upper = self.edge_curve(vb0, vb1, circ_bot, true);
        let eb_lower = self.edge_curve(vb1, vb0, circ_bot, true);
        let et_upper = self.edge_curve(vt0, vt1, circ_top, true);
        let et_lower = self.edge_curve(vt1, vt0, circ_top, true);

        // Upper semicylinder (+Y half): same_sense = .F. flips CYLINDRICAL_SURFACE normal inward (-Y)
        let u0 = self.oriented_edge(eb_upper, false);
        let u1 = self.oriented_edge(ev0, true);
        let u2 = self.oriented_edge(et_upper, true);
        let u3 = self.oriented_edge(ev1, false);
        let u_loop = self.edge_loop(&[u0, u1, u2, u3]);
        let u_bound = self.face_bound(u_loop, true);
        wall_faces.push(self.advanced_face(&[u_bound], cyl_surf, false));

        // Lower semicylinder (-Y half): same_sense = .F. flips CYLINDRICAL_SURFACE normal inward (+Y)
        let l0 = self.oriented_edge(eb_lower, false);
        let l1 = self.oriented_edge(ev1, true);
        let l2 = self.oriented_edge(et_lower, true);
        let l3 = self.oriented_edge(ev0, false);
        let l_loop = self.edge_loop(&[l0, l1, l2, l3]);
        let l_bound = self.face_bound(l_loop, true);
        wall_faces.push(self.advanced_face(&[l_bound], cyl_surf, false));

        // Top face (+Z): hole loop must be CW in XY -> traverse lower then upper with .F.
        let t0 = self.oriented_edge(et_lower, false);
        let t1 = self.oriented_edge(et_upper, false);
        let top_loop = self.edge_loop(&[t0, t1]);
        let top_bound = self.face_bound(top_loop, false);

        // Bottom face (-Z): hole loop must be CCW in XY -> traverse upper then lower with .T.
        let b0 = self.oriented_edge(eb_upper, true);
        let b1 = self.oriented_edge(eb_lower, true);
        let bot_loop = self.edge_loop(&[b0, b1]);
        let bot_bound = self.face_bound(bot_loop, false);

        (top_bound, bot_bound)
    }

    /// Extrudes every polygon-with-holes in `shapes` between `z0` and `z1` as named, colored
    /// `MANIFOLD_SOLID_BREP` bodies.
    #[allow(clippy::too_many_arguments)]
    fn add_extruded_layer(
        &mut self,
        layer_name: &str,
        shapes: &Shapes2d,
        z0: f64,
        z1: f64,
        cx_board: f64,
        cy_board: f64,
        drills: &[[f64; 3]],
        rgb_srgb: [f64; 3],
    ) {
        if shapes.is_empty() || z1 <= z0 + 1e-6 {
            return;
        }
        let style_id = self.create_color_style(rgb_srgb);

        // Shared horizontal top/bottom planes for all solids in this layer
        let top_pt = self.cartesian_point([0.0, 0.0, z1]);
        let bot_pt = self.cartesian_point([0.0, 0.0, z0]);
        let top_ax = self.axis2_placement_3d(top_pt, self.dir_z, self.dir_x);
        let bot_ax = self.axis2_placement_3d(bot_pt, self.dir_neg_z, self.dir_x);
        let top_plane = self.plane(top_ax);
        let bot_plane = self.plane(bot_ax);

        let safe_layer = layer_name.replace('\'', "");
        let mut solid_idx = 0usize;

        for shape in shapes {
            if shape.is_empty() {
                continue;
            }
            let Some(outer_raw) = clean_contour(&shape[0], true) else {
                continue;
            };
            let outer_centered: Vec<[f64; 2]> = outer_raw
                .iter()
                .map(|&[x, y]| [x - cx_board, y - cy_board])
                .collect();

            let mut wall_faces = Vec::new();
            let mut top_bounds = Vec::new();
            let mut bot_bounds = Vec::new();

            let (tb, bb) =
                self.emit_polygonal_loop(&outer_centered, z0, z1, true, &mut wall_faces);
            top_bounds.push(tb);
            bot_bounds.push(bb);

            for hole_contour in &shape[1..] {
                let Some(hole_raw) = clean_contour(hole_contour, false) else {
                    continue;
                };
                if let Some([hx, hy, hr]) =
                    match_circular_drill(&hole_raw, drills, cx_board, cy_board)
                {
                    let (htb, hbb) =
                        self.emit_analytic_cylindrical_hole(hx, hy, hr, z0, z1, &mut wall_faces);
                    top_bounds.push(htb);
                    bot_bounds.push(hbb);
                } else {
                    let hole_centered: Vec<[f64; 2]> = hole_raw
                        .iter()
                        .map(|&[x, y]| [x - cx_board, y - cy_board])
                        .collect();
                    let (htb, hbb) =
                        self.emit_polygonal_loop(&hole_centered, z0, z1, false, &mut wall_faces);
                    top_bounds.push(htb);
                    bot_bounds.push(hbb);
                }
            }

            let top_face = self.advanced_face(&top_bounds, top_plane, true);
            let bot_face = self.advanced_face(&bot_bounds, bot_plane, true);

            let mut all_faces = Vec::with_capacity(wall_faces.len() + 2);
            all_faces.push(top_face);
            all_faces.push(bot_face);
            all_faces.extend_from_slice(&wall_faces);

            let shell = self.alloc();
            let _ = write!(self.out, "#{shell}=CLOSED_SHELL('',(");
            for (i, f) in all_faces.iter().enumerate() {
                if i > 0 {
                    self.out.push(',');
                }
                let _ = write!(self.out, "#{f}");
            }
            self.out.push_str("));\n");

            solid_idx += 1;
            let body_name = if solid_idx == 1 {
                safe_layer.clone()
            } else {
                format!("{safe_layer}_{solid_idx}")
            };
            let solid = self.emit(&format!("MANIFOLD_SOLID_BREP('{body_name}',#{shell})"));
            let styled = self.emit(&format!("STYLED_ITEM('color',(#{style_id}),#{solid})"));
            self.solids.push(solid);
            self.styled_items.push(styled);
        }
    }

    fn finish(mut self) -> (Vec<u8>, usize) {
        let solid_count = self.solids.len();

        let brep_rep = self.alloc();
        let _ = write!(
            self.out,
            "#{brep_rep}=ADVANCED_BREP_SHAPE_REPRESENTATION('PCB',(#{}",
            self.root_axis
        );
        for &s in &self.solids {
            let _ = write!(self.out, ",#{s}");
        }
        let _ = writeln!(self.out, "),#{});", self.geom_ctx);

        let _ = self.emit(&format!(
            "SHAPE_DEFINITION_REPRESENTATION(#{},#{brep_rep})",
            self.pds
        ));

        if !self.styled_items.is_empty() {
            let pres = self.alloc();
            let _ = write!(
                self.out,
                "#{pres}=MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION('',("
            );
            for (i, s) in self.styled_items.iter().enumerate() {
                if i > 0 {
                    self.out.push(',');
                }
                let _ = write!(self.out, "#{s}");
            }
            let _ = writeln!(self.out, "),#{});", self.geom_ctx);
        }

        let _ = writeln!(self.out, "ENDSEC;");
        let _ = writeln!(self.out, "END-ISO-10303-21;");

        (self.out.into_bytes(), solid_count)
    }
}

/// Exports boolean-resolved PCB stackup shapes to an ISO 10303-21 STEP AP214 UTF-8 buffer.
/// Returns `(step_bytes, solid_count)`.
pub fn export_stackup_step_bytes(
    shapes: &PcbStackupShapes,
    colors: StepExportColors,
) -> std::io::Result<(Vec<u8>, usize)> {
    if shapes.substrate.is_empty() {
        return Err(std::io::Error::other("no 3D board geometry to export"));
    }

    let half_z = shapes.thickness_mm as f64 * 0.5;
    let cu_h = COPPER_THICKNESS_MM as f64;
    let mask_h = MASK_HEIGHT_MM as f64;
    let silk_h = SILK_THICKNESS_MM as f64;
    let paste_h = PASTE_THICKNESS_MM as f64;

    let cx = shapes.board_rect.center().x;
    let cy = shapes.board_rect.center().y;
    let drills = &shapes.circular_drills;

    let srgb_of = |c: [f32; 3]| [linear_to_srgb(c[0]), linear_to_srgb(c[1]), linear_to_srgb(c[2])];
    let sub_col = srgb_of(colors.substrate_rgb);
    let top_mask_col = srgb_of(colors.top_mask_rgb);
    let bot_mask_col = srgb_of(colors.bottom_mask_rgb);
    let fin_col = srgb_of(colors.finish_rgb);
    let silk_col = srgb_of(colors.silk_rgb);
    let bare_cu_col = srgb_of([0.78, 0.44, 0.24]);
    let paste_col = srgb_of([0.62, 0.64, 0.66]);

    let mut w = StepWriter::new("PCB");

    // 1. FR-4 Substrate Core (with exact analytic cylindrical drill holes)
    w.add_extruded_layer(
        "FR4_Core",
        &shapes.substrate,
        -half_z,
        half_z,
        cx,
        cy,
        drills,
        sub_col,
    );

    // 2. Top Copper, Exposed Pads, Soldermask, Silkscreen, Solder Paste
    w.add_extruded_layer(
        "Top_Copper",
        &shapes.top_copper,
        half_z,
        half_z + cu_h,
        cx,
        cy,
        drills,
        bare_cu_col,
    );
    w.add_extruded_layer(
        "Top_Pads",
        &shapes.top_pads,
        half_z,
        half_z + cu_h,
        cx,
        cy,
        drills,
        fin_col,
    );
    w.add_extruded_layer(
        "Top_Soldermask",
        &shapes.top_mask,
        half_z,
        half_z + mask_h,
        cx,
        cy,
        drills,
        top_mask_col,
    );
    w.add_extruded_layer(
        "Top_Silkscreen",
        &shapes.top_silk,
        half_z + mask_h,
        half_z + mask_h + silk_h,
        cx,
        cy,
        drills,
        silk_col,
    );
    w.add_extruded_layer(
        "Top_Paste",
        &shapes.top_paste,
        half_z + cu_h,
        half_z + cu_h + paste_h,
        cx,
        cy,
        drills,
        paste_col,
    );

    // 3. Bottom Copper, Exposed Pads, Soldermask, Silkscreen, Solder Paste
    w.add_extruded_layer(
        "Bottom_Copper",
        &shapes.bottom_copper,
        -half_z - cu_h,
        -half_z,
        cx,
        cy,
        drills,
        bare_cu_col,
    );
    w.add_extruded_layer(
        "Bottom_Pads",
        &shapes.bottom_pads,
        -half_z - cu_h,
        -half_z,
        cx,
        cy,
        drills,
        fin_col,
    );
    w.add_extruded_layer(
        "Bottom_Soldermask",
        &shapes.bottom_mask,
        -half_z - mask_h,
        -half_z,
        cx,
        cy,
        drills,
        bot_mask_col,
    );
    w.add_extruded_layer(
        "Bottom_Silkscreen",
        &shapes.bottom_silk,
        -half_z - mask_h - silk_h,
        -half_z - mask_h,
        cx,
        cy,
        drills,
        silk_col,
    );
    w.add_extruded_layer(
        "Bottom_Paste",
        &shapes.bottom_paste,
        -half_z - cu_h - paste_h,
        -half_z - cu_h,
        cx,
        cy,
        drills,
        paste_col,
    );

    // 4. Inner Copper Layers (evenly spaced inside the FR-4 core)
    let inner_n = shapes.inner_copper.len();
    for (idx, inner) in shapes.inner_copper.iter().enumerate() {
        if inner.is_empty() {
            continue;
        }
        let frac = (idx as f64 + 1.0) / (inner_n as f64 + 1.0);
        let z_mid = half_z * (1.0 - 2.0 * frac);
        let half_cu = (cu_h * 0.5).min(half_z * 0.25);
        w.add_extruded_layer(
            &format!("Inner_Copper_{}", idx + 1),
            inner,
            z_mid - half_cu,
            z_mid + half_cu,
            cx,
            cy,
            drills,
            bare_cu_col,
        );
    }

    let (bytes, count) = w.finish();
    if count == 0 {
        return Err(std::io::Error::other("no valid STEP solids generated"));
    }
    Ok((bytes, count))
}

/// Resolves all classified layers in `input` and exports a colored ISO 10303-21 STEP AP214 buffer.
/// Returns `(step_bytes, solid_count)`.
pub fn export_model_step_bytes(
    input: &PcbModelInput,
    colors: StepExportColors,
) -> std::io::Result<(Vec<u8>, usize)> {
    let shapes = resolve_pcb_stackup_shapes(input);
    export_stackup_step_bytes(&shapes, colors)
}

/// Writes a colored ISO 10303-21 STEP AP214 file directly to disk.
pub fn export_model_step(
    path: &Path,
    input: &PcbModelInput,
    colors: StepExportColors,
) -> std::io::Result<usize> {
    let (bytes, count) = export_model_step_bytes(input, colors)?;
    let mut f = std::fs::File::create(path)?;
    f.write_all(&bytes)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TesselationQuality;
    use gerber_geom::LayerGeometry;
    use gerber_lib::{GerberFile, Rect};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    /// Verifies that every `EDGE_CURVE` in the exported STEP file is referenced by `ORIENTED_EDGE`
    /// exactly twice with opposite orientations (`+1` `.T.` and `-1` `.F.`), proving topological
    /// 2-manifold watertightness of every solid!
    fn assert_step_is_valid_watertight_manifold(step_text: &str) {
        assert!(step_text.starts_with("ISO-10303-21;\n"));
        assert!(step_text.contains("AUTOMOTIVE_DESIGN"));
        assert!(step_text.contains("ADVANCED_BREP_SHAPE_REPRESENTATION"));
        assert!(step_text.contains("MANIFOLD_SOLID_BREP"));
        assert!(step_text.contains("MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION"));
        assert!(step_text.trim_end().ends_with("END-ISO-10303-21;"));

        let mut edge_counts: HashMap<u32, (usize, usize)> = HashMap::new();
        for line in step_text.lines() {
            if let Some(rest) = line.split("=EDGE_CURVE(").nth(1) {
                let _ = rest;
                if let Some(id_str) = line.strip_prefix('#').and_then(|s| s.split('=').next())
                    && let Ok(id) = id_str.parse::<u32>()
                {
                    edge_counts.entry(id).or_insert((0, 0));
                }
            } else if let Some(rest) = line.split("=ORIENTED_EDGE('',*,*,#").nth(1) {
                let mut parts = rest.split(',');
                let edge_id = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .expect("valid edge id");
                let orient = parts.next().expect("valid orientation");
                let entry = edge_counts.entry(edge_id).or_insert((0, 0));
                if orient.starts_with(".T.") {
                    entry.0 += 1;
                } else if orient.starts_with(".F.") {
                    entry.1 += 1;
                } else {
                    panic!("unexpected orientation: {orient}");
                }
            }
        }
        assert!(!edge_counts.is_empty(), "STEP must contain edges");
        for (eid, (t_cnt, f_cnt)) in &edge_counts {
            assert_eq!(
                (*t_cnt, *f_cnt),
                (1, 1),
                "Edge #{eid} is not 2-manifold balanced: .T.={t_cnt}, .F.={f_cnt}"
            );
        }
    }

    #[test]
    fn step_ap214_export_on_real_gerbers_is_watertight_and_uses_analytic_cylinders() {
        let base =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../gerber_test_files");
        let load = |name: &str| {
            let mut g = GerberFile::new();
            g.parse_file(&base.join(name)).expect(name);
            Arc::new(g)
        };
        let profile = load("wch554g_Profile.gbr");
        let copper_bot = load("wch554g_Copper_Signal_Bot.gbr");
        let mask_bot = load("wch554g_Soldermask_Bot.gbr");
        let profile_geom = Arc::new(LayerGeometry::build(&profile, true));

        // Add a synthetic drill circle inside the board to verify analytic CYLINDRICAL_SURFACE emission
        let br = profile_geom
            .entities
            .iter()
            .fold(Rect::INVERTED_SENTINEL, |acc, e| acc.union_with(&e.bounds));
        let drill_cx = br.center().x;
        let drill_cy = br.center().y;
        let drill_r = 0.75;
        let drill_x = format!("{:06}", (drill_cx * 1000.0).round() as i64);
        let drill_y = format!("{:06}", (drill_cy * 1000.0).round() as i64);
        let drill_src = format!(
            "M48\nMETRIC,TZ\nT1C1.500\n%\nT1\nX{drill_x}Y{drill_y}\nM30\n"
        );
        let mut drill_file = GerberFile::new();
        drill_file
            .parse_memory_named("drill.drl", drill_src.as_bytes())
            .expect("parse synthetic drill");
        let drill_geom = Arc::new(LayerGeometry::build(&drill_file, false));
        let _ = drill_r;

        let input = PcbModelInput {
            outline_geom: Some(profile_geom),
            drill_geoms: vec![drill_geom],
            fallback_extent: Rect::default(),
            thickness_mm: 1.6,
            quality: TesselationQuality::Low,
            custom_limits: None,
            clip_rect: None,
            top_copper: vec![],
            top_mask: vec![],
            top_silk: vec![],
            top_paste: vec![],
            bottom_copper: vec![copper_bot],
            bottom_mask: vec![mask_bot],
            bottom_silk: vec![],
            bottom_paste: vec![],
            inner_copper: vec![],
        };

        let colors = StepExportColors {
            substrate_rgb: [0.56, 0.50, 0.28],
            top_mask_rgb: [0.04, 0.36, 0.13],
            bottom_mask_rgb: [0.04, 0.36, 0.13],
            finish_rgb: [0.90, 0.72, 0.28],
            silk_rgb: [0.95, 0.95, 0.94],
        };

        let (bytes, solids) = export_model_step_bytes(&input, colors).expect("STEP export");
        assert!(solids >= 3, "expected substrate + pads/copper + mask solids, got {solids}");
        let text = String::from_utf8(bytes).expect("valid UTF-8 STEP");
        assert_step_is_valid_watertight_manifold(&text);
        assert!(
            text.contains("CYLINDRICAL_SURFACE") && text.contains("CIRCLE("),
            "circular drill hole should be emitted as true analytic CYLINDRICAL_SURFACE + CIRCLE"
        );
        assert!(text.contains("'FR4_Core'"));
        assert!(text.contains("'Bottom_Soldermask'"));
    }
}
