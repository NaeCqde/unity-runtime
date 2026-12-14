// Skybox background (world feature): one fullscreen triangle at far depth,
// depth-write off, drawn before the world geometry so geometry, mirrors
// and post-processing compose over it exactly as over a clear colour —
// including inside planar-mirror reflections, which run the same world
// pass from the reflected view. Modes (uniform `params.x`): 0 cubemap,
// 1 panoramic (equirectangular), 2 procedural, 3 gradient. The pass is a
// single fetch or a few ALU ops, so every quality tier draws it.

struct SkyboxUniform {
    inv_view_proj: mat4x4<f32>,
    // xyz: eye position, w: mode.
    eye_mode: vec4<f32>,
    tint: vec4<f32>,
    sky_color: vec4<f32>,
    horizon_color: vec4<f32>,
    ground_color: vec4<f32>,
    // x: exposure, y: rotation (radians), z: atmosphere thickness,
    // w: sun size.
    params: vec4<f32>,
    // xyz: direction toward the sun, w: sun convergence.
    sun_dir: vec4<f32>,
    // rgb: sun colour, w: fog horizon blend enabled.
    sun_color: vec4<f32>,
    // rgb: fog colour, w unused.
    fog_color: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sky: SkyboxUniform;
@group(0) @binding(1) var sky_cube: texture_cube<f32>;
@group(0) @binding(2) var sky_tex: texture_2d<f32>;
@group(0) @binding(3) var sky_sampler: sampler;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_skybox(@builtin(vertex_index) index: u32) -> VsOut {
    var out: VsOut;
    // Fullscreen triangle; z = w puts every fragment at far depth, so the
    // LessEqual test fills exactly the pixels no geometry covered.
    let xy = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u)) * 2.0 - 1.0;
    out.clip = vec4<f32>(xy, 1.0, 1.0);
    out.ndc = xy;
    return out;
}

fn rotate_y(dir: vec3<f32>, angle: f32) -> vec3<f32> {
    let c = cos(angle);
    let s = sin(angle);
    return vec3<f32>(c * dir.x + s * dir.z, dir.y, -s * dir.x + c * dir.z);
}

@fragment
fn fs_skybox(in: VsOut) -> @location(0) vec4<f32> {
    let world = sky.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let dir = normalize(world.xyz / world.w - sky.eye_mode.xyz);
    let sample_dir = rotate_y(dir, sky.params.y);
    let mode = i32(sky.eye_mode.w + 0.5);
    var color: vec3<f32>;
    if (mode == 0) {
        color = textureSample(sky_cube, sky_sampler, sample_dir).rgb;
    } else if (mode == 1) {
        // Equirectangular: u around the vertical axis, v from zenith.
        // Unity panoramic textures store the zenith at the top row; the
        // uploaded rows are bottom-up, so v flips here.
        let u = atan2(sample_dir.x, sample_dir.z) / 6.2831853 + 0.5;
        let v = acos(clamp(sample_dir.y, -1.0, 1.0)) / 3.14159265;
        color = textureSample(sky_tex, sky_sampler, vec2<f32>(u, 1.0 - v)).rgb;
    } else if (mode == 2) {
        // Procedural sky, after Unity's Skybox/Procedural: a zenith tint
        // falling to a pale horizon, the ground colour below it, and the
        // sun disc + glow toward the key directional light. Atmosphere
        // thickness widens the pale band around the horizon.
        let thickness = clamp(sky.params.z, 0.0, 5.0);
        let horizon = mix(sky.sky_color.rgb, vec3<f32>(1.0), 0.45);
        let up = pow(clamp(dir.y, 0.0, 1.0), 0.25 + 0.22 * thickness);
        var sky_col = mix(horizon, sky.sky_color.rgb, up);
        let down = pow(clamp(-dir.y * 2.5, 0.0, 1.0), 0.6);
        sky_col = mix(sky_col, sky.ground_color.rgb, down);
        let cosang = clamp(dot(dir, sky.sun_dir.xyz), 0.0, 1.0);
        let convergence = max(sky.sun_dir.w, 0.1);
        let disc = pow(cosang, 40.0 * convergence / max(sky.params.w, 0.001) * 0.04);
        let glow = pow(cosang, 6.0) * 0.18;
        color = sky_col + sky.sun_color.rgb * (disc + glow);
    } else {
        // Three-stop vertical gradient.
        let t = clamp(dir.y, -1.0, 1.0);
        if (t >= 0.0) {
            color = mix(sky.horizon_color.rgb, sky.sky_color.rgb, pow(t, 0.6));
        } else {
            color = mix(sky.horizon_color.rgb, sky.ground_color.rgb, pow(-t, 0.6));
        }
    }
    color = color * sky.tint.rgb * sky.params.x;
    // Fog does not fog a Unity skybox, but blending the horizon band
    // toward the fog colour keeps distant geometry (which fogs to that
    // colour) from meeting a hard sky edge.
    if (sky.sun_color.w > 0.5) {
        let band = pow(1.0 - abs(dir.y), 8.0);
        color = mix(color, sky.fog_color.rgb, band * 0.85);
    }
    return vec4<f32>(color, 1.0);
}
