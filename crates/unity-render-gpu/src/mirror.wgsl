// Planar mirror surface (Phase 4-3): one quad per mirror, sampling the
// reflection texture the renderer drew from the reflected view.
//
// The mapping is projective: a point on the mirror plane projects to the
// same screen position in the main view and in the reflected view (the
// plane is the fixed-point set of the reflection), so the fragment's own
// clip position in the main view *is* its reflection-texture coordinate.
// No per-mirror UVs are needed and the image stays exact at any angle.
//
// The reflection texture carries the same format as the target this quad
// draws into — linear HDR when post-processing is active, so bloom and
// tonemapping apply once, over the composite, never twice. Fog is applied
// here for the surface itself; the reflected scene already fogged by its
// true path length (the reflected eye), so the two compose like a real
// mirror in fog.

struct MirrorUniform {
    // Main (or enclosing reflection) view-projection: positions the quad
    // and gives the projective texture coordinate.
    view_proj: mat4x4<f32>,
    // xyz: eye position, w: reflection intensity.
    eye: vec4<f32>,
    // rgb: tint, w: 1 when a reflection texture is bound, 0 for the
    // fallback surface (Low tier, mirrors off, out of range, back face).
    tint: vec4<f32>,
    // xyz: surface normal (front), w unused.
    normal: vec4<f32>,
    // rgb: fog colour, w: fog enabled. Same packing as WorldGlobals.
    fog_color: vec4<f32>,
    // x: density, y: linear start, z: linear end, w: mode (0..4).
    fog_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> mirror: MirrorUniform;
@group(0) @binding(1) var reflection_tex: texture_2d<f32>;
@group(0) @binding(2) var reflection_sampler: sampler;

struct VsIn {
    @location(0) position: vec3<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // Clip-space position before the divide. The fragment builtin
    // position is framebuffer pixels, so the projective coordinate
    // needs this varying instead.
    @location(1) clip_pos: vec4<f32>,
};

@vertex
fn vs_mirror(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = mirror.view_proj * vec4<f32>(in.position, 1.0);
    out.clip_pos = out.clip;
    out.world = in.position;
    return out;
}

@fragment
fn fs_mirror(in: VsOut) -> @location(0) vec4<f32> {
    let to_eye = mirror.eye.xyz - in.world;
    let dist = length(to_eye);
    var color: vec3<f32>;
    if (mirror.tint.w > 0.5 && dot(mirror.normal.xyz, to_eye) > 0.0) {
        // Projective coordinate: clip xy/w is NDC in the main view, which
        // is where this fragment's reflection was rendered. The y flip
        // turns NDC-up into texture-row-down.
        let ndc = in.clip_pos.xy / in.clip_pos.w;
        let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        color = textureSample(reflection_tex, reflection_sampler, uv).rgb
            * mirror.tint.rgb * mirror.eye.w;
    } else {
        // No reflection to show: a dark glass-like surface, so the mirror
        // still reads as an object (its frame, the wall) instead of a
        // hole. The back face lands here too.
        color = mirror.tint.rgb * vec3<f32>(0.04, 0.05, 0.06) * mirror.eye.w;
    }
    // Distance fog over the surface, same modes as the mesh shaders.
    if (mirror.fog_color.w > 0.5) {
        let mode = mirror.fog_params.w;
        var factor = 0.0;
        if (mode < 1.5 && mode > 0.5) {
            factor = clamp((dist - mirror.fog_params.y)
                / max(mirror.fog_params.z - mirror.fog_params.y, 1e-4), 0.0, 1.0);
        } else if (mode > 1.5) {
            // Exponential in distance, squared for exp2 (the mesh
            // shaders' exact formula, so the surface fogs identically).
            let d = dist * mirror.fog_params.x;
            factor = 1.0 - exp(-(d * d) * select(0.6931, 1.0, mode > 2.5));
        }
        color = mix(color, mirror.fog_color.rgb, clamp(factor, 0.0, 1.0));
    }
    return vec4<f32>(color, 1.0);
}
