//! Compact, zero-unsafe little-endian binary wire codec for transferring `PcbMeshData` and
//! `PcbModelData` between a Web Worker and the main thread via transferable `ArrayBuffer`s.

use bytemuck::{cast_slice, pod_read_unaligned};
use gerber_lib::{Rect, Vec2d};

use crate::pcb_mesh::{PcbMeshData, PcbVertex};
use crate::pcb_model::{ModelMeshBucket, PcbModelData};

struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn rect(&mut self, r: Rect) {
        self.f64(r.min_pos.x);
        self.f64(r.min_pos.y);
        self.f64(r.max_pos.x);
        self.f64(r.max_pos.y);
    }

    fn verts(&mut self, vs: &[PcbVertex]) {
        self.u32(vs.len() as u32);
        self.buf.extend_from_slice(cast_slice(vs));
    }

    fn indices(&mut self, inds: &[u32]) {
        self.u32(inds.len() as u32);
        self.buf.extend_from_slice(cast_slice(inds));
    }

    fn bucket(&mut self, b: &ModelMeshBucket) {
        self.verts(&b.vertices);
        self.indices(&b.indices);
    }

    fn mesh(&mut self, m: &PcbMeshData) {
        self.rect(m.board_rect);
        self.f32(m.thickness_mm);
        self.u32(m.drill_count as u32);
        self.verts(&m.vertices);
        self.indices(&m.indices);
        self.verts(&m.cap_vertices);
        self.indices(&m.cap_indices);
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        if end > self.data.len() {
            return None;
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Some(s)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn rect(&mut self) -> Option<Rect> {
        let min_x = self.f64()?;
        let min_y = self.f64()?;
        let max_x = self.f64()?;
        let max_y = self.f64()?;
        Some(Rect {
            min_pos: Vec2d::new(min_x, min_y),
            max_pos: Vec2d::new(max_x, max_y),
        })
    }

    fn verts(&mut self) -> Option<Vec<PcbVertex>> {
        let count = self.u32()? as usize;
        let stride = std::mem::size_of::<PcbVertex>();
        let bytes = self.take(count.checked_mul(stride)?)?;
        let mut out = Vec::with_capacity(count);
        for chunk in bytes.chunks_exact(stride) {
            out.push(pod_read_unaligned::<PcbVertex>(chunk));
        }
        Some(out)
    }

    fn indices(&mut self) -> Option<Vec<u32>> {
        let count = self.u32()? as usize;
        let bytes = self.take(count.checked_mul(4)?)?;
        let mut out = Vec::with_capacity(count);
        for &chunk in bytes.as_chunks::<4>().0 {
            out.push(u32::from_le_bytes(chunk));
        }
        Some(out)
    }

    fn bucket(&mut self) -> Option<ModelMeshBucket> {
        let vertices = self.verts()?;
        let indices = self.indices()?;
        Some(ModelMeshBucket { vertices, indices })
    }

    fn mesh(&mut self) -> Option<PcbMeshData> {
        let board_rect = self.rect()?;
        let thickness_mm = self.f32()?;
        let drill_count = self.u32()? as usize;
        let vertices = self.verts()?;
        let indices = self.indices()?;
        let cap_vertices = self.verts()?;
        let cap_indices = self.indices()?;
        Some(PcbMeshData {
            board_rect,
            thickness_mm,
            vertices,
            indices,
            cap_vertices,
            cap_indices,
            drill_count,
        })
    }
}

pub fn encode_pcb_mesh(mesh: &PcbMeshData) -> Vec<u8> {
    let est = 64
        + (mesh.vertices.len() + mesh.cap_vertices.len()) * std::mem::size_of::<PcbVertex>()
        + (mesh.indices.len() + mesh.cap_indices.len()) * 4;
    let mut w = Writer::new(est);
    w.mesh(mesh);
    w.buf
}

pub fn decode_pcb_mesh(bytes: &[u8]) -> Option<PcbMeshData> {
    Reader::new(bytes).mesh()
}

pub fn encode_pcb_model(model: &PcbModelData) -> Vec<u8> {
    let mut w = Writer::new(1024);
    w.rect(model.board_rect);
    w.f32(model.thickness_mm);
    w.u32(model.drill_count as u32);
    if let Some(roi) = model.roi_centered {
        w.u32(1);
        for c in roi {
            w.f32(c);
        }
    } else {
        w.u32(0);
    }
    w.mesh(&model.substrate);
    w.bucket(&model.top_copper);
    w.bucket(&model.bottom_copper);
    w.bucket(&model.top_pads);
    w.bucket(&model.bottom_pads);
    w.bucket(&model.top_mask);
    w.bucket(&model.bottom_mask);
    w.bucket(&model.top_silk);
    w.bucket(&model.bottom_silk);
    w.bucket(&model.top_paste);
    w.bucket(&model.bottom_paste);
    w.u32(model.inner_copper.len() as u32);
    for b in &model.inner_copper {
        w.bucket(b);
    }
    w.buf
}

pub fn decode_pcb_model(bytes: &[u8]) -> Option<PcbModelData> {
    let mut r = Reader::new(bytes);
    let board_rect = r.rect()?;
    let thickness_mm = r.f32()?;
    let drill_count = r.u32()? as usize;
    let has_roi = r.u32()? != 0;
    let roi_centered = if has_roi {
        Some([r.f32()?, r.f32()?, r.f32()?, r.f32()?])
    } else {
        None
    };
    let substrate = r.mesh()?;
    let top_copper = r.bucket()?;
    let bottom_copper = r.bucket()?;
    let top_pads = r.bucket()?;
    let bottom_pads = r.bucket()?;
    let top_mask = r.bucket()?;
    let bottom_mask = r.bucket()?;
    let top_silk = r.bucket()?;
    let bottom_silk = r.bucket()?;
    let top_paste = r.bucket()?;
    let bottom_paste = r.bucket()?;
    let inner_len = r.u32()? as usize;
    let mut inner_copper = Vec::with_capacity(inner_len);
    for _ in 0..inner_len {
        inner_copper.push(r.bucket()?);
    }
    Some(PcbModelData {
        board_rect,
        thickness_mm,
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcb_mesh_and_model_wire_roundtrip() {
        let v = PcbVertex {
            pos: [1.5, -2.25, 0.8],
            normal: [0.0, 0.0, 1.0],
            uv: [0.25, 0.75],
            kind: 3,
            _pad: 0,
        };
        let mesh = PcbMeshData {
            board_rect: Rect::new(0.0, 0.0, 40.0, 30.0),
            thickness_mm: 1.6,
            vertices: vec![v, v, v],
            indices: vec![0, 1, 2],
            cap_vertices: vec![v],
            cap_indices: vec![0, 0, 0],
            drill_count: 12,
        };
        let mb = encode_pcb_mesh(&mesh);
        let mesh2 = decode_pcb_mesh(&mb).expect("decode mesh");
        assert_eq!(mesh2.drill_count, 12);
        assert_eq!(mesh2.vertices.len(), 3);
        assert_eq!(mesh2.indices, vec![0, 1, 2]);
        assert!((mesh2.vertices[0].pos[0] - 1.5).abs() < 1e-6);

        let model = PcbModelData {
            board_rect: mesh.board_rect,
            thickness_mm: 1.6,
            drill_count: 12,
            roi_centered: Some([-5.0, -4.0, 5.0, 4.0]),
            substrate: mesh,
            top_copper: ModelMeshBucket {
                vertices: vec![v],
                indices: vec![0, 0, 0],
            },
            inner_copper: vec![ModelMeshBucket {
                vertices: vec![v],
                indices: vec![0, 0, 0],
            }],
            ..Default::default()
        };
        let modb = encode_pcb_model(&model);
        let model2 = decode_pcb_model(&modb).expect("decode model");
        assert_eq!(model2.roi_centered, Some([-5.0, -4.0, 5.0, 4.0]));
        assert_eq!(model2.top_copper.indices.len(), 3);
        assert_eq!(model2.inner_copper.len(), 1);
    }
}
