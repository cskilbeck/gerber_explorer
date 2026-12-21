struct VsUniforms {
    transform: mat4x4<f32>,
    draw_flags: u32,
    red_flags: u32,
    green_flags: u32,
    blue_flags: u32,
    value: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: VsUniforms;
@group(1) @binding(0) var<storage, read> flags_buffer: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) entity_flags: u32,
};

@vertex
fn vs_main(@location(0) position: vec2<f32>, @location(1) entity_id: u32) -> VsOut {
    var out: VsOut;
    let flags = flags_buffer[entity_id];
    out.entity_flags = flags;
    if ((flags & u.draw_flags) != 0u) {
        out.pos = u.transform * vec4<f32>(position, 0.0, 1.0);
    } else {
        out.pos = vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if (in.entity_flags == 0u) {
        discard;
    }
    let r = select(0.0, 1.0, (in.entity_flags & u.red_flags) != 0u);
    let g = select(0.0, 1.0, (in.entity_flags & u.green_flags) != 0u);
    let b = select(0.0, 1.0, (in.entity_flags & u.blue_flags) != 0u);
    return vec4<f32>(r * u.value.r, g * u.value.g, b * u.value.b, u.value.a);
}
