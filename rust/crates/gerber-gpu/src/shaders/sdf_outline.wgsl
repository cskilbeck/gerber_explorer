struct Uniforms {
    transform: mat4x4<f32>,
    ppwu: f32,
    thickness_px: f32,
    first_instance: u32,
    wireframe_mode: u32,
    red_flag: u32,
    green_flag: u32,
    blue_flag: u32,
    _pad0: u32,
};

struct SdfPrimitive {
    p0: vec2<f32>,
    p1: vec2<f32>,
    param0: f32,
    param1: f32,
    param2: f32,
    param3: f32,
    entity_id: u32,
    prim_type: u32,
    is_clear: u32,
    _pad: u32,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(1) @binding(0) var<storage, read> prim_buffer: array<SdfPrimitive>;
@group(1) @binding(1) var<storage, read> flags_buffer: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) v_world: vec2<f32>,
    @location(1) @interpolate(flat) v_p01: vec4<f32>,
    @location(2) @interpolate(flat) v_params: vec4<f32>,
    @location(3) @interpolate(flat) v_type: u32,
    @location(4) @interpolate(flat) v_color: vec4<f32>,
    @location(5) @interpolate(flat) v_ppwu_ht: vec2<f32>,
};

@vertex
fn vs_main(@location(0) position: vec2<f32>, @builtin(instance_index) instance_id: u32) -> VsOut {
    var out: VsOut;
    out.v_world = vec2<f32>(0.0);
    out.v_p01 = vec4<f32>(0.0);
    out.v_params = vec4<f32>(0.0);
    out.v_type = 0u;
    out.v_color = vec4<f32>(0.0);
    out.v_ppwu_ht = vec2<f32>(u.ppwu, u.thickness_px * 0.5);

    let inst = prim_buffer[u.first_instance + instance_id];

    if (u.wireframe_mode != 0u) {
        out.v_color = vec4<f32>(1.0, 0.0, 0.0, 1.0);
    } else {
        let flags = flags_buffer[inst.entity_id];
        if ((flags & (u.red_flag | u.green_flag | u.blue_flag)) == 0u) {
            out.pos = vec4<f32>(0.0, 0.0, 0.0, 0.0);
            return out;
        }
        out.v_color = vec4<f32>(
            select(0.0, 1.0, (flags & u.red_flag) != 0u),
            select(0.0, 1.0, (flags & u.green_flag) != 0u),
            select(0.0, 1.0, (flags & u.blue_flag) != 0u),
            1.0
        );
    }

    let safe_ppwu = max(u.ppwu, 1e-6);
    let world_pad = (u.thickness_px * 0.5 + 2.0) / safe_ppwu;

    var world_pos = vec2<f32>(0.0);
    if (inst.prim_type == 0u || inst.prim_type == 3u) {
        let r = inst.param0 + world_pad;
        world_pos = inst.p0 + position * (2.0 * r);
    } else if (inst.prim_type == 1u) {
        let d = inst.p1 - inst.p0;
        let len = length(d);
        let axis = select(vec2<f32>(1.0, 0.0), d / len, len > 1e-7);
        let perp = vec2<f32>(-axis.y, axis.x);
        let r = inst.param0 + world_pad;
        let mid = (inst.p0 + inst.p1) * 0.5;
        world_pos = mid + axis * (position.x * (len + 2.0 * r)) + perp * (position.y * (2.0 * r));
    } else {
        let m = inst.p1;
        let t = vec2<f32>(-m.y, m.x);
        let R = inst.param0;
        let hw = inst.param1 + world_pad;
        let cos_half = inst.param2;
        let sin_half = inst.param3;
        let min_x = R * cos_half - hw;
        let max_x = R + hw;
        let half_y = select(R * sin_half, R, cos_half < 0.0) + hw;
        let mid_x = 0.5 * (min_x + max_x);
        let size_x = max_x - min_x;
        let local_pt = vec2<f32>(mid_x + position.x * size_x, position.y * (2.0 * half_y));
        world_pos = inst.p0 + m * local_pt.x + t * local_pt.y;
    }

    out.pos = u.transform * vec4<f32>(world_pos, 0.0, 1.0);
    out.v_world = world_pos;
    out.v_p01 = vec4<f32>(inst.p0, inst.p1);
    out.v_params = vec4<f32>(inst.param0, inst.param1, inst.param2, inst.param3);
    out.v_type = inst.prim_type;
    return out;
}

fn eval_sdf(p: vec2<f32>, p01: vec4<f32>, params: vec4<f32>, prim_type: u32) -> f32 {
    if (prim_type == 0u) {
        return length(p - p01.xy) - params.x;
    } else if (prim_type == 1u) {
        let pa = p - p01.xy;
        let ba = p01.zw - p01.xy;
        let denom = dot(ba, ba);
        let h = select(0.0, clamp(dot(pa, ba) / denom, 0.0, 1.0), denom > 0.0);
        return length(pa - ba * h) - params.x;
    } else if (prim_type == 2u) {
        let rel = p - p01.xy;
        let m = p01.zw;
        let t = vec2<f32>(-m.y, m.x);
        let q = vec2<f32>(dot(rel, m), abs(dot(rel, t)));
        let R = params.x;
        let sc = params.zw;
        let d = select(length(q - R * sc), abs(length(q) - R), q.x * sc.y > q.y * sc.x);
        return d - params.y;
    } else {
        let dist = length(p - p01.xy);
        return max(dist - params.x, params.y - dist);
    }
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sd = eval_sdf(in.v_world, in.v_p01, in.v_params, in.v_type);
    let dist_px = abs(sd) * in.v_ppwu_ht.x;
    let half_thick = in.v_ppwu_ht.y;
    let alpha = 1.0 - smoothstep(half_thick - 1.0, half_thick + 1.0, dist_px);
    if (alpha <= 0.0) {
        discard;
    }
    return vec4<f32>(in.v_color.rgb * alpha, alpha);
}
