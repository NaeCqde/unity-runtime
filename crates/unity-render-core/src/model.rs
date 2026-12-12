//! The render-scene data model: the GPU-free description of everything the renderer draws.
//!
//! A [`RenderScene`] is the single output of every loader in [`crate::load`] and the single input
//! of the [`unity-render-gpu`] renderer. It holds the drawable meshes with their vertices,
//! submeshes and materials, the bone hierarchy, the animation clips and the camera framing.

/// One drawable object in the scene.
#[derive(Debug, Clone, Default)]
pub struct RenderMesh {
    /// The vertices, in the mesh's local space, as a flat `position, normal, tangent, uv` stream.
    pub vertex_data: Vec<f32>,
    /// The vertex count (the number of vertices, not the number of floats).
    pub vertex_count: u32,
    /// The index buffer, as 32-bit indices into `vertex_data`.
    pub indices: Vec<u32>,
    /// The submeshes (material slots) of this mesh.
    pub submeshes: Vec<SubMesh>,
    /// The bone hierarchy this mesh is skinned to, if it is skinned.
    pub bones: Vec<Bone>,
    /// The animation clips that drive `bones`, if any.
    pub animations: Vec<Animation>,
    /// The bind-pose bone matrices (the inverse of the bind-pose bone transforms), used by
    /// [`crate::skin`] to build the bone palette.
    pub bind_poses: Vec<[f32; 16]>,
}

/// One material slot of a mesh: a range of indices plus the material that draws them.
#[derive(Debug, Clone, Default)]
pub struct SubMesh {
    /// The index into the mesh's index buffer where this submesh starts.
    pub index_start: u32,
    /// The number of indices this submesh draws.
    pub index_count: u32,
    /// The index of the material in the scene's material list.
    pub material: usize,
}

/// A material: the surface description the renderer shades with.
#[derive(Debug, Clone, Default)]
pub struct Material {
    /// The base colour, linear RGBA.
    pub color: [f32; 4],
    /// The base-colour texture, if the material has one.
    pub main_texture: Option<usize>,
    /// The normal map, if any.
    pub normal_map: Option<usize>,
    /// The metallic-roughness or smoothness texture, if any.
    pub mask_map: Option<usize>,
    /// The emission texture, if any.
    pub emission_map: Option<usize>,
    /// Whether the surface is opaque, cutout or transparent.
    pub surface: Surface,
    /// The render queue, used to sort transparent surfaces.
    pub queue: i32,
    /// The material name, for debugging and for matching Unity's shader names.
    pub name: String,
}

/// How a surface is rasterised and blended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    /// Writes depth, no blending.
    #[default]
    Opaque,
    /// Writes depth, discards fragments below an alpha cutoff.
    Cutout,
    /// Blends with the backdrop, sorted back to front, no depth write.
    Transparent,
}

/// A texture: the pixels the renderer samples.
#[derive(Debug, Clone)]
pub struct Texture {
    /// The pixel width.
    pub width: u32,
    /// The pixel height.
    pub height: u32,
    /// The pixel data as 8-bit RGBA.
    pub data: Vec<u8>,
    /// The texture name, for debugging.
    pub name: String,
    /// Whether the texture is sRGB (colour) or linear (data such as normals and masks).
    pub srgb: bool,
}

/// One bone of a skeleton, in the hierarchy.
#[derive(Debug, Clone, Default)]
pub struct Bone {
    /// The parent bone's index, or `u32::MAX` for the root.
    pub parent: u32,
    /// The bone's name, for debugging and for matching animation curves.
    pub name: String,
    /// The bone's local transform in the bind pose (column-major 4x4).
    pub bind_local: [f32; 16],
}

/// An animation clip: a set of curves that drive bones over time.
#[derive(Debug, Clone, Default)]
pub struct Animation {
    /// The clip name, for debugging.
    pub name: String,
    /// The clip length in seconds.
    pub length: f32,
    /// The bone tracks this clip drives.
    pub tracks: Vec<BoneTrack>,
}

/// One bone's animated transform over a clip's time range.
#[derive(Debug, Clone, Default)]
pub struct BoneTrack {
    /// The index of the bone this track drives.
    pub bone: u32,
    /// The keyframe times, in seconds, ascending.
    pub times: Vec<f32>,
    /// The keyframe translations, one per time, as `x, y, z`.
    pub translations: Vec<[f32; 3]>,
    /// The keyframe rotations, one per time, as quaternions `x, y, z, w`.
    pub rotations: Vec<[f32; 4]>,
    /// The keyframe scales, one per time, as `x, y, z`.
    pub scales: Vec<[f32; 3]>,
}