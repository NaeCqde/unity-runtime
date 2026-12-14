//! A playable third-person arena game built on [`unity_render_core`] and [`unity_render_gpu`].
//!
//! The world is procedural — floor, perimeter walls, obstacles, glowing collectible orbs and chasing enemies — assembled from the shared primitive meshes in [`world`]. Every dynamic object gets its own unique geometry id so it forms a single-instance batch that the game repositions each frame through [`unity_render_gpu::GpuScene::set_static_instance_model`] (or [`unity_render_gpu::GpuScene::set_skinned_model`] for an optional animated avatar), which is exactly what a game loop needs and what the renderer's instancing otherwise hides.
//!
//! The match rules live in [`game`] as pure state transitions so they are unit-testable without a GPU or a window; [`hud`] draws the score / timer / banner with a procedurally generated bitmap font; [`app`] owns the winit window loop (and an offscreen `--render-png` mode) that ties simulation, instance movement, camera follow and drawing together.
//!
//! Run it with `cargo run -p unity-render-game --release` (window) or add `-- --render-png out.png` for a headless still.

pub mod app;
pub mod game;
pub mod hud;
pub mod world;

pub use app::{run_offscreen, run_window};
pub use game::{GameState, Input};
pub use world::{build, DynamicObject, Handles, ARENA_HALF};
