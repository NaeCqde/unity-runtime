//! Minimal driver for the hidden-mesh backend selection, so the
//! compile-time backend features (`backend-cpu` / `backend-gpu`) can
//! be size-measured on a binary that actually links the code:
//!
//! ```text
//! cargo build --profile release-size -p unity-render-gpu \
//!   --example hidden_mesh_backend --no-default-features \
//!   --features hidden-mesh-close-gpu,backend-cpu
//! ```

use unity_render_core::lightweight::HiddenMeshCloseOptions;
use unity_render_core::model::RenderMesh;
use unity_render_gpu::{
    close_hidden_mesh_with_backend, HiddenMeshBackend, CPU_BACKEND_COMPILED, GPU_BACKEND_COMPILED,
};

fn main() {
    let backend = match std::env::args().nth(1).as_deref() {
        Some("cpu") => HiddenMeshBackend::Cpu,
        Some("gpu") => HiddenMeshBackend::Gpu,
        Some("npu") => HiddenMeshBackend::Npu,
        _ => HiddenMeshBackend::Auto,
    };
    let mut mesh = RenderMesh::default();
    let outcome =
        close_hidden_mesh_with_backend(&mut mesh, &[], HiddenMeshCloseOptions::default(), backend);
    println!(
        "cpu_compiled={CPU_BACKEND_COMPILED} gpu_compiled={GPU_BACKEND_COMPILED} used={:?} warning={:?}",
        outcome.backend_used, outcome.warning
    );
}
