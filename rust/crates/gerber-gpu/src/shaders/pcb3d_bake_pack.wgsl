// Packs a rendered layer's alpha coverage into a chosen RGBA channel (R/G/B/A) of a 3D bake map.

struct PackUniforms {
    channel_mask: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: PackUniforms;

@group(1) @binding(0)
var src_tex: texture_2d<f32>;

@group(1) @binding(1)
var src_sampler: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vid: u32) -> VsOut {
    var out: VsOut;
    let x = f32((vid << 1u) & 2u);
    let y = f32(vid & 2u);
    out.pos = vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    out.uv = vec2<f32>(x, y);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let s = textureSample(src_tex, src_sampler, in.uv);
    // Dark/filled features write R = 1.0, clear-polarity cutouts write R = 0.0 (G = 1.0).
    let cov = clamp(s.r, 0.0, 1.0);
    return u.channel_mask * cov;
}
