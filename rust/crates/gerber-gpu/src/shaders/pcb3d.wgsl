// Physically-Based (Cook-Torrance GGX) 3D PCB shader with micro-relief normal perturbation,
// FR-4 fiberglass weave, metallic plated through-hole barrels, studio IBL reflections,
// exploded stackup inner layers, and soft studio backdrop.

const PI: f32 = 3.14159265359;

struct Pcb3dUniforms {
    view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
    camera_pos: vec4<f32>,
    top_soldermask_color: vec4<f32>,    // rgb = top mask color, w = has_top_mask (0 or 1)
    bottom_soldermask_color: vec4<f32>, // rgb = bottom mask color, w = has_bottom_mask (0 or 1)
    silkscreen_color: vec4<f32>,        // rgb = silk color, w = show_paste (0 or 1)
    finish_color: vec4<f32>,            // rgb = pad finish albedo, w = finish roughness
    substrate_color: vec4<f32>,         // rgb = FR-4 core albedo, w = thickness_mm
    board_params: vec4<f32>,            // x = board_w_mm, y = board_h_mm, z = texel_u, w = texel_v
    mode_params: vec4<f32>,             // x = render_mode (0=pcb, 1=inner_layer, 2=shadow), y = flip_uv_y, z = highlight_u, w = highlight_v
    highlight_box: vec4<f32>,           // xy = min_uv, zw = max_uv (active picked entity highlight, valid when z > x)
};

@group(0) @binding(0)
var<uniform> u: Pcb3dUniforms;

@group(1) @binding(0)
var top_map: texture_2d<f32>;

@group(1) @binding(1)
var bottom_map: texture_2d<f32>;

@group(1) @binding(2)
var map_sampler: sampler;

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

// --- Cook-Torrance GGX PBR helpers ---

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

// Procedural studio softbox environment lighting for realistic metallic reflections with zero HDRI bloat
fn sample_studio_env(dir: vec3<f32>, roughness: f32) -> vec3<f32> {
    let d = normalize(dir);
    let up = d.z * 0.5 + 0.5;
    let sky = mix(vec3<f32>(0.16, 0.17, 0.19), vec3<f32>(0.55, 0.58, 0.64), smoothstep(0.0, 1.0, up));

    // Three broad studio softboxes so gold/silver pads and glossy soldermask catch crisp highlights
    let sb1 = smoothstep(0.70 - roughness * 0.35, 0.96, dot(d, normalize(vec3<f32>(0.45, 0.50, 0.74))));
    let sb2 = smoothstep(0.72 - roughness * 0.35, 0.96, dot(d, normalize(vec3<f32>(-0.65, -0.35, 0.67))));
    let sb3 = smoothstep(0.76 - roughness * 0.35, 0.97, dot(d, normalize(vec3<f32>(0.0, -0.75, -0.66))));

    return sky
        + vec3<f32>(1.35, 1.30, 1.22) * sb1 * (1.0 - roughness * 0.55)
        + vec3<f32>(0.75, 0.85, 1.00) * sb2 * (1.0 - roughness * 0.55)
        + vec3<f32>(0.65, 0.68, 0.72) * sb3 * (1.0 - roughness * 0.55);
}

fn eval_pbr_light(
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

fn shade_pbr(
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

    // Key light (warm studio), fill light (cool), bottom bounce light (so bottom side is equally clear)
    let l_key = normalize(vec3<f32>(0.55, 0.60, 0.85));
    let l_fill = normalize(vec3<f32>(-0.75, -0.35, 0.55));
    let l_bot = normalize(vec3<f32>(-0.35, 0.45, -0.82));

    var lo = vec3<f32>(0.0);
    lo += eval_pbr_light(n, v, l_key, vec3<f32>(2.15, 2.10, 2.02), albedo, metallic, roughness);
    lo += eval_pbr_light(n, v, l_fill, vec3<f32>(0.95, 1.05, 1.18), albedo, metallic, roughness);
    lo += eval_pbr_light(n, v, l_bot, vec3<f32>(1.45, 1.48, 1.54), albedo, metallic, roughness);

    // Procedural IBL ambient + specular reflection
    let f_env = fresnel_schlick(n_dot_v, f0) * (1.0 - roughness * 0.55);
    let kd_env = (vec3<f32>(1.0) - f_env) * (1.0 - metallic);
    let irradiance = sample_studio_env(n, 0.9);
    let prefiltered = sample_studio_env(r_dir, roughness);
    let ambient = (kd_env * albedo * irradiance * 0.65 + f_env * prefiltered * 0.85) * ao;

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

fn sample_side(is_bottom: bool, uv: vec2<f32>) -> vec4<f32> {
    let suv = vec2<f32>(uv.x, 1.0 - uv.y);
    if is_bottom {
        return textureSampleLevel(bottom_map, map_sampler, suv, 0.0);
    }
    return textureSampleLevel(top_map, map_sampler, suv, 0.0);
}

fn pcb_height(m: vec4<f32>) -> f32 {
    let copper = m.r;
    let opening = m.g;
    let silk = m.b * (1.0 - opening);
    // Copper traces sit ~35 um proud under soldermask; mask openings recess slightly; silkscreen sits proud
    return 0.55 * copper - 0.32 * opening + 0.24 * silk;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let uv_fw = fwidth(in.uv);
    let mode = i32(round(u.mode_params.x));

    // Mode 2: Soft studio ground contact shadow under floating PCB
    if mode == 2 {
        let d = abs(in.uv * 2.0 - vec2<f32>(1.0));
        let box_d = max(d.x, d.y);
        let rad_d = length(d);
        let shadow = smoothstep(1.0, 0.25, mix(box_d, rad_d, 0.55)) * 0.38;
        return vec4<f32>(0.02, 0.02, 0.03, shadow);
    }

    // Mode 1: Exploded inner copper layer sheet (samples top_map as that inner layer's texture)
    if mode == 1 {
        let m = sample_side(false, in.uv);
        let copper = m.r;
        let n = normalize(in.world_normal);
        let flip_n = select(n, -n, dot(n, u.camera_pos.xyz - in.world_pos) < 0.0);
        if copper < 0.08 {
            // Translucent FR-4 prepreg carrier sheet so the board outline reads clearly when exploded
            let c = shade_pbr(in.world_pos, flip_n, u.substrate_color.rgb * 0.75, 0.0, 0.7, 1.0);
            return vec4<f32>(aces_tonemap(c), 0.16);
        }
        let cu_albedo = vec3<f32>(0.86, 0.50, 0.30);
        let c = shade_pbr(in.world_pos, flip_n, cu_albedo, 0.92, 0.24, 1.0);
        return vec4<f32>(aces_tonemap(c), clamp(copper * 1.15, 0.0, 1.0));
    }

    // Mode 0: Full 3D PCB
    var n = normalize(in.world_normal);
    var albedo = u.substrate_color.rgb;
    var metallic = 0.0;
    var roughness = 0.70;
    var ao = 1.0;

    if in.kind == 0u || in.kind == 1u {
        let is_bottom = in.kind == 1u;
        let m = sample_side(is_bottom, in.uv);
        let copper = m.r;
        let opening = m.g;
        let silk = m.b;
        let paste = m.a;

        // Micro-relief normal perturbation from finite differences of layer stackup height
        let du = u.board_params.z * 1.25;
        let dv = u.board_params.w * 1.25;
        let hx_p = pcb_height(sample_side(is_bottom, in.uv + vec2<f32>(du, 0.0)));
        let hx_m = pcb_height(sample_side(is_bottom, in.uv - vec2<f32>(du, 0.0)));
        let hy_p = pcb_height(sample_side(is_bottom, in.uv + vec2<f32>(0.0, dv)));
        let hy_m = pcb_height(sample_side(is_bottom, in.uv - vec2<f32>(0.0, dv)));
        let bump_strength = 0.55;
        let sign_z = select(1.0, -1.0, is_bottom);
        n = normalize(vec3<f32>(
            -(hx_p - hx_m) * bump_strength,
            -(hy_p - hy_m) * bump_strength,
            sign_z,
        ));

        // Subtle procedural FR-4 fiberglass weave (in mm coordinates)
        let mm = in.uv * u.board_params.xy;
        let weave = sin(mm.x * 18.0) * sin(mm.y * 18.0) * 0.04;
        let fr4 = clamp(u.substrate_color.rgb + vec3<f32>(weave), vec3<f32>(0.02), vec3<f32>(1.0));

        // 1. Bare FR-4 base
        albedo = fr4;
        metallic = 0.0;
        roughness = 0.72;

        // 2. Underlying copper traces + exposed pad surface finish
        let bare_cu = vec3<f32>(0.86, 0.50, 0.30);
        let side_mask = select(u.top_soldermask_color, u.bottom_soldermask_color, is_bottom);
        let mask_alpha = side_mask.w;
        // Pads inside mask openings get the surface finish (ENIG/HASL/Copper); traces under translucent mask show bare copper
        let finish_blend = select(1.0, opening, mask_alpha > 0.01);
        let trace_albedo = mix(bare_cu, u.finish_color.rgb, finish_blend);
        let trace_rough = mix(0.24, u.finish_color.w, finish_blend);
        albedo = mix(albedo, trace_albedo, copper);
        metallic = mix(metallic, 0.94, copper);
        roughness = mix(roughness, trace_rough, copper);

        // 3. Soldermask layer (respecting layer alpha for translucent -> opaque epoxy!)
        let mask_cov = clamp((1.0 - opening) * mask_alpha, 0.0, 1.0);
        let mask_over_fr4 = side_mask.rgb * 0.56;
        let mask_over_cu = min(side_mask.rgb * 1.26 + vec3<f32>(0.04, 0.05, 0.02), vec3<f32>(1.0));
        let mask_col = mix(mask_over_fr4, mask_over_cu, copper);
        albedo = mix(albedo, mask_col, mask_cov);
        roughness = mix(roughness, 0.26, mask_cov);
        metallic = mix(metallic, 0.04, mask_cov);

        // 4. Optional solder paste overlay
        if u.silkscreen_color.w > 0.5 {
            let paste_cov = paste * (1.0 - mask_cov * 0.5);
            albedo = mix(albedo, vec3<f32>(0.72, 0.74, 0.77), paste_cov * 0.88);
            metallic = mix(metallic, 0.76, paste_cov * 0.88);
            roughness = mix(roughness, 0.44, paste_cov * 0.88);
        }

        // 5. Silkscreen (clipped against soldermask openings just like real fab processing)
        let silk_cov = silk * (1.0 - opening * 0.92);
        albedo = mix(albedo, u.silkscreen_color.rgb, silk_cov);
        metallic = mix(metallic, 0.0, silk_cov);
        roughness = mix(roughness, 0.78, silk_cov);

        // Subtle ~2 px cyan highlight hairline for 3D-picked entity
        if u.highlight_box.z > u.highlight_box.x {
            let inside = in.uv.x >= u.highlight_box.x && in.uv.x <= u.highlight_box.z
                && in.uv.y >= u.highlight_box.y && in.uv.y <= u.highlight_box.w;
            if inside {
                let border_u = clamp(uv_fw.x * 1.8, 0.00025, 0.004);
                let border_v = clamp(uv_fw.y * 1.8, 0.00025, 0.004);
                let on_edge = (in.uv.x - u.highlight_box.x) < border_u
                    || (u.highlight_box.z - in.uv.x) < border_u
                    || (in.uv.y - u.highlight_box.y) < border_v
                    || (u.highlight_box.w - in.uv.y) < border_v;
                if on_edge {
                    return vec4<f32>(0.22, 0.86, 1.0, 1.0);
                }
                albedo = mix(albedo, vec3<f32>(0.35, 0.85, 1.0), 0.14);
            }
        }
    } else if in.kind == 3u {
        // Plated through-hole barrel: shiny metallic finish with depth AO inside barrel
        albedo = u.finish_color.rgb;
        metallic = 0.95;
        roughness = clamp(u.finish_color.w + 0.02, 0.12, 0.45);
        let depth_t = abs(in.uv.y * 2.0 - 1.0);
        ao = 0.48 + 0.52 * depth_t;
    } else {
        // FR-4 fiberglass outer edge or unplated cutout wall
        let layers = sin(in.uv.y * 26.0) * 0.06 + sin(in.uv.x * 22.0 + in.uv.y * 8.0) * 0.03;
        albedo = clamp(u.substrate_color.rgb * 0.86 + vec3<f32>(layers), vec3<f32>(0.03), vec3<f32>(1.0));
        metallic = 0.0;
        roughness = 0.68;
        if in.kind == 4u {
            let depth_t = abs(in.uv.y * 2.0 - 1.0);
            ao = 0.55 + 0.45 * depth_t;
        }
    }

    let lit = shade_pbr(in.world_pos, n, albedo, metallic, roughness, ao);
    let mapped = aces_tonemap(lit);
    return vec4<f32>(mapped, 1.0);
}
