// Lightweight shader (Lambert + Blinn-Phong + hemispheric ambient / light-probe SH +
// one reflection-probe cubemap fetch + cascaded directional
// shadow map with 2x2 PCF for soft shadows), with GPU instancing and GPU skinning. Shares the exact same bind-group layout as `sample.wgsl` so the
// renderer can switch between PBR and Lite at zero resource cost.
//
// This is the reproduction path's low-spec shader: it never runs Unity's own shader code, it spends
// at most [`LITE_MAX_LIGHTS`] scene lights per fragment with cheap distance attenuation, 2x2-PCF shadow
// sampling for spot/point extras, and no post-process pass at all. Heavy elements are gated by the
// renderer's quality tier before they ever reach this file.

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
    // x shadow-map slot (-1 = no shadow map this frame), y shadow strength,
    // z depth bias, w soft flag (-1 = casts nothing, 0 = hard, 1 = soft PCF).
    lights_shadow: array<vec4<f32>, 8>,
    // x normal bias in shadow texels, y shadow radius in world units
    // (`m_ShadowRadius`), z shadow near plane, w shadow far plane.
    lights_shadow2: array<vec4<f32>, 8>,
    // x light count, y spot shadow texel size, z point shadow texel size,
    // w positional shadows enabled.
    count_and_flags: vec4<f32>,
    // rgb fog colour at full density, w enabled flag.
    fog_color: vec4<f32>,
    // x density, y linear start, z linear end, w mode as float (0 none .. 4 exp2).
    fog_params: vec4<f32>,
};

struct Globals {
    view_proj: mat4x4<f32>,
    // One light view-projection per shadow cascade (array layer of the shadow map);
    // entries past shadow_params.x are unused.
    cascade_view_proj: array<mat4x4<f32>, 4>,
    cam_pos: vec4<f32>,
    // xyz = direction the key light shines along, w unused.
    light_dir: vec4<f32>,
    // x = ambient strength, y = key strength, z = ground ambient, w = unused.
    params: vec4<f32>,
    // x = shadow texel size (1/resolution), y = depth bias, z = shadows enabled,
    // w = shadow strength (Unity m_Strength).
    shadow: vec4<f32>,
    // x = cascade count, y = normal bias in shadow texels, z = soft (PCF) shadows,
    // w = PCF tap spacing in texels (widened by the key light's `m_ShadowAngle`).
    shadow_params: vec4<f32>,
    // rgb = key light colour times intensity, w unused.
    key_color: vec4<f32>,
    // View-distance upper bound of each cascade; a fragment picks the first cascade whose
    // bound covers its distance from the camera.
    cascade_splits: vec4<f32>,
    // World-space texel size of each cascade, for the normal-bias offset.
    cascade_texel: vec4<f32>,
    // One light view-projection per spot shadow-map slot; entries past the
    // assigned slots are unused (a light with no slot never samples).
    spot_shadow_view_proj: array<mat4x4<f32>, 4>,
    // Scene lights and fog; zero when the input carried none.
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
@group(3) @binding(0) var shadow_map: texture_depth_2d_array;
@group(3) @binding(1) var shadow_sampler: sampler_comparison;
// Spot shadow maps, one perspective depth layer per assigned slot.
@group(3) @binding(2) var spot_shadow_map: texture_depth_2d_array;
// Point shadow maps, six depth layers (cube faces) per assigned slot.
@group(3) @binding(3) var point_shadow_map: texture_depth_2d_array;

// The baked-lightmap page this draw samples. One bind group per atlas page; the disabled group
// (params.x = 0) is bound for unlightmapped meshes, the UI layer and quality tiers without
// lightmaps, so the branch below is uniform and costs nothing when off.
struct LightmapUniform {
    // x = enabled, y = directional (sample the dominant-direction texture), z = intensity,
    // w = shadow mask enabled (mixed lighting: the mask replaces the realtime cascade for
    // this lightmapped, i.e. static, receiver).
    params: vec4<f32>,
};
@group(4) @binding(0) var<uniform> lightmap: LightmapUniform;
@group(4) @binding(1) var lightmap_color: texture_2d<f32>;
@group(4) @binding(2) var lightmap_dir: texture_2d<f32>;
@group(4) @binding(3) var lightmap_sampler: sampler;
@group(4) @binding(4) var shadow_mask_tex: texture_2d<f32>;
// The reflection probe this draw samples: one bind group per probe, plus the disabled
// dummy (params.x = 0) bound for objects outside every probe box, the UI layer and
// quality tiers without probes, so the branch below is uniform and costs nothing when off.
struct ProbeUniform {
    // x = enabled, y = intensity, z = box projection, w = highest cubemap mip level.
    params: vec4<f32>,
    // xyz = capture position, w unused.
    probe_pos: vec4<f32>,
    // xyz = influence box minimum corner, w unused.
    box_min: vec4<f32>,
    // xyz = influence box maximum corner, w unused.
    box_max: vec4<f32>,
};
@group(5) @binding(0) var<uniform> probe: ProbeUniform;
@group(5) @binding(1) var probe_cube: texture_cube<f32>;
@group(5) @binding(2) var probe_sampler: sampler;

// Environment reflection from the bound probe along `reflect_dir`, box-projected onto the
// influence box when the probe asks for it (parallax correction: the sample direction is
// re-aimed from the capture point through where the reflection ray leaves the box).
// Returns w = 0 when no probe is bound, so the caller keeps its analytic environment term.
fn reflection_env(reflect_dir: vec3<f32>, world_pos: vec3<f32>, roughness: f32) -> vec4<f32> {
    if (probe.params.x < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    var dir = reflect_dir;
    if (probe.params.z > 0.5) {
        let safe_dir = reflect_dir + vec3<f32>(1e-6);
        let rb_max = (probe.box_max.xyz - world_pos) / safe_dir;
        let rb_min = (probe.box_min.xyz - world_pos) / safe_dir;
        let rb = select(rb_max, rb_min, reflect_dir > vec3<f32>(0.0));
        let fa = min(min(rb.x, rb.y), rb.z);
        if (fa > 0.0) {
            dir = world_pos + reflect_dir * fa - probe.probe_pos.xyz;
        }
    }
    let mip = clamp(roughness, 0.0, 1.0) * probe.params.w;
    let color = textureSampleLevel(probe_cube, probe_sampler, dir, mip).rgb;
    return vec4<f32>(color * probe.params.y, 1.0);
}


// Baked occlusion of the mixed key light at `lm_uv` (1 = lit, 0 = shadowed), or -1 when
// this draw has no shadow mask. The first mixed light's occlusion lives in the R channel.
fn shadow_mask_factor(lm_uv: vec2<f32>) -> f32 {
    if (lightmap.params.w < 0.5) {
        return -1.0;
    }
    return textureSample(shadow_mask_tex, lightmap_sampler, lm_uv).r;
}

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

struct InstanceIn {
    @location(6) model_0: vec4<f32>,
    @location(7) model_1: vec4<f32>,
    @location(8) model_2: vec4<f32>,
    @location(9) model_3: vec4<f32>,
    // xy scale, zw offset mapping uv2 into this instance's lightmap atlas page.
    @location(11) lightmap_st: vec4<f32>,
    // The object's packed light-probe SH (unity-scene evaluated it per object; the last
    // record's w is the enabled flag, 0 for an object with no probe).
    @location(12) sh0: vec4<f32>,
    @location(13) sh1: vec4<f32>,
    @location(14) sh2: vec4<f32>,
    @location(15) sh3: vec4<f32>,
    @location(16) sh4: vec4<f32>,
    @location(17) sh5: vec4<f32>,
    @location(18) sh6: vec4<f32>,
    // LOD cross-fade weight in x (1 = fully shown).
    @location(19) fade: vec4<f32>,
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
    @location(4) lightmap_uv: vec2<f32>,
    @location(5) sh0: vec4<f32>,
    @location(6) sh1: vec4<f32>,
    @location(7) sh2: vec4<f32>,
    @location(8) sh3: vec4<f32>,
    @location(9) sh4: vec4<f32>,
    @location(10) sh5: vec4<f32>,
    @location(11) sh6: vec4<f32>,
    @location(12) fade: f32,
};


// Baked light-probe irradiance for normal `n` from the packed per-instance SH records
// (the polynomial unity-scene's pack_sh prepares). Returns w = 0 when the object carries
// no probe, so the caller keeps its analytic ambient term.
fn light_probe_irradiance(in: VsOut, n: vec3<f32>) -> vec4<f32> {
    if (in.sh6.w < 0.5) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let vb = n.xyzz * n.yzzx;
    let vc = n.x * n.x - n.y * n.y;
    let x1 = vec3<f32>(dot(in.sh0, vec4<f32>(n, 1.0)), dot(in.sh1, vec4<f32>(n, 1.0)),
        dot(in.sh2, vec4<f32>(n, 1.0)));
    let x2 = vec3<f32>(dot(in.sh3, vb), dot(in.sh4, vb), dot(in.sh5, vb));
    return vec4<f32>(max(x1 + x2 + in.sh6.xyz * vc, vec3<f32>(0.0)), 1.0);
}

@vertex
fn vs_static(in: VsIn, inst: InstanceIn) -> VsOut {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    var out: VsOut;
    let world = model * vec4<f32>(in.position, 1.0);
    out.clip = globals.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(in.normal, 0.0)).xyz;
    out.uv = in.uv;
        out.lightmap_uv = in.uv2 * inst.lightmap_st.xy + inst.lightmap_st.zw;
    out.sh0 = inst.sh0;
    out.sh1 = inst.sh1;
    out.sh2 = inst.sh2;
    out.sh3 = inst.sh3;
    out.sh4 = inst.sh4;
    out.sh5 = inst.sh5;
    out.sh6 = inst.sh6;
    out.fade = inst.fade.x;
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
        out.lightmap_uv = in.uv2 * inst.lightmap_st.xy + inst.lightmap_st.zw;
    out.sh0 = inst.sh0;
    out.sh1 = inst.sh1;
    out.sh2 = inst.sh2;
    out.sh3 = inst.sh3;
    out.sh4 = inst.sh4;
    out.sh5 = inst.sh5;
    out.sh6 = inst.sh6;
    out.fade = inst.fade.x;
    return out;
}

// Shadow factor of the key directional light at `world`: 1 = lit, 0 = fully shadowed,
// scaled by the light's shadow strength. A lightmapped receiver with a shadow mask uses
// the baked occlusion instead of the realtime cascades (Unity's mixed lighting: static
// objects read the mask, dynamic objects read the shadow map).
fn shadow_factor(world: vec3<f32>, normal: vec3<f32>, lm_uv: vec2<f32>) -> f32 {
    if (globals.shadow.z < 0.5) {
        return 1.0;
    }
    let mask = shadow_mask_factor(lm_uv);
    if (mask >= 0.0) {
        return mix(1.0, clamp(mask, 0.0, 1.0), globals.shadow.w);
    }
    let count = i32(globals.shadow_params.x);
    if (count < 1) {
        return 1.0;
    }
    // Pick the first cascade whose view-distance bound covers this fragment.
    let dist = length(globals.cam_pos.xyz - world);
    var cascade = 0;
    for (var i = 1; i < count; i = i + 1) {
        if (dist > globals.cascade_splits[i - 1]) {
            cascade = i;
        }
    }
    // Normal bias: lift the receiver along its normal by a few shadow texels so a surface
    // does not shadow itself at grazing angles.
    let biased = world + normal * (globals.shadow_params.y * globals.cascade_texel[cascade]);
    let clip = globals.cascade_view_proj[cascade] * vec4<f32>(biased, 1.0);
    let ndc = clip.xyz / clip.w;
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
        return 1.0;
    }
    let depth = ndc.z - globals.shadow.y;
    let texel = globals.shadow.x;
    var lit = 0.0;
    if (globals.shadow_params.z > 0.5) {
        // Soft shadows on the lite path: 2x2 PCF (four taps, half the PBR cost).
        for (var y = 0; y <= 1; y = y + 1) {
            for (var x = 0; x <= 1; x = x + 1) {
                let offset = (vec2<f32>(f32(x), f32(y)) - 0.5) * texel * globals.shadow_params.w;
                lit = lit + textureSampleCompare(shadow_map, shadow_sampler, uv + offset, cascade, depth);
            }
        }
        lit = lit / 4.0;
    } else {
        // Hard shadows: a single comparison, as Unity's Hard mode does.
        lit = textureSampleCompare(shadow_map, shadow_sampler, uv, cascade, depth);
    }
    return mix(1.0, lit, globals.shadow.w);
}

// How many scene lights the lite path evaluates per fragment. The renderer caps the uploaded count
// to this as well at QualityTier::Low, so the loop bound and the buffer contents agree.
// Shadow factor of one extra spot/point light: 1 = lit, 0 = fully shadowed, scaled by
// the light's shadow strength. The renderer assigns shadow-map slots per frame by
// priority (intensity and camera distance) under the quality tier's cap; a light with
// no slot (slot < 0), a directional/rectangle light, and every light at the Low tier
// (count_and_flags.w = 0) return 1 without sampling. Spot lights sample their 2D
// perspective shadow map; point lights sample the six-face array (one layer per cube
// face, selected by the dominant axis of the receiver direction). Soft shadows PCF
// 2x2 with a tap spacing widened by the authored shadow radius (`m_ShadowRadius`, in
// world units at the receiver) up to two and a half texels; hard shadows take
// one tap. The lite path spends 2x2 taps where the PBR path spends 3x3.
fn positional_shadow_factor(i: u32, world: vec3<f32>, normal: vec3<f32>) -> f32 {
    if (globals.world.count_and_flags.w < 0.5) {
        return 1.0;
    }
    let shadow_meta = globals.world.lights_shadow[i];
    let slot = i32(shadow_meta.x);
    if (slot < 0) {
        return 1.0;
    }
    let kind = globals.world.lights_pos[i].w;
    let lp = globals.world.lights_pos[i].xyz;
    let meta2 = globals.world.lights_shadow2[i];
    let dist = length(world - lp);
    var texel = globals.world.count_and_flags.y;
    var texel_world = 2.0 * dist * tan(globals.world.lights_cone[i].x * 0.5) * texel;
    if (kind > 1.5) {
        texel = globals.world.count_and_flags.z;
        texel_world = 2.0 * dist * texel;
    }
    // Normal bias in shadow texels, converted to world units at this distance.
    let biased = world + normal * (meta2.x * texel_world);
    var uv = vec2<f32>(0.5);
    var layer = slot;
    var depth = 0.0;
    if (kind < 0.5) {
        let clip = globals.spot_shadow_view_proj[slot] * vec4<f32>(biased, 1.0);
        if (clip.w <= 0.0) {
            return 1.0;
        }
        let ndc = clip.xyz / clip.w;
        uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
        if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || ndc.z < 0.0 || ndc.z > 1.0) {
            return 1.0;
        }
        depth = ndc.z - shadow_meta.z;
    } else if (kind > 1.5 && kind < 2.5) {
        let d = biased - lp;
        let ad = abs(d);
        var face = 0;
        var face_dir = vec3<f32>(1.0, 0.0, 0.0);
        var face_x = vec3<f32>(0.0, 0.0, 1.0);
        var face_y = vec3<f32>(0.0, 1.0, 0.0);
        if (ad.x >= ad.y && ad.x >= ad.z) {
            if (d.x < 0.0) {
                face = 1;
                face_dir = vec3<f32>(-1.0, 0.0, 0.0);
                face_x = vec3<f32>(0.0, 0.0, -1.0);
            }
        } else if (ad.y >= ad.z) {
            face_x = vec3<f32>(-1.0, 0.0, 0.0);
            if (d.y >= 0.0) {
                face = 2;
                face_dir = vec3<f32>(0.0, 1.0, 0.0);
                face_y = vec3<f32>(0.0, 0.0, -1.0);
            } else {
                face = 3;
                face_dir = vec3<f32>(0.0, -1.0, 0.0);
                face_y = vec3<f32>(0.0, 0.0, 1.0);
            }
        } else if (d.z >= 0.0) {
            face = 4;
            face_dir = vec3<f32>(0.0, 0.0, 1.0);
            face_x = vec3<f32>(-1.0, 0.0, 0.0);
        } else {
            face = 5;
            face_dir = vec3<f32>(0.0, 0.0, -1.0);
            face_x = vec3<f32>(1.0, 0.0, 0.0);
        }
        let axial = dot(d, face_dir);
        if (axial < meta2.z || axial > meta2.w) {
            return 1.0;
        }
        uv = vec2<f32>(0.5 + 0.5 * dot(d, face_x) / axial, 0.5 - 0.5 * dot(d, face_y) / axial);
        layer = slot * 6 + face;
        // Perspective depth of the receiver along this face, matching the
        // projection the shadow pass rendered with (near = meta2.z, far = meta2.w).
        depth = meta2.w / (meta2.w - meta2.z)
            - meta2.w * meta2.z / ((meta2.w - meta2.z) * axial) - shadow_meta.z;
    } else {
        return 1.0;
    }
    var lit = 0.0;
    if (shadow_meta.w > 0.5) {
        let spacing = clamp(max(1.0, meta2.y / max(texel_world, 1e-6)), 1.0, 2.5);
        for (var y = 0; y <= 1; y = y + 1) {
            for (var x = 0; x <= 1; x = x + 1) {
                let offset = (vec2<f32>(f32(x), f32(y)) - 0.5) * texel * spacing;
                let tap_uv = clamp(uv + offset, vec2<f32>(texel), vec2<f32>(1.0 - texel));
                if (kind < 0.5) {
                    lit = lit + textureSampleCompare(spot_shadow_map, shadow_sampler, tap_uv, layer, depth);
                } else {
                    lit = lit + textureSampleCompare(point_shadow_map, shadow_sampler, tap_uv, layer, depth);
                }
            }
        }
        lit = lit / 4.0;
    } else if (kind < 0.5) {
        lit = textureSampleCompare(spot_shadow_map, shadow_sampler, uv, layer, depth);
    } else {
        lit = textureSampleCompare(point_shadow_map, shadow_sampler, uv, layer, depth);
    }
    return mix(1.0, lit, clamp(shadow_meta.y, 0.0, 1.0));
}

const LITE_MAX_LIGHTS: u32 = 2u;

/// Cheap diffuse plus Blinn-Phong specular from up to [`LITE_MAX_LIGHTS`] scene lights.
///
/// Deliberately cheaper than `sample.wgsl`'s loop: a 2x2-PCF shadow term for spot/point extras, no normal maps,
/// no energy compensation, and a linear-by-range falloff instead of an inverse-square one. Kind flags
/// match WorldGlobals: 0 spot, 1 directional, 2 point, 3 rectangle (treated as point here).
fn scene_lights(world_pos: vec3<f32>, n: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    let count = min(u32(globals.world.count_and_flags.x), LITE_MAX_LIGHTS);
    var acc = vec3<f32>(0.0);
    for (var i = 0u; i < count; i++) {
        let kind = globals.world.lights_pos[i].w;
        let lp = globals.world.lights_pos[i].xyz;
        let radiance = globals.world.lights_color[i];
        let range = radiance.w;
        var attenuation = 1.0;
        var l_dir = vec3<f32>(0.0);

        if (kind > 0.5 && kind < 1.5) {
            // Directional: forward axis points along the light's travel direction.
            l_dir = normalize(-globals.world.lights_forward[i].xyz);
        } else {
            // Point / spot / rectangle all fall off from their position; a zero range means unlimited.
            let to_light = lp - world_pos;
            let dist = length(to_light);
            l_dir = to_light / max(dist, 1e-4);
            if (range > 0.0) {
                attenuation = clamp(1.0 - dist / range, 0.0, 1.0);
                attenuation = attenuation * attenuation;
            }
            if (kind < 0.5) {
                // Spot cone: full inside the inner angle, fading to zero at the outer angle.
                let axis = normalize(globals.world.lights_forward[i].xyz);
                let cos_angle = dot(-l_dir, axis);
                let outer_cos = cos(globals.world.lights_cone[i].x);
                let inner_cos = cos(globals.world.lights_cone[i].y);
                let cone = smoothstep(outer_cos, inner_cos, cos_angle);
                attenuation = attenuation * cone;
            }
        }

        let ndl = max(dot(n, l_dir), 0.0);
        if (ndl <= 0.0 || attenuation <= 0.0) {
            continue;
        }
        attenuation *= positional_shadow_factor(i, world_pos, n);
        let h = normalize(l_dir + v);
        let shininess = mix(4.0, 64.0, clamp(mat.params.w, 0.0, 1.0));
        let spec = pow(max(dot(n, h), 0.0), shininess) * 0.2;
        acc = acc + radiance.rgb * attenuation * (ndl + spec);
    }
    return acc;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    // Authored LODGroup cross-fade: opaque surfaces dither by screen position
    // (Unity's cross-fade), transparent ones fade by alpha below.
    if (in.fade < 0.999 && mat.emission.w < 0.5) {
        let hash = fract(sin(dot(floor(in.clip.xy), vec2<f32>(12.9898, 78.233))) * 43758.5453);
        if (hash > in.fade) {
            discard;
        }
    }
    var base = mat.tint * textureSample(base_tex, base_sampler, in.uv);
    base.a = base.a * in.fade;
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
    let direct = globals.key_color.rgb
        * (ndl * globals.params.y * shadow_factor(in.world, n, in.lightmap_uv));

    let shininess = mix(4.0, 64.0, clamp(mat.params.w, 0.0, 1.0));
    let h = normalize(l + v);
    let spec = direct * (pow(max(dot(n, h), 0.0), shininess) * 0.2);

    // The key light stays shadowed and analytic; scene lights add on top with their own
    // 2x2-PCF spot/point shadow term when the tier assigns them a slot (never at Low).
    let extra = scene_lights(in.world, n, v);
    // Baked light replaces the hemispheric ambient term (it is the indirect light, measured
    // instead of guessed); the analytic direct terms stay, which is Unity's mixed-lighting
    // arrangement. Unlightmapped draws keep the ambient scalar exactly as before.
    let baked = baked_light(n, in.lightmap_uv);
    // A dynamic object (no lightmap) takes its indirect light from the light probes
    // instead of the guessed gradient; a lightmapped object keeps its baked page.
    let probe_irr = light_probe_irradiance(in, n);
    var indirect = vec3<f32>(ambient);
    if (baked.w > 0.5) {
        indirect = baked.rgb;
    } else if (probe_irr.w > 0.5) {
        indirect = probe_irr.rgb;
    }
    // One reflection-probe cubemap fetch for environment specular, scaled by smoothness;
    // the disabled dummy (Low tier, no probe) returns w = 0 and costs nothing.
    let env = reflection_env(reflect(-v, n), in.world, 1.0 - clamp(mat.params.w, 0.0, 1.0));
    let env_term = env.rgb * (0.05 + 0.45 * clamp(mat.params.w, 0.0, 1.0)) * env.w;
    let color = base.rgb * (indirect + direct + extra) + spec + env_term + mat.emission.rgb;
    if (mat.emission.w > 0.5) {
        return vec4<f32>(color, base.a);
    }
    return vec4<f32>(color, 1.0);
}
