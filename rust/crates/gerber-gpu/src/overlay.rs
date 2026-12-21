use gerber_geom::VertexColor;
use gerber_lib::{Rect, Vec2d};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayPrimitive {
    Triangles,
    Lines,
}

#[derive(Clone, Copy, Debug)]
pub struct OverlayEntry {
    pub primitive: OverlayPrimitive,
    pub offset: u32,
    pub count: u32,
}

#[derive(Clone, Debug, Default)]
pub struct OverlayDrawList {
    pub verts: Vec<VertexColor>,
    pub entries: Vec<OverlayEntry>,
}

impl OverlayDrawList {
    pub const MAX_VERTS: usize = 8192;

    pub fn reset(&mut self) {
        self.verts.clear();
        self.entries.clear();
    }

    fn ensure_entry(&mut self, primitive: OverlayPrimitive) {
        if self.entries.last().is_none_or(|e| e.primitive != primitive) {
            self.entries.push(OverlayEntry {
                primitive,
                offset: self.verts.len() as u32,
                count: 0,
            });
        }
    }

    fn push_vert(&mut self, pos: Vec2d, color: u32) {
        if self.verts.len() >= Self::MAX_VERTS {
            return;
        }
        self.verts.push(VertexColor {
            x: pos.x as f32,
            y: pos.y as f32,
            color,
        });
        if let Some(last) = self.entries.last_mut() {
            last.count += 1;
        }
    }

    pub fn add_line(&mut self, start: Vec2d, end: Vec2d, color: u32) {
        if self.verts.len() + 2 > Self::MAX_VERTS {
            return;
        }
        self.ensure_entry(OverlayPrimitive::Lines);
        self.push_vert(start, color);
        self.push_vert(end, color);
    }

    pub fn add_outline_rect(&mut self, r: Rect, color: u32) {
        let bl = r.min_pos;
        let tr = r.max_pos;
        let br = Vec2d::new(tr.x, bl.y);
        let tl = Vec2d::new(bl.x, tr.y);
        self.add_line(bl, br, color);
        self.add_line(br, tr, color);
        self.add_line(tr, tl, color);
        self.add_line(tl, bl, color);
    }

    pub fn add_rect(&mut self, r: Rect, color: u32) {
        if self.verts.len() + 6 > Self::MAX_VERTS {
            return;
        }
        let bl = r.min_pos;
        let tr = r.max_pos;
        let br = Vec2d::new(tr.x, bl.y);
        let tl = Vec2d::new(bl.x, tr.y);
        self.ensure_entry(OverlayPrimitive::Triangles);
        self.push_vert(bl, color);
        self.push_vert(br, color);
        self.push_vert(tr, color);
        self.push_vert(bl, color);
        self.push_vert(tr, color);
        self.push_vert(tl, color);
    }
}
