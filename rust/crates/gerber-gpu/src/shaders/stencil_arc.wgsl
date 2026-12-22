struct Uniforms {
    transform: mat4x4<f32>,
    draw_flags: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var<storage, read> flags_buffer: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(perspective, sample) v_uv: vec2<f32>,
};

@vertex
fn vs_main(
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) entity_id: u32,
) -> VsOut {
    var out: VsOut;
    out.v_uv = uv;
    if (u.draw_flags != 0u && (flags_buffer[entity_id] & u.draw_flags) == 0u) {
        out.pos = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    } else {
        out.pos = u.transform * vec4<f32>(position, 0.0, 1.0);
    }
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (dot(in.v_uv, in.v_uv) > 1.0) {
        discard;
    }
    return vec4<f32>(0.0, 0.0, 0.0, 0.0);
}
