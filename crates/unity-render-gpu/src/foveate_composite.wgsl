// Foveated world-pass composite shader: blends a low-resolution peripheral render with an
// optional native-resolution inner fovea render and copies exact world depth to the native
// depth buffer so subsequent full-resolution 3D UI (`RenderLayer::Ui`) depth-tests accurately
// against world geometry.

struct FoveateParams {
    // xy = gaze center UV [0..1], z = inner_radius (normalized to half-height), w = feather width.
    center_radius_feather: vec4<f32>,
    // xy = fovea box min UV (u0, v0), zw = inv box size (1/(u1-u0), 1/(v1-v0)).
    fovea_rect: vec4<f32>,
    // x = aspect (width/height), y = has_inner (1.0 when inner fovea texture is active), zw = unused.
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: FoveateParams;
@group(0) @binding(1) var outer_color: texture_2d<f32>;
@group(0) @binding(2) var outer_depth: texture_depth_2d;
@group(0) @binding(3) var inner_color: texture_2d<f32>;
@group(0) @binding(4) var inner_depth: texture_depth_2d;
@group(0) @binding(5) var linear_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) idx: u32) -> VsOut {
    // Oversized single triangle covering NDC [-1, 1] x [-1, 1].
    let x = f32((idx & 1u) * 2u) * 2.0 - 1.0;
    let y = f32((idx >> 1u) * 2u) * 2.0 - 1.0;
    var out: VsOut;
    out.clip = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return out;
}

fn load_depth(tex: texture_depth_2d, uv: vec2<f32>) -> f32 {
    let dims = vec2<i32>(textureDimensions(tex));
    let coord = clamp(vec2<i32>(uv * vec2<f32>(dims)), vec2<i32>(0), dims - vec2<i32>(1));
    return textureLoad(tex, coord, 0);
}

struct FsOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_composite(in: VsOut) -> FsOut {
    let uv = clamp(in.uv, vec2<f32>(0.0), vec2<f32>(1.0));
    let out_c = textureSampleLevel(outer_color, linear_sampler, uv, 0.0);
    let out_d = load_depth(outer_depth, uv);

    var result: FsOut;
    if (params.flags.y < 0.5) {
        result.color = out_c;
        result.depth = out_d;
        return result;
    }

    let inner_uv = (uv - params.fovea_rect.xy) * params.fovea_rect.zw;
    let in_box = inner_uv.x >= 0.0 && inner_uv.x <= 1.0 && inner_uv.y >= 0.0 && inner_uv.y <= 1.0;
    let clamped_inner = clamp(inner_uv, vec2<f32>(0.0), vec2<f32>(1.0));
    let in_c = textureSampleLevel(inner_color, linear_sampler, clamped_inner, 0.0);
    let in_d = load_depth(inner_depth, clamped_inner);

    // Distance from gaze center in aspect-corrected half-height units (1.0 = half viewport height).
    let delta = (uv - params.center_radius_feather.xy) * vec2<f32>(params.flags.x * 2.0, 2.0);
    let dist = length(delta);
    let radius = params.center_radius_feather.z;
    let feather = max(params.center_radius_feather.w, 1e-4);
    let t = select(0.0, 1.0 - smoothstep(max(radius - feather, 0.0), radius, dist), in_box);

    result.color = mix(out_c, in_c, t);
    result.depth = select(out_d, in_d, t > 0.5);
    return result;
}
