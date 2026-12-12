// The fragment shader: sample the material's textures and shade the surface.
//
// Inputs: the world-space position, normal, tangent and uv from the vertex shader, and the
// material's textures. The shading follows the surface mode: opaque writes depth, cutout discards
// below an alpha cutoff, transparent blends with the backdrop.

struct FragmentInput {
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
};

struct FragmentOutput {
    @location(0) color: vec4<f32>,
}

@group(0) @binding(0) var main_texture: texture_2d<f32>;
@group(0) @binding(1) var main_sampler: sampler;

@fragment
fn main(input: FragmentInput) -> FragmentOutput {
    var out: FragmentOutput;
    // TODO: sample main_texture at uv, apply the normal map, shade with a simple light.
    out.color = textureSample(main_texture, main_sampler, input.uv);
    return out;
}