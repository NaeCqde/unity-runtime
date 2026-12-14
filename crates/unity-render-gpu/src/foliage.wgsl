// Terrain foliage: instanced detail grass and far tree billboards.
//
// One instanced draw per prototype (or prototype part). The vertex stream
// is either the crossed-quad geometry (two unit quads anchored at the
// base, the second marked by position.z = 1) or an authored prototype
// mesh part (position + UV). The instance stream carries a model matrix,
// a colour, and params: x = mode, y = width, z = height, w = alpha
// cutoff.
//
// Modes: 0 = vertical camera-facing billboard, 1 = crossed quads,
// 2 = prototype mesh, 3 = procedural grass tuft (no texture),
// 4 = procedural tree silhouette (no billboard texture).
//
// Lighting is deliberately cheap: ambient plus the key directional with
// an up normal, the approximation Unity's own grass/billboard shaders
// make. Fog matches the mesh and mirror shaders.

struct FoliageUniform {
    view_proj: mat4x4<f32>,
    // xyz: camera right (world), w unused.
    cam_right: vec4<f32>,
    // xyz: world up for billboards, w unused.
    cam_up: vec4<f32>,
    // xyz: eye position, w unused.
    eye: vec4<f32>,
    // rgb: ambient colour, w unused.
    ambient: vec4<f32>,
    // xyz: direction the key light shines along, w unused.
    key_dir: vec4<f32>,
    // rgb: key light colour times intensity, w unused.
    key_color: vec4<f32>,
    // rgb: fog colour, w: fog enabled.
    fog_color: vec4<f32>,
    // x: density, y: linear start, z: linear end, w: mode.
    fog_params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> foliage: FoliageUniform;
@group(1) @binding(0) var foliage_tex: texture_2d<f32>;
@group(1) @binding(1) var foliage_sampler: sampler;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) model0: vec4<f32>,
    @location(3) model1: vec4<f32>,
    @location(4) model2: vec4<f32>,
    @location(5) model3: vec4<f32>,
    @location(6) color: vec4<f32>,
    // x: mode, y: width, z: height, w: alpha cutoff.
    @location(7) params: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world_pos: vec3<f32>,
    // x: mode, y: alpha cutoff.
    @location(3) params: vec2<f32>,
};

@vertex
fn vs_foliage(in: VsIn) -> VsOut {
    var out: VsOut;
    let model = mat4x4<f32>(in.model0, in.model1, in.model2, in.model3);
    let mode = i32(in.params.x + 0.5);
    let width = in.params.y;
    let height = in.params.z;
    var world: vec3<f32>;
    if (mode == 2) {
        // Prototype mesh: the model matrix carries placement, yaw and
        // the width/height scale.
        world = (model * vec4<f32>(in.position, 1.0)).xyz;
    } else if (mode == 1) {
        // Crossed quads: the second quad (position.z = 1) turns 90
        // degrees around the base; the model matrix carries the terrain
        // transform, placement and yaw.
        var local = vec3<f32>(in.position.x * width, in.position.y * height, 0.0);
        if (in.position.z > 0.5) {
            local = vec3<f32>(0.0, in.position.y * height, in.position.x * width);
        }
        world = (model * vec4<f32>(local, 1.0)).xyz;
    } else {
        // Vertical billboard anchored at the model translation (the
        // instance base): upright whatever the camera pitch, facing the
        // eye horizontally.
        let base = in.model3.xyz;
        let up = normalize(foliage.cam_up.xyz + vec3<f32>(0.0, 1e-6, 0.0));
        let to_eye = foliage.eye.xyz - base;
        var right = cross(up, to_eye);
        if (length(right) < 1e-5) {
            right = foliage.cam_right.xyz;
        } else {
            right = normalize(right);
        }
        world = base + right * (in.position.x * width) + up * (in.position.y * height);
    }
    out.clip = foliage.view_proj * vec4<f32>(world, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.world_pos = world;
    out.params = vec2<f32>(in.params.x, in.params.w);
    return out;
}

fn grass_tuft_alpha(uv: vec2<f32>) -> f32 {
    // Five tapered blades fanning from the base centre.
    var alpha = 0.0;
    for (var i = 0; i < 5; i++) {
        let t = f32(i) / 4.0;
        let lean = (t - 0.5) * 0.7;
        let blade_height = 0.72 + 0.28 * (1.0 - abs(t - 0.5) * 2.0);
        if (uv.y <= blade_height) {
            let centre = 0.5 + lean * uv.y;
            let half_width = 0.035 * (1.0 - uv.y / blade_height) + 0.004;
            if (abs(uv.x - centre) < half_width) {
                alpha = 1.0;
            }
        }
    }
    return alpha;
}

fn tree_silhouette_alpha(uv: vec2<f32>) -> f32 {
    // An elliptical canopy over a straight trunk: the fallback when a
    // tree prototype carries no authored billboard texture and its mesh
    // could not be baked into one.
    let canopy = (uv - vec2<f32>(0.5, 0.68)) / vec2<f32>(0.44, 0.31);
    var alpha = select(0.0, 1.0, dot(canopy, canopy) <= 1.0);
    if (uv.y <= 0.48 && abs(uv.x - 0.5) < 0.045) {
        alpha = 1.0;
    }
    return alpha;
}

@fragment
fn fs_foliage(in: VsOut) -> @location(0) vec4<f32> {
    let mode = i32(in.params.x + 0.5);
    var albedo: vec4<f32>;
    if (mode == 3) {
        albedo = vec4<f32>(in.color.rgb, grass_tuft_alpha(in.uv) * in.color.a);
    } else if (mode == 4) {
        albedo = vec4<f32>(in.color.rgb, tree_silhouette_alpha(in.uv) * in.color.a);
    } else {
        albedo = textureSample(foliage_tex, foliage_sampler, in.uv) * in.color;
    }
    if (albedo.a < in.params.y) {
        discard;
    }
    // Up-normal lighting: ambient plus the key directional, the cheap
    // approximation foliage shaders make so cards do not shade by their
    // facing.
    let ndl = max(dot(vec3<f32>(0.0, 1.0, 0.0), -foliage.key_dir.xyz), 0.0);
    var color = albedo.rgb * (foliage.ambient.rgb + foliage.key_color.rgb * (0.35 + 0.65 * ndl));
    let dist = length(in.world_pos - foliage.eye.xyz);
    if (foliage.fog_color.w > 0.5) {
        let fog_mode = foliage.fog_params.w;
        var factor = 0.0;
        if (fog_mode < 1.5) {
            factor = clamp((dist - foliage.fog_params.y)
                / max(foliage.fog_params.z - foliage.fog_params.y, 1e-4), 0.0, 1.0);
        } else if (fog_mode < 2.5) {
            factor = 1.0 - exp(-foliage.fog_params.x * dist);
        } else {
            let d = dist * foliage.fog_params.x;
            factor = 1.0 - exp(-d * d);
        }
        color = mix(color, foliage.fog_color.rgb, clamp(factor, 0.0, 1.0));
    }
    return vec4<f32>(color, albedo.a);
}
