//! wgpu multi-pass Gerber renderer (analytic SDF, stencil-then-cover, selection, overlay, PBR 3D PCB).

pub mod overlay;
pub mod pcb3d;
pub mod pcb3d_model;
pub mod renderer;
pub mod resources;

pub use overlay::{OverlayDrawList, OverlayEntry, OverlayPrimitive};
pub use pcb3d::{BakeLayerRef, Frame3dRenderPlan};
pub use pcb3d_model::Frame3dModelPlan;
pub use renderer::{
    FrameRenderPlan, GerberGpuRenderer, GpuLayerId, LayerDrawCmd, LayerSyncEntry,
    SelectionDrawCmd, ViewportCallback, query_supported_msaa_counts,
};

/// Creates an `egui::PaintCallback` that renders the Gerber viewport into `rect`.
pub fn viewport_paint_callback(
    rect: egui::Rect,
    plan: FrameRenderPlan,
    surface_format: wgpu::TextureFormat,
) -> egui::PaintCallback {
    egui_wgpu::Callback::new_paint_callback(
        rect,
        ViewportCallback {
            plan,
            surface_format,
        },
    )
}
