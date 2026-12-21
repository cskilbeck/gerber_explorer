// Reverse-Z Physical 3D PCB Model shader (Altium-style extruded vector geometry).
// Renders FR-4 core + plated barrels, extruded copper traces, metallic pads, translucent
// cut-window soldermask sheets, silkscreen, paste bricks, and soft ground shadow.

const PI: f32 = 3.14159265359;

struct Model3dUniforms {
    view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
    camera_pos: vec4<f32>,
    albedo_alpha: vec4<f32>,     // rgb = material albedo, a = opacity
    finish_color: vec4<f32>,     // rgb = plated hole finish albedo, w = finish roughness
    mat_params: vec4<f32>,       // x = metallic, y = roughness, z = draw_mode (0=substrate, 1=layer, 2=shadow), w = unused
    board_params: vec4<f32>,     // x = board_w_mm, y = board_h_mm, z = side_tag (0=top, 1=bottom, 2=other), w = roi_mode (0=none, 1=base_outside, 2=lod_inside)
    highlight_box: vec4<f32>,    // xy = min_uv, zw = max_uv (active picked entity highlight, valid when z > x)
    roi_clip: vec4<f32>,         // xy = min_xy, zw = max_xy in centered world mm for seamless zoom LOD
};

@group(0) @binding(0)
var<uniform> u: Model3dUniforms;

struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) kind: u32,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) @interpolate(flat) kind: u32,
};

@vertex
fn vs_main(in: VsIn) -> VsOut {
    var out: VsOut;
    let wp = u.model * vec4<f32>(in.pos, 1.0);
    out.clip_pos = u.view_proj * wp;
    out.world_pos = wp.xyz;
    out.world_normal = normalize((u.model * vec4<f32>(in.normal, 0.0)).xyz);
    out.uv = in.uv;
    out.kind = in.kind;
    return out;
}

fn distribution_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = a * a;
    let denom = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / max(PI * denom * denom, 1e-5);
}

fn geometry_schlick_ggx(n_dot_v: f32, roughness: f32) -> f32 {
    let r = roughness + 1.0;
    let k = (r * r) / 8.0;
    return n_dot_v / max(n_dot_v * (1.0 - k) + k, 1e-5);
}

fn geometry_smith(n_dot_v: f32, n_dot_l: f32, roughness: f32) -> f32 {
    return geometry_schlick_ggx(n_dot_v, roughness) * geometry_schlick_ggx(n_dot_l, roughness);
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    let t = clamp(1.0 - cos_theta, 0.0, 1.0);
    let t2 = t * t;
    return f0 + (vec3<f32>(1.0) - f0) * (t2 * t2 * t);
}

fn sample_env(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let d = normalize(dir);
    let up = d.z * 0.5 + 0.5;
    let sky = mix(vec3<f32>(0.24, 0.25, 0.27), vec3<f32>(0.62, 0.64, 0.68), smoothstep(0.0, 1.0, up));
    let sb1 = smoothstep(0.74 - roughness * 0.30, 0.96, dot(d, normalize(vec3<f32>(0.42, 0.52, 0.74))));
    let sb2 = smoothstep(0.76 - roughness * 0.30, 0.96, dot(d, normalize(vec3<f32>(-0.62, -0.36, 0.69))));
    return sky
        + vec3<f32>(0.85, 0.84, 0.80) * sb1 * (1.0 - roughness * 0.6)
        + vec3<f32>(0.50, 0.56, 0.64) * sb2 * (1.0 - roughness * 0.6);
}

fn eval_light(
    n: vec3<f32>,
    v: vec3<f32>,
    l: vec3<f32>,
    radiance: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
) -> vec3<f32> {
    let n_dot_l = max(dot(n, l), 0.0);
    if n_dot_l <= 0.0 {
        return vec3<f32>(0.0);
    }
    let h = normalize(v + l);
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_h = max(dot(n, h), 0.0);
    let h_dot_v = max(dot(h, v), 0.0);

    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let ndf = distribution_ggx(n_dot_h, roughness);
    let g = geometry_smith(n_dot_v, n_dot_l, roughness);
    let f = fresnel_schlick(h_dot_v, f0);

    let spec = (ndf * g * f) / max(4.0 * n_dot_v * n_dot_l, 1e-4);
    let kd = (vec3<f32>(1.0) - f) * (1.0 - metallic);
    return (kd * albedo / PI + spec) * radiance * n_dot_l;
}

fn shade(
    world_pos: vec3<f32>,
    n: vec3<f32>,
    albedo: vec3<f32>,
    metallic: f32,
    roughness: f32,
    ao: f32,
) -> vec3<f32> {
    let v = normalize(u.camera_pos.xyz - world_pos);
    let r_dir = reflect(-v, n);
    let n_dot_v = max(dot(n, v), 1e-4);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    // Clean, even Altium-like CAD lighting so top, bottom, and vertical side walls read crisply
    let l_key = normalize(vec3<f32>(0.48, 0.58, 0.85));
    let l_fill = normalize(vec3<f32>(-0.72, -0.40, 0.58));
    let l_bot = normalize(vec3<f32>(-0.35, 0.45, -0.82));

    var lo = vec3<f32>(0.0);
    lo += eval_light(n, v, l_key, vec3<f32>(1.65, 1.63, 1.58), albedo, metallic, roughness);
    lo += eval_light(n, v, l_fill, vec3<f32>(0.82, 0.88, 0.96), albedo, metallic, roughness);
    lo += eval_light(n, v, l_bot, vec3<f32>(1.30, 1.32, 1.36), albedo, metallic, roughness);

    let f_env = fresnel_schlick(n_dot_v, f0) * (1.0 - roughness * 0.55);
    let kd_env = (vec3<f32>(1.0) - f_env) * (1.0 - metallic);
    let irradiance = sample_env(n, 0.9);
    let prefiltered = sample_env(r_dir, roughness);
    let ambient = (kd_env * albedo * irradiance * 0.72 + f_env * prefiltered * 0.68) * ao;
    return ambient + lo;
}

fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv_fw = fwidth(in.uv);
    let mode = i32(round(u.mat_params.z));

    // Mode 2: Soft ground contact shadow
    if mode == 2 {
        let d = abs(in.uv * 2.0 - vec2<f32>(1.0));
        let box_d = max(d.x, d.y);
        let rad_d = length(d);
        let shadow = smoothstep(1.0, 0.25, mix(box_d, rad_d, 0.55)) * 0.34;
        return vec4<f32>(0.02, 0.02, 0.03, shadow);
    }

    // Seamless Zoom-LOD ROI cutout: base mesh renders strictly outside roi_clip,
    // ultra-high-res LOD patch renders strictly inside roi_clip.
    let roi_mode = i32(round(u.board_params.w));
    if roi_mode == 1 {
        if in.world_pos.x >= u.roi_clip.x && in.world_pos.x <= u.roi_clip.z
            && in.world_pos.y >= u.roi_clip.y && in.world_pos.y <= u.roi_clip.w {
            discard;
        }
    } else if roi_mode == 2 {
        if in.world_pos.x < u.roi_clip.x || in.world_pos.x > u.roi_clip.z
            || in.world_pos.y < u.roi_clip.y || in.world_pos.y > u.roi_clip.w {
            discard;
        }
    }

    let n = normalize(in.world_normal);
    var albedo = u.albedo_alpha.rgb;
    var alpha = u.albedo_alpha.a;
    var metallic = u.mat_params.x;
    var roughness = u.mat_params.y;
    var ao = 1.0;

    if mode == 0 {
        // FR-4 substrate core + plated/unplated drill barrels
        if in.kind == 3u {
            // Plated through-hole barrel: metallic finish + depth AO inside barrel
            albedo = u.finish_color.rgb;
            metallic = 0.92;
            roughness = clamp(u.finish_color.w + 0.04, 0.14, 0.48);
            let depth_t = abs(in.uv.y * 2.0 - 1.0);
            ao = 0.45 + 0.55 * depth_t;
        } else if in.kind == 2u || in.kind == 4u {
            // FR-4 striated fiberglass edge or unplated hole wall
            let layers = sin(in.uv.y * 26.0) * 0.05 + sin(in.uv.x * 20.0 + in.uv.y * 7.0) * 0.025;
            albedo = clamp(albedo * 0.86 + vec3<f32>(layers), vec3<f32>(0.03), vec3<f32>(1.0));
            metallic = 0.0;
            roughness = 0.72;
            if in.kind == 4u {
                let depth_t = abs(in.uv.y * 2.0 - 1.0);
                ao = 0.52 + 0.48 * depth_t;
            }
        } else {
            // Top/bottom FR-4 face subtle fiberglass weave
            let mm = in.uv * u.board_params.xy;
            let weave = sin(mm.x * 16.0) * sin(mm.y * 16.0) * 0.03;
            albedo = clamp(albedo + vec3<f32>(weave), vec3<f32>(0.02), vec3<f32>(1.0));
            metallic = 0.0;
            roughness = 0.76;
        }
    } else {
        // Physical extruded layer (copper, pad, soldermask, silkscreen, paste, inner copper)
        // Subtle vertical wall shading boost so 35-55 um lips around pads & traces read sharply!
        let is_wall = abs(n.z) < 0.5;
        if is_wall {
            ao = 0.84;
        }
    }

    // Subtle ~2 px cyan highlight hairline for 3D-picked entity on top/bottom board caps
    if mode == 0 && (in.kind == 0u || in.kind == 1u) && u.highlight_box.z > u.highlight_box.x {
        let inside = in.uv.x >= u.highlight_box.x && in.uv.x <= u.highlight_box.z
            && in.uv.y >= u.highlight_box.y && in.uv.y <= u.highlight_box.w;
        if inside {
            let bu = clamp(uv_fw.x * 1.8, 0.00025, 0.004);
            let bv = clamp(uv_fw.y * 1.8, 0.00025, 0.004);
            let on_edge = (in.uv.x - u.highlight_box.x) < bu
                || (u.highlight_box.z - in.uv.x) < bu
                || (in.uv.y - u.highlight_box.y) < bv
                || (u.highlight_box.w - in.uv.y) < bv;
            if on_edge {
                return vec4<f32>(0.22, 0.86, 1.0, 1.0);
            }
        }
    }

    let lit = shade(in.world_pos, n, albedo, metallic, roughness, ao);
    return vec4<f32>(aces_tonemap(lit), alpha);
}
