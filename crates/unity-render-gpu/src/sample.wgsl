// Physically based material shader (metallic-roughness GGX, normal map, mask map, HDR emission,
// 3x3 PCF shadow map) with GPU instancing for static meshes and GPU skinning for skeletal meshes.
//
// The same vertex entry points also drive the depth-only shadow pass.

struct Globals {
    view_proj: mat4x4<f32>,
    light_view: mat4x4<f32>,
    cam_pos: vec4<f32>,
    light_dir: vec4<f32>,
    // x = ambient strength, y = key strength, z = ground ambient, w = unused.
    params: vec4<f32>,
    // x = shadow texel size, y = depth bias, z = shadows enabled, w = unused.
    shadow: vec4<f32>,
};

// Material parameters shared across every instance using the same material.
struct MaterialUniform {
    tint: vec4<f32>,
    // x = cutout (1 when alpha cutoff applies), y = alpha cutoff, z = metallic, w = smoothness.
    params: vec4<f32>,
    // rgb = HDR emission colour, w = transparent (1 when the surface blends).
    emission: vec4<f32>,
    // x = unlit (1 bypasses lighting and shadows, e.g. 3D UI panels), yzw = unused.
    flags: vec4<f32>,
};

@group(0) @binding(0) var<uniform> globals: Globals;
@group(1) @binding(0) var<uniform> mat: MaterialUniform;
@group(1) @binding(1) var base_tex: texture_2d<f32>;
@group(1) @binding(2) var base_sampler: sampler;
@group(1) @binding(3) var normal_tex: texture_2d<f32>;
@group(1) @binding(4) var mask_tex: texture_2d<f32>;
@group(1) @binding(5) var emission_tex: texture_2d<f32>;
@group(2) @binding(0) var<storage, read> bones: array<mat4x4<f32>>;
@group(3) @binding(0) var shadow_map: texture_depth_2d;
@group(3) @binding(1) var shadow_sampler: sampler_comparison;

const PI: f32 = 3.14159265;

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
    @location(3) tangent: vec3<f32>,
};

@vertex
fn vs_static(in: VsIn, inst: InstanceIn) -> VsOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    var out: VsOut;
    let world = model * vec4<f32>(in.position, 1.0);
    out.clip = globals.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(in.normal, 0.0)).xyz;
    out.tangent = (model * vec4<f32>(in.tangent, 0.0)).xyz;
    out.uv = in.uv;
    return out;
}

@vertex
fn vs_skinned(in: VsInSkinned, inst: InstanceIn) -> VsOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    var skinned = vec3<f32>(0.0);
    var skinned_normal = vec3<f32>(0.0);
    var skinned_tangent = vec3<f32>(0.0);
    for (var k = 0u; k < 4u; k = k + 1u) {
        let w = in.bone_weights[k];
        if (w == 0.0) {
            continue;
        }
        let m = bones[in.bone_indices[k]];
        skinned = skinned + (m * vec4<f32>(in.position, 1.0)).xyz * w;
        skinned_normal = skinned_normal + (m * vec4<f32>(in.normal, 0.0)).xyz * w;
        skinned_tangent = skinned_tangent + (m * vec4<f32>(in.tangent, 0.0)).xyz * w;
    }
    var out: VsOut;
    let world = model * vec4<f32>(skinned, 1.0);
    out.clip = globals.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(skinned_normal, 0.0)).xyz;
    out.tangent = (model * vec4<f32>(skinned_tangent, 0.0)).xyz;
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

fn normal_from_map(in: VsOut) -> vec3<f32> {
    let n_len2 = dot(in.normal, in.normal);
    if (n_len2 < 1e-10) {
        return vec3<f32>(0.0, 1.0, 0.0);
    }
    let n = in.normal * inverseSqrt(n_len2);
    let sampled = textureSample(normal_tex, base_sampler, in.uv).xyz * 2.0 - 1.0;
    let t_ortho = in.tangent - n * dot(n, in.tangent);
    let t_len2 = dot(t_ortho, t_ortho);
    if (t_len2 < 1e-8) {
        return n;
    }
    let t = t_ortho * inverseSqrt(t_len2);
    let b = cross(n, t);
    return normalize(t * sampled.x + b * sampled.y + n * sampled.z);
}

fn distribution_ggx(n_dot_h: f32, rough: f32) -> f32 {
    let a = rough * rough;
    let a2 = a * a;
    let d = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    return a2 / max(PI * d * d, 1e-6);
}

fn geometry_smith(n_dot_v: f32, n_dot_l: f32, rough: f32) -> f32 {
    let r = rough + 1.0;
    let k = r * r / 8.0;
    let gv = n_dot_v / (n_dot_v * (1.0 - k) + k);
    let gl = n_dot_l / (n_dot_l * (1.0 - k) + k);
    return gv * gl;
}

fn fresnel_schlick(cos_theta: f32, f0: vec3<f32>) -> vec3<f32> {
    return f0 + (vec3<f32>(1.0) - f0) * pow(clamp(1.0 - cos_theta, 0.0, 1.0), 5.0);
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    let base = mat.tint * textureSample(base_tex, base_sampler, in.uv);
    if (mat.params.x > 0.5 && base.a < mat.params.y) {
        discard;
    }

    let emission = mat.emission.rgb * textureSample(emission_tex, base_sampler, in.uv).rgb;
    if (mat.flags.x > 0.5) {
        let unlit_color = base.rgb + emission;
        if (mat.emission.w > 0.5) {
            return vec4<f32>(unlit_color, base.a);
        }
        return vec4<f32>(unlit_color, 1.0);
    }

    let n = normal_from_map(in);
    let v = normalize(globals.cam_pos.xyz - in.world);
    let l = normalize(-globals.light_dir.xyz);
    let h = normalize(l + v);

    let mask = textureSample(mask_tex, base_sampler, in.uv);
    let metallic = clamp(mat.params.z * mask.r, 0.0, 1.0);
    let smoothness = clamp(mat.params.w * mask.a, 0.04, 1.0);
    let rough = clamp(1.0 - smoothness, 0.04, 1.0);

    let albedo = base.rgb;
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let diffuse_color = albedo * (1.0 - metallic);

    let n_dot_l = max(dot(n, l), 0.0);
    let n_dot_v = max(dot(n, v), 1e-4);
    let n_dot_h = max(dot(n, h), 0.0);

    let shadow = shadow_factor(in.world);
    let radiance = globals.params.y * shadow;
    let f = fresnel_schlick(max(dot(h, v), 0.0), f0);
    let specular = distribution_ggx(n_dot_h, rough) * geometry_smith(n_dot_v, n_dot_l, rough)
        * f / max(4.0 * n_dot_v * n_dot_l, 1e-4);
    let kd = vec3<f32>(1.0) - f;
    let direct = (kd * diffuse_color / PI + specular) * radiance * n_dot_l;

    let up = n.y * 0.5 + 0.5;
    let sky = globals.params.x;
    let ground = globals.params.x * globals.params.z;
    let ambient_light = mix(ground, sky, up);
    let env_spec = mix(f0, f0 * 0.35 + vec3<f32>(0.02), rough);
    let ambient = diffuse_color * ambient_light + env_spec * ambient_light * 2.0;

    let color = direct + ambient + emission;
    if (mat.emission.w > 0.5) {
        return vec4<f32>(color, base.a);
    }
    return vec4<f32>(color, 1.0);
}
