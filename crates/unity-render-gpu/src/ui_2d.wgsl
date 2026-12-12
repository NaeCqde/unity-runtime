// Full-resolution 2D screen-space UI overlay shader (never foveated, never depth-tested).

struct UiUniform {
    // xy = (2.0 / viewport_width, 2.0 / viewport_height), zw = unused.
    inv_viewport: vec4<f32>,
};

@group(0) @binding(0) var<uniform> ui: UiUniform;
@group(1) @binding(0) var ui_tex: texture_2d<f32>;
@group(1) @binding(1) var ui_sampler: sampler;

struct VsIn {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_ui(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = vec4<f32>(
        in.position.x * ui.inv_viewport.x - 1.0,
        1.0 - in.position.y * ui.inv_viewport.y,
        0.0,
        1.0,
    );
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_ui(in: VsOut) -> @location(0) vec4<f32> {
    return in.color * textureSample(ui_tex, ui_sampler, in.uv);
}
