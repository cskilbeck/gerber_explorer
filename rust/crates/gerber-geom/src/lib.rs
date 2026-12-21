//! Resolution-independent Gerber geometry builder, exact CPU picking, and outline masks.

pub mod mask;
pub mod picking;
pub mod types;

pub use types::*;

use gerber_lib::{
    GerberDraw, GerberDrawElement, GerberFile, GerberNet, GerberPolarity, GerberResult, Rect,
    Vec2d, Vec2f, deg_to_rad, get_arc_extents, rad_to_deg,
};

const MAX_CONTOURS_PER_STENCIL_BATCH: u16 = 64;

/// Resolution-independent GPU geometry + exact CPU picking index for a single Gerber layer.
#[derive(Clone, Debug, Default)]
pub struct LayerGeometry {
    pub got_mask: bool,
    pub mask: SolidShape,

    pub batches: Vec<DrawBatch>,
    pub has_stencil_regions: bool,

    pub entities: Vec<LayerEntity>,
    pub entity_flags: Vec<u8>,

    // Direct convex fill triangles
    pub fill_vertices: Vec<VertexEntity>,
    pub fill_indices: Vec<u32>,

    // Analytic SDF primitives (circles, capsules, arc strokes, rings)
    pub sdf_primitives: Vec<SdfPrimitive>,

    // Stencil-then-cover buffers for general/curved contours
    pub stencil_chord_verts: Vec<VertexEntity>,
    pub stencil_arc_verts: Vec<VertexArcLens>,
    pub stencil_cover_verts: Vec<VertexSolid>,

    // Analytic outlines (straight edges + curved region edges)
    pub outline_lines: Vec<LineInstance>,
    pub outline_vertices: Vec<Vec2f>,
    pub outline_arcs: Vec<SdfPrimitive>,

    // Exact CPU picking geometry
    pub pick_items: Vec<PickItem>,
    pub pick_contours: Vec<PickContour>,
    pub pick_segments: Vec<ContourSegment>,

    current_entity_id: i32,
}

impl LayerGeometry {
    pub fn build(file: &GerberFile, build_mask: bool) -> Self {
        let mut geom = Self {
            current_entity_id: -1,
            ..Default::default()
        };
        if let Err(err) = file.draw(&mut geom) {
            log::warn!("Error building geometry for {}: {}", file.filename, err);
        }
        geom.rebuild_entity_flags();
        if build_mask {
            geom.create_mask();
        }
        geom
    }

    pub fn has_geometry(&self) -> bool {
        !self.batches.is_empty()
    }

    pub fn create_mask(&mut self) {
        self.mask = mask::build_outline_mask(
            &self.sdf_primitives,
            &self.pick_contours,
            &self.pick_segments,
        );
        self.got_mask = !self.mask.is_empty();
    }

    pub fn clear_mask(&mut self) {
        self.mask = SolidShape::default();
        self.got_mask = false;
    }

    pub fn rebuild_entity_flags(&mut self) {
        let max_id = self
            .entities
            .iter()
            .map(|e| e.entity_id().max(0) as usize)
            .max()
            .unwrap_or(0);
        self.entity_flags.clear();
        self.entity_flags.resize(max_id + 1, 0);
        for e in &self.entities {
            if e.entity_id() >= 0 {
                let id = e.entity_id() as usize;
                if id < self.entity_flags.len() {
                    self.entity_flags[id] |= e.flags;
                }
            }
        }
    }

    /// Recomputes `entity_flags` from `entities` and returns `true` if any byte changed.
    pub fn sync_entity_flags(&mut self) -> bool {
        let count = self.entity_flags.len();
        if count == 0 {
            return false;
        }
        let mut merged = vec![0u8; count];
        for e in &self.entities {
            let id = e.entity_id();
            if id >= 0 && (id as usize) < count {
                merged[id as usize] |= e.flags;
            }
        }
        if merged != self.entity_flags {
            self.entity_flags = merged;
            true
        } else {
            false
        }
    }

    fn ensure_entity(&mut self, net: &GerberNet, is_clear: bool) -> usize {
        if net.entity_id != self.current_entity_id || self.entities.is_empty() {
            let flag = if is_clear {
                entity_flags::CLEAR
            } else {
                entity_flags::FILL
            };
            self.entities.push(LayerEntity {
                net: net.clone(),
                pick_first: self.pick_items.len() as u32,
                pick_count: 0,
                num_contours: 0,
                flags: flag,
                bounds: Rect::INVERTED_SENTINEL,
            });
            self.current_entity_id = net.entity_id;
        }
        self.entities.len() - 1
    }

    fn append_sdf_primitive(&mut self, prim: SdfPrimitive, prim_bounds: Rect, net: &GerberNet) {
        let is_clear = prim.is_clear != 0;
        let ent_idx = self.ensure_entity(net, is_clear);

        let prim_idx = self.sdf_primitives.len() as u32;
        self.sdf_primitives.push(prim);

        self.pick_items.push(PickItem {
            index: prim_idx,
            kind: PickItemKind::Sdf,
            is_clear,
        });
        let e = &mut self.entities[ent_idx];
        e.pick_count += 1;
        e.bounds.expand_to_contain(prim_bounds.min_pos);
        e.bounds.expand_to_contain(prim_bounds.max_pos);

        if let Some(last) = self.batches.last_mut()
            && last.kind == DrawBatchKind::SdfPrims
            && last.is_clear == is_clear
            && last.first + last.count == prim_idx
        {
            last.count += 1;
        } else {
            self.batches.push(DrawBatch {
                kind: DrawBatchKind::SdfPrims,
                is_clear,
                contour_count: 0,
                first: prim_idx,
                count: 1,
                arc_first: 0,
                arc_count: 0,
                cover_first: 0,
                cover_count: 0,
            });
        }
    }

    // ------------------------------------------------------------------
    // Exact CPU picking

    pub fn point_in_entity(&self, e: &LayerEntity, pt: Vec2d) -> bool {
        if !e.bounds.contains(pt) {
            return false;
        }
        let entity_is_clear = (e.flags & entity_flags::CLEAR) != 0;
        let mut inside = false;
        let start = e.pick_first as usize;
        let end = start + e.pick_count as usize;
        for pi in &self.pick_items[start..end] {
            let hit = match pi.kind {
                PickItemKind::Sdf => {
                    picking::eval_sdf_cpu(&self.sdf_primitives[pi.index as usize], pt) <= 0.0
                }
                PickItemKind::Contour => {
                    let c = &self.pick_contours[pi.index as usize];
                    if c.bounds.contains(pt) {
                        let segs = &self.pick_segments
                            [c.seg_first as usize..(c.seg_first + c.seg_count) as usize];
                        picking::point_in_contour(segs, pt)
                    } else {
                        false
                    }
                }
            };
            if hit {
                inside = pi.is_clear == entity_is_clear;
            }
        }
        inside
    }

    pub fn rect_touches_entity(&self, e: &LayerEntity, world_rect: &Rect) -> bool {
        if world_rect.contains_rect(&e.bounds) {
            return true;
        }
        if !world_rect.overlaps_rect(&e.bounds) {
            return false;
        }
        let bl = world_rect.min_pos;
        let tr = world_rect.max_pos;
        let tl = Vec2d::new(bl.x, tr.y);
        let br = Vec2d::new(tr.x, bl.y);
        if self.point_in_entity(e, bl)
            || self.point_in_entity(e, tr)
            || self.point_in_entity(e, tl)
            || self.point_in_entity(e, br)
        {
            return true;
        }
        let entity_is_clear = (e.flags & entity_flags::CLEAR) != 0;
        let start = e.pick_first as usize;
        let end = start + e.pick_count as usize;
        for pi in &self.pick_items[start..end] {
            if pi.is_clear != entity_is_clear {
                continue;
            }
            match pi.kind {
                PickItemKind::Sdf => {
                    if picking::rect_touches_sdf(
                        &self.sdf_primitives[pi.index as usize],
                        world_rect,
                    ) {
                        return true;
                    }
                }
                PickItemKind::Contour => {
                    let c = &self.pick_contours[pi.index as usize];
                    if world_rect.overlaps_rect(&c.bounds) {
                        let segs = &self.pick_segments
                            [c.seg_first as usize..(c.seg_first + c.seg_count) as usize];
                        if picking::rect_touches_contour(segs, world_rect) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    pub fn clear_entity_flags(&mut self, flags: u8) {
        for e in &mut self.entities {
            e.flags &= !flags;
        }
    }

    pub fn flag_entities_at_point(&mut self, pt: Vec2d, clear_flags: u8, set_flags: u8) -> usize {
        let mut count = 0;
        for i in 0..self.entities.len() {
            self.entities[i].flags &= !clear_flags;
            if self.point_in_entity(&self.entities[i], pt) {
                self.entities[i].flags |= set_flags;
                count += 1;
            }
        }
        count
    }

    pub fn flag_touching_entities(
        &mut self,
        world_rect: Rect,
        clear_flags: u8,
        set_flags: u8,
    ) -> usize {
        let norm = world_rect.normalize();
        let mut count = 0;
        for i in 0..self.entities.len() {
            self.entities[i].flags &= !clear_flags;
            if self.rect_touches_entity(&self.entities[i], &norm) {
                self.entities[i].flags |= set_flags;
                count += 1;
            }
        }
        count
    }

    pub fn flag_enclosed_entities(
        &mut self,
        world_rect: Rect,
        clear_flags: u8,
        set_flags: u8,
    ) -> usize {
        let norm = world_rect.normalize();
        let mut count = 0;
        for e in &mut self.entities {
            e.flags &= !clear_flags;
            if norm.contains_rect(&e.bounds) {
                e.flags |= set_flags;
                count += 1;
            }
        }
        count
    }

    pub fn find_entities_at_point(&self, pt: Vec2d) -> Vec<usize> {
        let mut out = Vec::new();
        for (i, e) in self.entities.iter().enumerate() {
            if self.point_in_entity(e, pt) {
                out.push(i);
            }
        }
        out
    }

    pub fn select_hovered_entities(&mut self) {
        for e in &mut self.entities {
            if (e.flags & entity_flags::HOVERED) != 0 {
                e.flags = (e.flags & !entity_flags::HOVERED) | entity_flags::SELECTED;
            }
        }
    }
}

impl GerberDraw for LayerGeometry {
    fn draw_analytic_circle(
        &mut self,
        center: Vec2d,
        radius: f64,
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> Option<GerberResult> {
        if !center.x.is_finite() || !center.y.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return Some(Ok(()));
        }
        let prim = SdfPrimitive {
            p0: [center.x as f32, center.y as f32],
            param0: radius as f32,
            entity_id: net.entity_id as u32,
            prim_type: SDF_CIRCLE,
            is_clear: u32::from(polarity == GerberPolarity::Clear),
            ..Default::default()
        };
        let b = Rect::new(
            center.x - radius,
            center.y - radius,
            center.x + radius,
            center.y + radius,
        );
        self.append_sdf_primitive(prim, b, net);
        Some(Ok(()))
    }

    fn draw_analytic_capsule(
        &mut self,
        p0: Vec2d,
        p1: Vec2d,
        radius: f64,
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> Option<GerberResult> {
        if !p0.x.is_finite()
            || !p0.y.is_finite()
            || !p1.x.is_finite()
            || !p1.y.is_finite()
            || !radius.is_finite()
            || radius <= 0.0
        {
            return Some(Ok(()));
        }
        if p0.subtract(p1).length_squared() < 1e-18 {
            return self.draw_analytic_circle(p0, radius, polarity, net);
        }
        let prim = SdfPrimitive {
            p0: [p0.x as f32, p0.y as f32],
            p1: [p1.x as f32, p1.y as f32],
            param0: radius as f32,
            entity_id: net.entity_id as u32,
            prim_type: SDF_CAPSULE,
            is_clear: u32::from(polarity == GerberPolarity::Clear),
            ..Default::default()
        };
        let b = Rect::new(
            p0.x.min(p1.x) - radius,
            p0.y.min(p1.y) - radius,
            p0.x.max(p1.x) + radius,
            p0.y.max(p1.y) + radius,
        );
        self.append_sdf_primitive(prim, b, net);
        Some(Ok(()))
    }

    fn draw_analytic_arc(
        &mut self,
        center: Vec2d,
        radius: f64,
        start_degrees: f64,
        end_degrees: f64,
        half_width: f64,
        polarity: GerberPolarity,
        net: &GerberNet,
    ) -> Option<GerberResult> {
        if !center.x.is_finite()
            || !center.y.is_finite()
            || !radius.is_finite()
            || !half_width.is_finite()
            || !start_degrees.is_finite()
            || !end_degrees.is_finite()
            || radius < 0.0
            || half_width <= 0.0
        {
            return Some(Ok(()));
        }

        let span = (end_degrees - start_degrees).abs();
        if span <= 1e-7 {
            let sr = deg_to_rad(start_degrees);
            let pt = Vec2d::new(center.x + sr.cos() * radius, center.y + sr.sin() * radius);
            return self.draw_analytic_circle(pt, half_width, polarity, net);
        }

        if span >= 360.0 - 1e-5 {
            let outer_r = radius + half_width;
            let inner_r = radius - half_width;
            if inner_r <= 0.0 {
                return self.draw_analytic_circle(center, outer_r, polarity, net);
            }
            let prim = SdfPrimitive {
                p0: [center.x as f32, center.y as f32],
                param0: outer_r as f32,
                param1: inner_r as f32,
                entity_id: net.entity_id as u32,
                prim_type: SDF_RING,
                is_clear: u32::from(polarity == GerberPolarity::Clear),
                ..Default::default()
            };
            let b = Rect::new(
                center.x - outer_r,
                center.y - outer_r,
                center.x + outer_r,
                center.y + outer_r,
            );
            self.append_sdf_primitive(prim, b, net);
            return Some(Ok(()));
        }

        let mid_rad = deg_to_rad(0.5 * (start_degrees + end_degrees));
        let half_rad = deg_to_rad(0.5 * span);
        let prim = SdfPrimitive {
            p0: [center.x as f32, center.y as f32],
            p1: [mid_rad.cos() as f32, mid_rad.sin() as f32],
            param0: radius as f32,
            param1: half_width as f32,
            param2: half_rad.cos() as f32,
            param3: half_rad.sin() as f32,
            entity_id: net.entity_id as u32,
            prim_type: SDF_ARC_STROKE,
            is_clear: u32::from(polarity == GerberPolarity::Clear),
            ..Default::default()
        };
        let mut b = get_arc_extents(center, radius, start_degrees, end_degrees);
        b.min_pos.x -= half_width;
        b.min_pos.y -= half_width;
        b.max_pos.x += half_width;
        b.max_pos.y += half_width;
        self.append_sdf_primitive(prim, b, net);
        Some(Ok(()))
    }

    fn fill_elements(
        &mut self,
        elements: &[GerberDrawElement],
        polarity: GerberPolarity,
        gnet: &GerberNet,
    ) -> GerberResult {
        if elements.is_empty() {
            return Ok(());
        }

        if elements.len() == 1
            && let GerberDrawElement::Arc {
                center,
                start_degrees,
                end_degrees,
                radius,
            } = elements[0]
            && (end_degrees - start_degrees).abs() >= 360.0 - 1e-5
        {
            let _ = self.draw_analytic_circle(center, radius.abs(), polarity, gnet);
            return Ok(());
        }

        let mut segs: Vec<ContourSegment> = Vec::with_capacity(elements.len() + 4);
        let mut has_any_arc = false;

        let connect_to_prev = |segs: &mut Vec<ContourSegment>, start_pt: &mut Vec2d| {
            if let Some(last) = segs.last() {
                let gap_sq = start_pt.subtract(last.p1).length_squared();
                if gap_sq < 1e-4 {
                    *start_pt = last.p1;
                } else {
                    segs.push(ContourSegment {
                        p0: last.p1,
                        p1: *start_pt,
                        ..Default::default()
                    });
                }
            }
        };

        for &el in elements {
            match el {
                GerberDrawElement::Line { start, end } => {
                    let mut a = start;
                    connect_to_prev(&mut segs, &mut a);
                    if a.subtract(end).length_squared() > 1e-18 {
                        segs.push(ContourSegment {
                            p0: a,
                            p1: end,
                            ..Default::default()
                        });
                    }
                }
                GerberDrawElement::Arc {
                    center,
                    start_degrees,
                    end_degrees,
                    radius,
                } => {
                    let r = radius.abs();
                    let span = (end_degrees - start_degrees).abs();
                    if r <= 0.0 || span <= 1e-7 {
                        continue;
                    }
                    let sub_count = ((span / 90.0).ceil() as usize).max(1);
                    let start_r = deg_to_rad(start_degrees);
                    let end_r = deg_to_rad(end_degrees);
                    let mut prev_pt =
                        Vec2d::new(center.x + start_r.cos() * r, center.y + start_r.sin() * r);
                    connect_to_prev(&mut segs, &mut prev_pt);
                    for k in 0..sub_count {
                        let a0 = start_r + (end_r - start_r) * (k as f64 / sub_count as f64);
                        let a1 = start_r + (end_r - start_r) * ((k + 1) as f64 / sub_count as f64);
                        let next_pt =
                            Vec2d::new(center.x + a1.cos() * r, center.y + a1.sin() * r);
                        segs.push(ContourSegment {
                            p0: prev_pt,
                            p1: next_pt,
                            center,
                            radius: r,
                            start_rad: a0,
                            end_rad: a1,
                            is_arc: true,
                        });
                        prev_pt = next_pt;
                        has_any_arc = true;
                    }
                }
            }
        }

        if segs.is_empty() {
            return Ok(());
        }

        let first_p0 = segs[0].p0;
        let last_p1 = segs.last().unwrap().p1;
        if last_p1.subtract(first_p0).length_squared() < 1e-4 {
            segs.last_mut().unwrap().p1 = first_p0;
        } else {
            segs.push(ContourSegment {
                p0: last_p1,
                p1: first_p0,
                ..Default::default()
            });
        }

        if !has_any_arc && segs.len() < 3 {
            return Ok(());
        }

        // Compute exact signed area & enforce CCW orientation
        let mut area2 = 0.0;
        for s in &segs {
            area2 += s.p0.x * s.p1.y - s.p1.x * s.p0.y;
            if s.is_arc {
                let dtheta = s.end_rad - s.start_rad;
                area2 += s.radius * s.radius * (dtheta - dtheta.sin());
            }
        }
        if area2.abs() < 1e-18 {
            return Ok(());
        }
        if area2 < 0.0 {
            segs.reverse();
            for s in &mut segs {
                std::mem::swap(&mut s.p0, &mut s.p1);
                std::mem::swap(&mut s.start_rad, &mut s.end_rad);
            }
        }

        let mut contour_bounds = Rect::INVERTED_SENTINEL;
        for s in &segs {
            contour_bounds.expand_to_contain(s.p0);
            contour_bounds.expand_to_contain(s.p1);
            if s.is_arc {
                let ab = get_arc_extents(
                    s.center,
                    s.radius,
                    rad_to_deg(s.start_rad),
                    rad_to_deg(s.end_rad),
                );
                contour_bounds.expand_to_contain(ab.min_pos);
                contour_bounds.expand_to_contain(ab.max_pos);
            }
        }

        let is_clear = polarity == GerberPolarity::Clear;
        let ent_idx = self.ensure_entity(gnet, is_clear);
        let entity_id = gnet.entity_id as u32;

        let seg_first = self.pick_segments.len() as u32;
        self.pick_segments.extend_from_slice(&segs);
        let contour_idx = self.pick_contours.len() as u32;
        self.pick_contours.push(PickContour {
            seg_first,
            seg_count: segs.len() as u32,
            bounds: contour_bounds,
        });
        self.pick_items.push(PickItem {
            index: contour_idx,
            kind: PickItemKind::Contour,
            is_clear,
        });
        {
            let e = &mut self.entities[ent_idx];
            e.num_contours += 1;
            e.bounds.expand_to_contain(contour_bounds.min_pos);
            e.bounds.expand_to_contain(contour_bounds.max_pos);
            e.pick_count += 1;
        }

        // Cancel opposite zero-width bridge edge pairs used for hole cuts
        let mut skip_outline = vec![false; segs.len()];
        let mut straights: Vec<(usize, f64)> = segs
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_arc)
            .map(|(i, s)| (i, 0.5 * (s.p0.x + s.p1.x)))
            .collect();
        if straights.len() >= 2 {
            straights.sort_by(|a, b| a.1.total_cmp(&b.1));
            const BRIDGE_EPS: f64 = 1e-6;
            for a in 0..straights.len() {
                let ia = straights[a].0;
                if skip_outline[ia] {
                    continue;
                }
                let sa = segs[ia];
                for &(ib, mid_x_b) in &straights[(a + 1)..] {
                    if mid_x_b - straights[a].1 > BRIDGE_EPS {
                        break;
                    }
                    if skip_outline[ib] {
                        continue;
                    }
                    let sb = segs[ib];
                    if (sa.p0.x - sb.p1.x).abs() <= BRIDGE_EPS
                        && (sa.p0.y - sb.p1.y).abs() <= BRIDGE_EPS
                        && (sa.p1.x - sb.p0.x).abs() <= BRIDGE_EPS
                        && (sa.p1.y - sb.p0.y).abs() <= BRIDGE_EPS
                    {
                        skip_outline[ia] = true;
                        skip_outline[ib] = true;
                        break;
                    }
                }
            }
        }

        for (i, s) in segs.iter().enumerate() {
            if skip_outline[i] {
                continue;
            }
            if !s.is_arc {
                let v0 = self.outline_vertices.len() as u32;
                self.outline_vertices.push(Vec2f::from_vec2d(s.p0));
                self.outline_vertices.push(Vec2f::from_vec2d(s.p1));
                self.outline_lines.push(LineInstance {
                    start_index: v0,
                    end_index: v0 + 1,
                    entity_id,
                    _pad: 0,
                });
            } else {
                let sweep = (s.end_rad - s.start_rad).abs();
                if sweep > 1e-9 && s.radius > 0.0 {
                    let mid_rad = 0.5 * (s.start_rad + s.end_rad);
                    let half_rad = 0.5 * sweep;
                    self.outline_arcs.push(SdfPrimitive {
                        p0: [s.center.x as f32, s.center.y as f32],
                        p1: [mid_rad.cos() as f32, mid_rad.sin() as f32],
                        param0: s.radius as f32,
                        param1: 0.0,
                        param2: half_rad.cos() as f32,
                        param3: half_rad.sin() as f32,
                        entity_id,
                        prim_type: SDF_ARC_STROKE,
                        is_clear: u32::from(is_clear),
                        _pad: 0,
                    });
                }
            }
        }

        // Fast-path simple convex straight-line polygons -> direct triangles
        if !has_any_arc && segs.len() >= 3 && segs.len() <= 16 {
            let mut is_convex = true;
            for i in 0..segs.len() {
                let a = segs[i].p0;
                let b = segs[i].p1;
                let c = segs[(i + 1) % segs.len()].p1;
                let cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
                if cross < -1e-12 {
                    is_convex = false;
                    break;
                }
            }
            if is_convex {
                let base_v = self.fill_vertices.len() as u32;
                for s in &segs {
                    self.fill_vertices.push(VertexEntity {
                        x: s.p0.x as f32,
                        y: s.p0.y as f32,
                        entity_id,
                    });
                }
                let first_idx = self.fill_indices.len() as u32;
                let mut added_indices = 0u32;
                for i in 1..(segs.len() - 1) {
                    self.fill_indices.push(base_v);
                    self.fill_indices.push(base_v + i as u32);
                    self.fill_indices.push(base_v + (i + 1) as u32);
                    added_indices += 3;
                }
                if let Some(last) = self.batches.last_mut()
                    && last.kind == DrawBatchKind::DirectTris
                    && last.is_clear == is_clear
                    && last.first + last.count == first_idx
                {
                    last.count += added_indices;
                } else {
                    self.batches.push(DrawBatch {
                        kind: DrawBatchKind::DirectTris,
                        is_clear,
                        contour_count: 0,
                        first: first_idx,
                        count: added_indices,
                        arc_first: 0,
                        arc_count: 0,
                        cover_first: 0,
                        cover_count: 0,
                    });
                }
                return Ok(());
            }
        }

        // General/curved contour -> Exact GPU Stencil-Then-Cover
        self.has_stencil_regions = true;

        let chord_first = self.stencil_chord_verts.len() as u32;
        if segs.len() >= 3 {
            let ax = segs[0].p0.x as f32;
            let ay = segs[0].p0.y as f32;
            for seg in &segs[1..(segs.len() - 1)] {
                self.stencil_chord_verts.push(VertexEntity {
                    x: ax,
                    y: ay,
                    entity_id,
                });
                self.stencil_chord_verts.push(VertexEntity {
                    x: seg.p0.x as f32,
                    y: seg.p0.y as f32,
                    entity_id,
                });
                self.stencil_chord_verts.push(VertexEntity {
                    x: seg.p1.x as f32,
                    y: seg.p1.y as f32,
                    entity_id,
                });
            }
        }
        let chord_count = self.stencil_chord_verts.len() as u32 - chord_first;

        let arc_first = self.stencil_arc_verts.len() as u32;
        for s in &segs {
            if !s.is_arc || s.radius <= 0.0 {
                continue;
            }
            let sweep = s.end_rad - s.start_rad;
            if sweep.abs() <= 1e-9 {
                continue;
            }
            let mid_rad = 0.5 * (s.start_rad + s.end_rad);
            let half_sweep = 0.5 * sweep.abs();
            let inv_cos = 1.0 / half_sweep.cos();
            let tx = s.center.x + mid_rad.cos() * (s.radius * inv_cos);
            let ty = s.center.y + mid_rad.sin() * (s.radius * inv_cos);
            let u0 = (s.p0.x - s.center.x) / s.radius;
            let v0 = (s.p0.y - s.center.y) / s.radius;
            let ut = mid_rad.cos() * inv_cos;
            let vt = mid_rad.sin() * inv_cos;
            let u1 = (s.p1.x - s.center.x) / s.radius;
            let v1 = (s.p1.y - s.center.y) / s.radius;

            self.stencil_arc_verts.push(VertexArcLens {
                x: s.p0.x as f32,
                y: s.p0.y as f32,
                u: u0 as f32,
                v: v0 as f32,
                entity_id,
            });
            self.stencil_arc_verts.push(VertexArcLens {
                x: tx as f32,
                y: ty as f32,
                u: ut as f32,
                v: vt as f32,
                entity_id,
            });
            self.stencil_arc_verts.push(VertexArcLens {
                x: s.p1.x as f32,
                y: s.p1.y as f32,
                u: u1 as f32,
                v: v1 as f32,
                entity_id,
            });
        }
        let arc_count = self.stencil_arc_verts.len() as u32 - arc_first;

        let cover_first = self.stencil_cover_verts.len() as u32;
        let pad = 0.001_f32;
        let x0 = contour_bounds.min_pos.x as f32 - pad;
        let y0 = contour_bounds.min_pos.y as f32 - pad;
        let x1 = contour_bounds.max_pos.x as f32 + pad;
        let y1 = contour_bounds.max_pos.y as f32 + pad;
        self.stencil_cover_verts.extend_from_slice(&[
            VertexSolid { x: x0, y: y0 },
            VertexSolid { x: x1, y: y0 },
            VertexSolid { x: x1, y: y1 },
            VertexSolid { x: x0, y: y0 },
            VertexSolid { x: x1, y: y1 },
            VertexSolid { x: x0, y: y1 },
        ]);
        let cover_count = 6u32;

        if let Some(last) = self.batches.last_mut()
            && last.kind == DrawBatchKind::StencilRegion
            && last.is_clear == is_clear
            && last.contour_count < MAX_CONTOURS_PER_STENCIL_BATCH
            && last.first + last.count == chord_first
            && last.arc_first + last.arc_count == arc_first
            && last.cover_first + last.cover_count == cover_first
        {
            last.count += chord_count;
            last.arc_count += arc_count;
            last.cover_count += cover_count;
            last.contour_count += 1;
        } else {
            self.batches.push(DrawBatch {
                kind: DrawBatchKind::StencilRegion,
                is_clear,
                contour_count: 1,
                first: chord_first,
                count: chord_count,
                arc_first,
                arc_count,
                cover_first,
                cover_count,
            });
        }

        Ok(())
    }
}
