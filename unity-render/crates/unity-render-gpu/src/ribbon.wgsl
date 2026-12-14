// World renderer components (LineRenderer / TrailRenderer ribbons and
// SpriteRenderer quads): unlit vertex-coloured geometry evaluated per frame
// by unity-scene. The vertex colour already carries the gradient/sprite
// colour times the material tint, so the fragment is one texture fetch.

struct RibbonUniform {
    view_proj: mat4x4<f32>,
};

@group(0) @binding(0) var<uniform> ribbon: RibbonUniform;
@group(1) @binding(0) var ribbon_tex: texture_2d<f32>;
@group(1) @binding(1) var ribbon_sampler: sampler;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_ribbon(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = ribbon.view_proj * vec4<f32>(in.position, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_ribbon(in: VsOut) -> @location(0) vec4<f32> {
    return in.color * textureSample(ribbon_tex, ribbon_sampler, in.uv);
}
