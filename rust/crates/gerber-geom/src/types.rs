use bytemuck::{Pod, Zeroable};
use gerber_lib::{GerberNet, Rect, Vec2d};

pub mod entity_flags {
    pub const NONE: u8 = 0;
    pub const CLEAR: u8 = 1 << 0;
    pub const FILL: u8 = 1 << 1;
    pub const HOVERED: u8 = 1 << 2;
    pub const SELECTED: u8 = 1 << 3;
    pub const ACTIVE: u8 = 1 << 4;
    pub const ALL_SELECT: u8 = HOVERED | SELECTED | ACTIVE;
}

pub const SDF_CIRCLE: u32 = 0;
pub const SDF_CAPSULE: u32 = 1;
pub const SDF_ARC_STROKE: u32 = 2;
pub const SDF_RING: u32 = 3;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct VertexSolid {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct VertexColor {
    pub x: f32,
    pub y: f32,
    pub color: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct VertexEntity {
    pub x: f32,
    pub y: f32,
    pub entity_id: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct VertexArcLens {
    pub x: f32,
    pub y: f32,
    pub u: f32,
    pub v: f32,
    pub entity_id: u32,
}

const _: () = assert!(std::mem::size_of::<VertexArcLens>() == 20);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct SdfPrimitive {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    pub param0: f32,
    pub param1: f32,
    pub param2: f32,
    pub param3: f32,
    pub entity_id: u32,
    pub prim_type: u32,
    pub is_clear: u32,
    pub _pad: u32,
}

const _: () = assert!(std::mem::size_of::<SdfPrimitive>() == 48);

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct LineInstance {
    pub start_index: u32,
    pub end_index: u32,
    pub entity_id: u32,
    pub _pad: u32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ContourSegment {
    pub p0: Vec2d,
    pub p1: Vec2d,
    pub center: Vec2d,
    pub radius: f64,
    pub start_rad: f64,
    pub end_rad: f64,
    pub is_arc: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PickContour {
    pub seg_first: u32,
    pub seg_count: u32,
    pub bounds: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickItemKind {
    Sdf,
    Contour,
}

#[derive(Clone, Copy, Debug)]
pub struct PickItem {
    pub index: u32,
    pub kind: PickItemKind,
    pub is_clear: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawBatchKind {
    DirectTris,
    SdfPrims,
    StencilRegion,
}

#[derive(Clone, Copy, Debug)]
pub struct DrawBatch {
    pub kind: DrawBatchKind,
    pub is_clear: bool,
    pub contour_count: u16,
    pub first: u32,
    pub count: u32,
    pub arc_first: u32,
    pub arc_count: u32,
    pub cover_first: u32,
    pub cover_count: u32,
}

#[derive(Clone, Debug)]
pub struct LayerEntity {
    pub net: GerberNet,
    pub pick_first: u32,
    pub pick_count: u32,
    pub num_contours: usize,
    pub flags: u8,
    pub bounds: Rect,
}

impl LayerEntity {
    #[inline]
    pub fn entity_id(&self) -> i32 {
        self.net.entity_id
    }
}

#[derive(Clone, Debug, Default)]
pub struct SolidShape {
    pub vertices: Vec<VertexSolid>,
    pub indices: Vec<u32>,
}

impl SolidShape {
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty() || self.vertices.is_empty()
    }
}
