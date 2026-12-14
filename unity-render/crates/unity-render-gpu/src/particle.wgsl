// ParticleSystem billboards / stretched billboards / instanced meshes:
// one instanced draw per system, evaluated per frame by unity-scene's
// deterministic simulation. The instance stream carries centre, size,
// Euler rotation, colour and velocity; the vertex stream is the unit quad
// (billboard modes) or the authored mesh (mesh mode).
//
// Render modes (instance `params.x`): 0 billboard, 1 stretched billboard,
// 2 horizontal billboard, 3 vertical billboard, 4 mesh.

struct ParticleUniform {
    view_proj: mat4x4<f32>,
    // xyz: camera right (world), w: proj_y (1 / tan(fov_y / 2)).
    cam_right: vec4<f32>,
    // xyz: camera up (world), w: viewport height in pixels.
    cam_up: vec4<f32>,
    // xyz: camera forward (world), w unused.
    cam_forward: vec4<f32>,
    // xyz: eye position, w unused.
    eye: vec4<f32>,
};

@group(0) @binding(0) var<uniform> particle: ParticleUniform;
@group(1) @binding(0) var particle_tex: texture_2d<f32>;
@group(1) @binding(1) var particle_sampler: sampler;

struct VsIn {
    // Quad corner in -0.5..0.5 (billboard modes) or mesh position.
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) center: vec3<f32>,
    @location(3) size: vec3<f32>,
    @location(4) rotation: vec3<f32>,
    @location(5) color: vec4<f32>,
    @location(6) velocity: vec3<f32>,
    // x: render mode, y: velocity scale, z: length scale, w: min size.
    @location(7) params: vec4<f32>,
    // x: max size, y: pivot x, z: pivot y, w unused.
    @location(8) params2: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

fn rotate_euler(v: vec3<f32>, euler: vec3<f32>) -> vec3<f32> {
    // XYZ intrinsic order, matching the CPU evaluation.
    let cx = cos(euler.x);
    let sx = sin(euler.x);
    let cy = cos(euler.y);
    let sy = sin(euler.y);
    let cz = cos(euler.z);
    let sz = sin(euler.z);
    var p = vec3<f32>(v.x, cx * v.y - sx * v.z, sx * v.y + cx * v.z);
    p = vec3<f32>(cy * p.x + sy * p.z, p.y, -sy * p.x + cy * p.z);
    p = vec3<f32>(cz * p.x - sz * p.y, sz * p.x + cz * p.y, p.z);
    return p;
}

@vertex
fn vs_particle(in: VsIn) -> VsOut {
    var out: VsOut;
    let mode = i32(in.params.x + 0.5);

    // Viewport-fraction size clamp (Unity min/max particle size): the
    // projected height fraction is size * proj_y / (2 * distance).
    var size = in.size;
    let dist = max(length(in.center - particle.eye.xyz), 1e-4);
    let proj_y = particle.cam_right.w;
    if (proj_y > 0.0) {
        let fraction = abs(size.y) * proj_y / (2.0 * dist);
        var clamp_scale = 1.0;
        let max_size = in.params2.x;
        let min_size = in.params.w;
        if (max_size > 0.0 && fraction > max_size) {
            clamp_scale = max_size / fraction;
        } else if (min_size > 0.0 && fraction < min_size && fraction > 0.0) {
            clamp_scale = min_size / fraction;
        }
        size = size * clamp_scale;
    }

    var world: vec3<f32>;
    if (mode == 4) {
        // Mesh mode: authored geometry scaled, rotated, translated.
        let local = rotate_euler(in.position * size, in.rotation);
        world = in.center + local;
    } else {
        // Billboard corner, pivot-shifted and rolled.
        var corner = in.position.xy - vec2<f32>(in.params2.y, in.params2.z);
        let roll = in.rotation.z;
        let cr = cos(roll);
        let sr = sin(roll);
        corner = vec2<f32>(cr * corner.x - sr * corner.y, sr * corner.x + cr * corner.y);

        var right: vec3<f32>;
        var up: vec3<f32>;
        var extent = size.xy;
        if (mode == 2) {
            // Horizontal: lying in the XZ plane.
            right = vec3<f32>(1.0, 0.0, 0.0);
            up = vec3<f32>(0.0, 0.0, -1.0);
        } else if (mode == 3) {
            // Vertical: upright, facing the camera horizontally.
            up = vec3<f32>(0.0, 1.0, 0.0);
            let fwd = particle.cam_forward.xyz;
            right = normalize(vec3<f32>(-fwd.z, 0.0, fwd.x) + vec3<f32>(1e-6, 0.0, 0.0));
        } else if (mode == 1) {
            // Stretched along the velocity projected into the camera plane.
            let fwd = particle.cam_forward.xyz;
            var axis = in.velocity - fwd * dot(in.velocity, fwd);
            let speed = length(in.velocity);
            if (length(axis) < 1e-5) {
                axis = particle.cam_up.xyz;
            } else {
                axis = normalize(axis);
            }
            up = axis;
            right = normalize(cross(up, fwd));
            // Length: authored size times length scale, plus the speed
            // term Unity's velocity scale adds.
            extent = vec2<f32>(
                size.x,
                size.y * in.params.z + speed * in.params.y,
            );
        } else {
            right = particle.cam_right.xyz;
            up = particle.cam_up.xyz;
        }
        world = in.center + right * corner.x * extent.x + up * corner.y * extent.y;
    }

    out.clip = particle.view_proj * vec4<f32>(world, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_particle(in: VsOut) -> @location(0) vec4<f32> {
    return in.color * textureSample(particle_tex, particle_sampler, in.uv);
}
