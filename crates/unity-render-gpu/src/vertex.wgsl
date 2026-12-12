// The vertex shader: skin the mesh with the bone palette and transform it to clip space.
//
// Inputs: the vertex stream (position, normal, tangent, uv), the skinning weights and bone indices,
// the bone palette, and the view-projection matrix. Outputs: clip-space position, world-space
// position and normal, tangent, and uv, for the fragment shader.

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) bone_indices: vec4<u32>,
    @location(5) bone_weights: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_position: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv: vec2<f32>,
};

@group(0) @binding(0) var<uniform> view_projection: mat4x4<f32>;
@group(0) @binding(1) var<storage, read> palette: array<mat4x4<f32>>;

@vertex
fn main(input: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    // TODO: skin with palette[bone_indices] weighted by bone_weights, then transform.
    out.clip_position = view_projection * vec4<f32>(input.position, 1.0);
    out.world_position = input.position;
    out.world_normal = input.normal;
    out.tangent = input.tangent;
    out.uv = input.uv;
    return out;
}