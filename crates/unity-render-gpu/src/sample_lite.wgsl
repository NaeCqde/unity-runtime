// Lightweight shader (Lambert + Blinn-Phong + hemispheric ambient + 3x3 PCF shadow map) with
// GPU instancing and GPU skinning. Shares the exact same bind-group layout as `sample.wgsl` so the
// renderer can switch between PBR and Lite at zero resource cost.

// The scene-wide lighting extras: up to 8 lights beyond the single key light plus fog. Every field
// is zero when the input carried none, which keeps shading identical to the pre-world-lighting path.
struct WorldGlobals {
    // xyz position, w kind flag (0 spot, 1 directional, 2 point, 3 rectangle).
    lights_pos: array<vec4<f32>, 8>,
    // rgb colour times intensity, w range (0 = unlimited).
    lights_color: array<vec4<f32>, 8>,
    // x outer cone angle rad, y inner cone angle rad, zw unused.
    lights_cone: array<vec4<f32>, 8>,
    // xyz forward axis in world space, w unused.
    lights_forward: array<vec4<f32>, 8>,
    // x light count, yzw unused.
    count_and_flags: vec4<f32>,
    // rgb fog colour at full density, w enabled flag.
    fog_color: vec4<f32>,
    // x density, y linear start, z linear end, w mode as float (0 none .. 4 exp2).
    fog_params: vec4<f32>,
};

struct Globals {
    view_proj: mat4x4<f32>,
    light_view: mat4x4<f32>,
    cam_pos: vec4<f32>,
    light_dir: vec4<f32>,
    params: vec4<f32>,
    shadow: vec4<f32>,
    // Scene lights and fog; the lite shader reads only the fog block from it.
    world: WorldGlobals,
};

struct MaterialUniform {
    tint: vec4<f32>,
    // x = cutout, y = cutoff, z = metallic (unused here), w = smoothness.
    params: vec4<f32>,
    // rgb = emission, w = transparent.
    emission: vec4<f32>,
    // x = unlit (1 bypasses lighting and shadows), yzw = unused.
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var<uniform> mat: MaterialUniform;
@group(1) @binding(1) var base_tex: texture_2d<f32>;
@group(1) @binding(2) var base_sampler: sampler;
@group(2) @binding(0) var<storage, read> bones: array<mat4x4<f32>>;
@group(3) @binding(0) var shadow_map: texture_depth_2d;
@group(3) @binding(1) var shadow_sampler: sampler_comparison;

struct InstanceIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
};

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
};

struct VsInSkinned {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) bone_indices: vec4<u32>,
    @location(5) bone_weights: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
};

@vertex
fn vs_static(in: VsIn, inst: InstanceIn) -> VsOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    var out: VsOut;
    let world = model * vec4<f32>(in.position, 1.0);
    out.clip = globals.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(in.normal, 0.0)).xyz;
    out.uv = in.uv;
    return out;
}

@vertex
fn vs_skinned(in: VsInSkinned, inst: InstanceIn) -> VsOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    var skinned = vec3<f32>(0.0);
    var skinned_normal = vec3<f32>(0.0);
    for (var k = 0u; k < 4u; k = k + 1u) {
        let w = in.bone_weights[k];
        if (w == 0.0) {
            continue;
        }
        let m = bones[in.bone_indices[k]];
        skinned = skinned + (m * vec4<f32>(in.position, 1.0)).xyz * w;
        skinned_normal = skinned_normal + (m * vec4<f32>(in.normal, 0.0)).xyz * w;
    }
    var out: VsOut;
    let world = model * vec4<f32>(skinned, 1.0);
    out.clip = globals.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(skinned_normal, 0.0)).xyz;
    out.uv = in.uv;
    return out;
}

fn shadow_factor(world: vec3<f32>) -> f32 {
    if (globals.shadow.z < 0.5) {
        return 1.0;
    }
    let clip = globals.light_view * vec4<f32>(world, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        return 1.0;
    }
    let depth = ndc.z - globals.shadow.y;
    let texel = globals.shadow.x;
    var lit = 0.0;
    for (var y = -1; y <= 1; y = y + 1) {
        for (var x = -1; x <= 1; x = x + 1) {
            let offset = vec2<f32>(f32(x), f32(y)) * texel;
            lit = lit + textureSampleCompare(shadow_map, shadow_sampler, uv + offset, depth);
        }
    }
    return lit / 9.0;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let base = mat.tint * textureSample(base_tex, base_sampler, in.uv);
    if (mat.params.x > 0.5 && base.a < mat.params.y) {
        discard;
    }

    if (mat.flags.x > 0.5) {
        let unlit_color = base.rgb + mat.emission.rgb;
        if (mat.emission.w > 0.5) {
            return vec4<f32>(unlit_color, base.a);
        }
        return vec4<f32>(unlit_color, 1.0);
    }

    let n = normalize(in.normal);
    let l = normalize(-globals.light_dir.xyz);
    let v = normalize(globals.cam_pos.xyz - in.world);

    let up = n.y * 0.5 + 0.5;
    let ambient = globals.params.x * mix(globals.params.z, 1.0, up);
    let ndl = max(dot(n, l), 0.0);
    let direct = ndl * globals.params.y * shadow_factor(in.world);

    let shininess = mix(4.0, 64.0, clamp(mat.params.w, 0.0, 1.0));
    let h = normalize(l + v);
    let spec = pow(max(dot(n, h), 0.0), shininess) * direct * 0.2;

    let color = base.rgb * (ambient + direct) + vec3<f32>(spec) + mat.emission.rgb;
    if (mat.emission.w > 0.5) {
        return vec4<f32>(color, base.a);
    }
    return vec4<f32>(color, 1.0);
}
