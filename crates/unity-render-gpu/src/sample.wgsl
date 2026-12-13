// Physically based material shader (metallic-roughness GGX, normal map, mask map, HDR emission,
// 3x3 PCF shadow map) with GPU instancing for static meshes and GPU skinning for skeletal meshes.
//
// The same vertex entry points also drive the depth-only shadow pass.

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
    // x = ambient strength, y = key strength, z = ground ambient, w = unused.
    params: vec4<f32>,
    // x = shadow texel size, y = depth bias, z = shadows enabled, w = unused.
    shadow: vec4<f32>,
    // Scene lights and fog; zero when the input carried none.
    world: WorldGlobals,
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

// The baked-lightmap page this draw samples. One bind group per atlas page; the disabled group
// (params.x = 0) is bound for unlightmapped meshes, the UI layer and quality tiers without
// lightmaps, so the branch below is uniform and costs nothing when off.
struct LightmapUniform {
    // x = enabled, y = directional (sample the dominant-direction texture), z = intensity, w unused.
    params: vec4<f32>,
};
@group(4) @binding(0) var<uniform> lightmap: LightmapUniform;
@group(4) @binding(1) var lightmap_color: texture_2d<f32>;
@group(4) @binding(2) var lightmap_dir: texture_2d<f32>;
@group(4) @binding(3) var lightmap_sampler: sampler;

// Baked irradiance at `lm_uv`, with the dominant-direction correction Unity applies in
// CombinedDirectional mode: half-Lambert against the stored direction, divided by the stored
// magnitude so a flat surface keeps the colour page's value. Returns w = 0 when lightmaps are
// off for this draw, so the caller keeps its analytic ambient term instead.
fn baked_light(n: vec3<f32>, lm_uv: vec2<f32>) -> vec4<f32> {
    if (lightmap.params.x < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    var color = textureSample(lightmap_color, lightmap_sampler, lm_uv).rgb * lightmap.params.z;
    if (lightmap.params.y > 0.5) {
        let dir_tex = textureSample(lightmap_dir, lightmap_sampler, lm_uv);
        let half_lambert = dot(n, dir_tex.xyz - vec3<f32>(0.5)) + 0.5;
        color = color * half_lambert / max(dir_tex.w, 1e-4);
    }
    return vec4<f32>(color, 1.0);
}

const PI: f32 = 3.14159265;

struct InstanceIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
    // xy scale, zw offset mapping uv2 into this instance's lightmap atlas page.
    @location(11) lightmap_st: vec4<f32>,
};

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
    // The second UV set (lightmap UVs); zeros for meshes that carry none.
    @location(10) uv2: vec2<f32>,
};

struct VsInSkinned {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) bone_indices: vec4<u32>,
    @location(5) bone_weights: vec4<f32>,
    @location(10) uv2: vec2<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) world: vec3<f32>,
    @location(3) tangent: vec3<f32>,
    @location(4) lightmap_uv: vec2<f32>,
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
    out.lightmap_uv = in.uv2 * inst.lightmap_st.xy + inst.lightmap_st.zw;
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
    out.lightmap_uv = in.uv2 * inst.lightmap_st.xy + inst.lightmap_st.zw;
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
    // Baked light replaces the hemispheric ambient diffuse (measured indirect light instead of
    // the guessed gradient, normal-mapped n included for the directional correction); the
    // environment specular approximation and the analytic direct terms stay, as in Unity's
    // mixed lighting. Unlightmapped draws keep the gradient exactly as before.
    let baked = baked_light(n, in.lightmap_uv);
    let indirect = select(vec3<f32>(ambient_light), baked.rgb, baked.w > 0.5);
    let ambient = diffuse_color * indirect + env_spec * ambient_light * 2.0;

    var color = direct + ambient + emission;

    // Extra scene lights beyond the key light: point and spot with range attenuation and cone falloff,
    // plus any directional light the scene itself carries. Skipped entirely when the input had none.
    let light_count = u32(globals.world.count_and_flags.x);
    for (var i = 0u; i < light_count && i < 8u; i++) {
        let kind = globals.world.lights_pos[i].w;
        let lp = globals.world.lights_pos[i].xyz;
        let lc = globals.world.lights_color[i];
        let range = lc.w;
        var atten = 1.0;
        var dir_to_light = vec3<f32>(0.0);
        if (kind > 0.5 && kind < 1.5) {
            // A second directional light: same treatment as the key light but without its own direction.
            dir_to_light = normalize(-globals.light_dir.xyz);
        } else {
            let to_light = lp - in.world;
            let dist = length(to_light);
            dir_to_light = to_light / max(dist, 1e-4);
            if (range > 0.0) {
                atten = clamp(1.0 - dist / range, 0.0, 1.0);
                atten = atten * atten;
            } else {
                atten = 1.0 / (1.0 + dist * dist * 0.02);
            }
            if (kind < 0.5) {
                // Spot cone: full intensity inside the inner angle, fading to zero at the outer angle.
                let fwd = globals.world.lights_forward[i].xyz;
                let cos_angle = dot(-dir_to_light, fwd);
                let cos_outer = cos(globals.world.lights_cone[i].x * 0.5);
                let cos_inner = cos(globals.world.lights_cone[i].y * 0.5);
                atten *= smoothstep(cos_outer, cos_inner, cos_angle);
            }
        }
        let n_dot_l2 = max(dot(n, dir_to_light), 0.0);
        if (n_dot_l2 <= 0.0 || atten <= 0.0) {
            continue;
        }
        let h2 = normalize(dir_to_light + v);
        let n_dot_h2 = max(dot(n, h2), 0.0);
        let f2 = fresnel_schlick(max(dot(h2, v), 0.0), f0);
        let spec2 = distribution_ggx(n_dot_h2, rough) * geometry_smith(n_dot_v, n_dot_l2, rough)
            * f2 / max(4.0 * n_dot_v * n_dot_l2, 1e-4);
        let kd2 = vec3<f32>(1.0) - f2;
        color += (kd2 * diffuse_color / PI + spec2) * lc.rgb * atten * n_dot_l2;
    }

    // Distance fog in the mode the scene's RenderSettings asked for.
    if (globals.world.fog_color.w > 0.5) {
        let dist = length(globals.cam_pos.xyz - in.world);
        var factor = 0.0;
        let mode = globals.world.fog_params.w;
        if (mode < 1.5 && mode > 0.5) {
            // Linear between start and end.
            factor = clamp((dist - globals.world.fog_params.y)
                / max(globals.world.fog_params.z - globals.world.fog_params.y, 1e-4), 0.0, 1.0);
        } else if (mode > 1.5) {
            // Exponential in distance, squared for exp2.
            let d = dist * globals.world.fog_params.x;
            factor = 1.0 - exp(-(d * d) * select(0.6931, 1.0, mode > 2.5));
        }
        color = mix(color, globals.world.fog_color.rgb, clamp(factor, 0.0, 1.0));
    }

    if (mat.emission.w > 0.5) {
        return vec4<f32>(color, base.a);
    }
    return vec4<f32>(color, 1.0);
}
