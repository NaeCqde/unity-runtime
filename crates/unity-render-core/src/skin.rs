//! The bone palette and the skinned vertex output.
//!
//! [`palette`] builds the bone palette — for each bone, `inverse bind pose × current bone matrix` —
//! that the GPU skinning shader multiplies vertex weights by. [`skin_cpu`] does the same skinning on
//! the CPU, which is what the headless PNG path and the unit tests use when there is no GPU.

use crate::model::RenderMesh;

/// Build the bone palette for `mesh` from its bind poses and the current bone transforms.
///
/// `poses` is indexed by bone and comes from [`crate::anim::sample`]. The palette is a flat list of
/// column-major 4x4 matrices, one per bone, ready for the shader's uniform or storage buffer.
pub fn palette(mesh: &RenderMesh, poses: &[[f32; 16]]) -> Vec<[f32; 16]> {
    let _ = (mesh, poses);
    todo!("inverse bind pose × bone matrix, per bone")
}

/// Skin `mesh`'s vertices on the CPU and return the transformed positions.
///
/// This is the fallback path for headless rendering and for the tests; the GPU path does the same
/// maths in the vertex shader. `palette` is the bone palette from [`palette`].
pub fn skin_cpu(mesh: &RenderMesh, palette: &[[f32; 16]]) -> Vec<[f32; 3]> {
    let _ = (mesh, palette);
    todo!("skinned positions on the CPU")
}