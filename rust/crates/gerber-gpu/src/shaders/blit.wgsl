struct BlitUniforms {
    c0: vec4<f32>,
    c1: vec4<f32>,
    c2: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: BlitUniforms;
@group(1) @binding(0) var cover_texture: texture_2d<f32>;
@group(1) @binding(1) var cover_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var out: VsOut;
    let x = -1.0 + f32((vid & 1u) << 2u);
    let y = -1.0 + f32((vid & 2u) << 1u);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

@fragment
fn fs_blit(in: VsOut) -> @location(0) vec4<f32> {
    let cover = textureSample(cover_texture, cover_sampler, in.uv);
    let mask = clamp(cover.r - cover.g, 0.0, 1.0);
    let fill_a = mask * u.c0.a;
    let other_a = cover.b * u.c1.a;
    let final_rgb = mix(u.c0.rgb, u.c1.rgb, cover.b);
    let final_alpha = mix(fill_a, other_a, cover.b);
    return vec4<f32>(final_rgb * final_alpha, final_alpha);
}

@fragment
fn fs_selection(in: VsOut) -> @location(0) vec4<f32> {
    let cover = textureSample(cover_texture, cover_sampler, in.uv);
    return u.c0 * cover.r + u.c1 * cover.g + u.c2 * cover.b;
}

@fragment
fn fs_present(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(cover_texture, cover_sampler, in.uv);
}
