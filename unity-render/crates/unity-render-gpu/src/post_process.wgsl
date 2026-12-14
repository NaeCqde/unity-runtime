// Post-processing composite (Phase 4-1): bloom prefilter / downsample /
// upsample plus the final composite (bloom add, exposure, colour
// adjustments, tonemapping, vignette).
//
// The world pass renders into an RGBA16F linear HDR target when the scene
// carries an effective post-process profile; this shader works entirely in
// linear space and writes to the caller's target, whose format (sRGB or
// not) decides the final encoding exactly as on the direct path. Screen-
// space UI is drawn after this composite, so it is never bloomed,
// tonemapped or vignetted — matching Unity's ScreenSpace-Overlay canvas
// behaviour.

struct PostParams {
    // x = bloom intensity, y = threshold, z = soft knee (0..1), w = clamp.
    bloom: vec4<f32>,
    // Bloom tint (rgb); a unused.
    bloom_color: vec4<f32>,
    // x = exposure (stops), y = tonemapper (0 none, 1 neutral, 2 ACES),
    // z = contrast (-100..100), w = saturation (-100..100).
    grade: vec4<f32>,
    // x = temperature (-100..100), y = tint (-100..100),
    // z = hue shift (degrees), w = aspect (width / height).
    grade2: vec4<f32>,
    // Multiplicative colour filter (rgb); a unused.
    color_filter: vec4<f32>,
    // x = vignette intensity, y = smoothness, z = roundness, w = rounded.
    vignette: vec4<f32>,
    // Vignette colour (rgb) and its alpha as the blend strength.
    vignette_color: vec4<f32>,
    // xy = vignette centre (viewport UV), z = has bloom (0/1), w unused.
    vignette_center: vec4<f32>,
    // xy = source texel size for the down/upsample taps, zw unused.
    texel: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: PostParams;
@group(0) @binding(1) var scene_tex: texture_2d<f32>;
@group(0) @binding(2) var bloom_tex: texture_2d<f32>;
@group(0) @binding(3) var linear_sampler: sampler;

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

// Soft-threshold prefilter, following PPv2's bloom: pixels below
// `threshold - knee` contribute nothing, the knee band ramps quadratically,
// and anything above the threshold contributes its excess. The result is
// clamped per channel so one firefly pixel cannot blow out the blur.
@fragment
fn fs_bloom_prefilter(in: VsOut) -> @location(0) vec4<f32> {
    let color = textureSampleLevel(scene_tex, linear_sampler, in.uv, 0.0).rgb;
    let threshold = params.bloom.y;
    let knee = max(threshold * clamp(params.bloom.z, 0.0, 1.0), 1e-5);
    let brightness = max(color.r, max(color.g, color.b));
    var soft = clamp(brightness - threshold + knee, 0.0, 2.0 * knee);
    soft = soft * soft / (4.0 * knee + 1e-5);
    let contribution = max(soft, brightness - threshold) / max(brightness, 1e-5);
    let bloomed = min(color * max(contribution, 0.0), vec3<f32>(params.bloom.w));
    return vec4<f32>(bloomed, 1.0);
}

// 13-tap downsample (Jimenez): a 2x2 box plus four overlapping boxes,
// weighted so the result is a stable tent filter at half resolution.
@fragment
fn fs_bloom_down(in: VsOut) -> @location(0) vec4<f32> {
    let t = params.texel.xy;
    let a = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-2.0 * t.x, 2.0 * t.y), 0.0).rgb;
    let b = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(0.0, 2.0 * t.y), 0.0).rgb;
    let c = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(2.0 * t.x, 2.0 * t.y), 0.0).rgb;
    let d = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-2.0 * t.x, 0.0), 0.0).rgb;
    let e = textureSampleLevel(scene_tex, linear_sampler, in.uv, 0.0).rgb;
    let f = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(2.0 * t.x, 0.0), 0.0).rgb;
    let g = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-2.0 * t.x, -2.0 * t.y), 0.0).rgb;
    let h = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(0.0, -2.0 * t.y), 0.0).rgb;
    let i = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(2.0 * t.x, -2.0 * t.y), 0.0).rgb;
    let j = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-t.x, t.y), 0.0).rgb;
    let k = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(t.x, t.y), 0.0).rgb;
    let l = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-t.x, -t.y), 0.0).rgb;
    let m = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(t.x, -t.y), 0.0).rgb;
    var color = e * 0.125;
    color += (a + c + g + i) * 0.03125;
    color += (b + d + f + h) * 0.0625;
    color += (j + k + l + m) * 0.125;
    return vec4<f32>(color, 1.0);
}

// 3x3 tent upsample. The pipeline blends additively into the next-larger
// mip, so the returned colour is this level's contribution only.
@fragment
fn fs_bloom_up(in: VsOut) -> @location(0) vec4<f32> {
    let t = params.texel.xy;
    var color = textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-t.x, t.y), 0.0).rgb;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(0.0, t.y), 0.0).rgb * 2.0;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(t.x, t.y), 0.0).rgb;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-t.x, 0.0), 0.0).rgb * 2.0;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv, 0.0).rgb * 4.0;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(t.x, 0.0), 0.0).rgb * 2.0;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(-t.x, -t.y), 0.0).rgb;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(0.0, -t.y), 0.0).rgb * 2.0;
    color += textureSampleLevel(scene_tex, linear_sampler, in.uv + vec2<f32>(t.x, -t.y), 0.0).rgb;
    return vec4<f32>(color * (1.0 / 16.0), 1.0);
}

fn tonemap_aces(color: vec3<f32>) -> vec3<f32> {
    // Narkowicz ACES filmic approximation, as Unity's ACES tonemapper
    // approximates the same curve.
    return clamp(
        (color * (2.51 * color + vec3<f32>(0.03)))
            / (color * (2.43 * color + vec3<f32>(0.59)) + vec3<f32>(0.14)),
        vec3<f32>(0.0),
        vec3<f32>(1.0),
    );
}

fn tonemap_neutral(color: vec3<f32>) -> vec3<f32> {
    // Khronos PBR Neutral tonemapping (Unity's "Neutral").
    let start_compression = 0.8 - 0.04;
    let desaturation = 0.15;
    let x = min(color.r, min(color.g, color.b));
    let offset = select(0.04, x - 6.25 * x * x, x < 0.08);
    var c = color - vec3<f32>(offset);
    let peak = max(c.r, max(c.g, c.b));
    if (peak < start_compression) {
        return clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    let d = 1.0 - start_compression;
    let new_peak = 1.0 - d * d / (peak + d - start_compression);
    c = c * (new_peak / peak);
    let g = 1.0 - 1.0 / (desaturation * (peak - new_peak) + 1.0);
    return clamp(mix(c, vec3<f32>(new_peak), g), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn hue_rotate(color: vec3<f32>, degrees: f32) -> vec3<f32> {
    // Rotation about the luminance axis (the standard YIQ-space hue shift).
    let angle = radians(degrees);
    let s = sin(angle);
    let c = cos(angle);
    let m = mat3x3<f32>(
        vec3<f32>(0.299 + 0.701 * c + 0.168 * s, 0.587 - 0.587 * c + 0.330 * s, 0.114 - 0.114 * c - 0.5 * s),
        vec3<f32>(0.299 - 0.299 * c - 0.328 * s, 0.587 + 0.413 * c + 0.035 * s, 0.114 - 0.114 * c + 0.292 * s),
        vec3<f32>(0.299 - 0.3 * c + 1.25 * s, 0.587 - 0.588 * c - 1.05 * s, 0.114 + 0.886 * c - 0.203 * s),
    );
    return m * color;
}

@fragment
fn fs_composite(in: VsOut) -> @location(0) vec4<f32> {
    let scene = textureSampleLevel(scene_tex, linear_sampler, in.uv, 0.0);
    var color = scene.rgb;

    // Bloom add (the mip chain already carries threshold + blur).
    if (params.vignette_center.z > 0.5) {
        let bloom = textureSampleLevel(bloom_tex, linear_sampler, in.uv, 0.0).rgb;
        color += bloom * params.bloom.x * params.bloom_color.rgb;
    }

    // Exposure and colour filter, in linear HDR.
    color *= exp2(params.grade.x);
    color *= params.color_filter.rgb;

    // White balance approximation: temperature warms/cools red against
    // blue, tint shifts green against magenta. Unity's exact curve is a
    // LUT; this keeps the direction and rough magnitude.
    let temperature = params.grade2.x / 100.0;
    let tint = params.grade2.y / 100.0;
    color *= vec3<f32>(
        1.0 + 0.2 * temperature,
        1.0 - 0.1 * tint,
        1.0 - 0.2 * temperature,
    );

    // Hue, saturation, contrast around a mid-grey pivot.
    if (params.grade2.z != 0.0) {
        color = hue_rotate(color, params.grade2.z);
    }
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    color = mix(vec3<f32>(luma), color, 1.0 + params.grade.w / 100.0);
    color = (color - vec3<f32>(0.18)) * (1.0 + params.grade.z / 100.0) + vec3<f32>(0.18);
    color = max(color, vec3<f32>(0.0));

    // Tonemapping to display range.
    let mode = params.grade.y;
    if (mode > 1.5) {
        color = tonemap_aces(color);
    } else if (mode > 0.5) {
        color = tonemap_neutral(color);
    } else {
        color = clamp(color, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    // Vignette, after tonemapping like PPv2's uber pass. The falloff
    // follows URP's shape: `pow(1 - d^2 * intensity, smoothness)`, with
    // PPv2's roundness blending the aspect correction.
    let intensity = params.vignette.x;
    if (intensity > 0.0) {
        var p = in.uv - params.vignette_center.xy;
        let aspect = max(params.grade2.w, 1e-4);
        let correction = select(mix(1.0, aspect, clamp(params.vignette.z, 0.0, 1.0)), aspect, params.vignette.w > 0.5);
        p.x *= correction;
        let d2 = dot(p, p);
        let factor = pow(
            clamp(1.0 - d2 * intensity * 2.0, 0.0, 1.0),
            max(params.vignette.y, 0.01),
        );
        let strength = clamp(params.vignette_color.a, 0.0, 1.0);
        color = mix(color, params.vignette_color.rgb, (1.0 - factor) * strength);
    }

    return vec4<f32>(color, scene.a);
}
