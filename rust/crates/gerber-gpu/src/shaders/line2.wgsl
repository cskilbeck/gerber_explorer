struct Uniforms {
    transform: mat4x4<f32>,
    viewport_size: vec2<f32>,
    thickness: f32,
    red_flag: u32,
    green_flag: u32,
    blue_flag: u32,
    _pad0: u32,
    _pad1: u32,
    red_color: vec4<f32>,
    green_color: vec4<f32>,
    blue_color: vec4<f32>,
};

struct LineInstance {
    start_index: u32,
    end_index: u32,
    entity_id: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var<storage, read> instance_buffer: array<LineInstance>;
@group(1) @binding(1) var<storage, read> vert_buffer: array<vec2<f32>>;
@group(1) @binding(2) var<storage, read> flags_buffer: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) v_local_pos: vec2<f32>,
    @location(1) v_length_px: f32,
    @location(2) @interpolate(flat) v_color: vec4<f32>,
};

@vertex
fn vs_main(@location(0) position: vec2<f32>, @builtin(instance_index) instance_id: u32) -> VsOut {
    var out: VsOut;
    out.v_color = vec4<f32>(0.0);
    out.v_local_pos = vec2<f32>(0.0);
    out.v_length_px = 0.0;

    let inst = instance_buffer[instance_id];
    let flags = flags_buffer[inst.entity_id];

    if ((flags & (u.red_flag | u.green_flag | u.blue_flag)) == 0u) {
        out.pos = vec4<f32>(0.0, 0.0, 0.0, 0.0);
        return out;
    }

    if ((flags & u.red_flag) != 0u) { out.v_color += vec4<f32>(1.0, 0.0, 0.0, 0.0); }
    if ((flags & u.green_flag) != 0u) { out.v_color += vec4<f32>(0.0, 1.0, 0.0, 0.0); }
    if ((flags & u.blue_flag) != 0u) { out.v_color += vec4<f32>(0.0, 0.0, 1.0, 0.0); }

    let posA = vert_buffer[inst.start_index];
    let posB = vert_buffer[inst.end_index];

    let clipA = u.transform * vec4<f32>(posA, 0.0, 1.0);
    let clipB = u.transform * vec4<f32>(posB, 0.0, 1.0);
    let screenA = (clipA.xy + 1.0) * 0.5 * u.viewport_size;
    let screenB = (clipB.xy + 1.0) * 0.5 * u.viewport_size;

    let dir = screenB - screenA;
    let len_px = length(dir);
    out.v_length_px = len_px;
    let unit_dir = select(vec2<f32>(1.0, 0.0), dir / len_px, len_px > 0.0);
    let unit_normal = vec2<f32>(-unit_dir.y, unit_dir.x);

    let quad_width_px = len_px + u.thickness + 2.0;
    let quad_height_px = u.thickness + 2.0;

    let screen_mid = (screenA + screenB) * 0.5;
    let screen_pos = screen_mid
        + unit_dir * (position.x * quad_width_px)
        + unit_normal * (position.y * quad_height_px);

    let normalized_pos = (screen_pos / u.viewport_size) * 2.0 - 1.0;
    out.pos = vec4<f32>(normalized_pos, 0.0, 1.0);
    out.v_local_pos = vec2<f32>(position.x * quad_width_px, position.y * quad_height_px);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let radius = u.thickness * 0.5;
    let half_len = in.v_length_px * 0.5;
    let t = clamp(in.v_length_px / max(u.thickness, 1e-4), 0.0, 1.0);
    let effective_radius = radius - (1.0 - t);

    let proj = clamp(in.v_local_pos.x, -half_len, half_len);
    let dist = length(in.v_local_pos - vec2<f32>(proj, 0.0));
    let alpha = 1.0 - smoothstep(effective_radius - 1.0, effective_radius + 1.0, dist);
    if (alpha <= 0.0) {
        discard;
    }

    let final_color = u.red_color.rgb * in.v_color.r
        + u.green_color.rgb * in.v_color.g
        + u.blue_color.rgb * in.v_color.b;
    return vec4<f32>(final_color * alpha, alpha);
}
