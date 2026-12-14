//! The per-frame evaluation layer of `unity-render`.
//!
//! [`unity_render_core`] loads any Unity input into a [`unity_render_core::RenderScene`] and owns the
//! scene's data model; this crate is everything that runs *per frame* on top of it: sampling animation
//! clips into bone transforms ([`anim`]), turning those poses into skinned vertex output ([`skin`]), and
//! running Unity's uGUI stack — layout solving, mesh tessellation into draw lists or world-space meshes,
//! hit-testing and glyph atlas building ([`ugui`]) — so the renderer only has to upload and draw.
//!
//! Particle simulation ([`particles`], behind the `world` feature) is a
//! deterministic function of system and time. Probe evaluation ([`probes`],
//! also `world`) lives here: which reflection
//! probe an object samples and what light-probe SH a dynamic object carries are per-object
//! CPU answers the renderer uploads, not shader work. Terrain evaluation ([`terrain`], also
//! `world`) turns a heightmap into chunked LOD meshes and places tree instances on it.
//!
//! Nothing here touches a GPU and nothing here parses a Unity file: parsing lives in the external
//! `unity-asset` crates next to the typed classes they describe, and the loaded scene lives in
//! `unity-render-core`. This crate sits between the two and depends only on them.

pub mod anim;
#[cfg(feature = "world")]
pub mod components;
pub mod framing;
pub mod matmul;
#[cfg(feature = "world")]
pub mod particles;
#[cfg(feature = "world")]
pub mod probes;
pub mod skin;
#[cfg(feature = "world")]
pub mod terrain;
pub mod ugui;

pub use anim::{
    sample, sample_blend_shape_track, sample_blend_shapes, sample_bones, sample_track, BonePose,
};
pub use framing::{frame_scene, frame_scene_at};
pub use skin::{
    apply_blend_shapes_into, palette, palette_from, palette_into, palette_into_with_assignment,
    skin_cpu, skin_cpu_stream_into, skin_cpu_stream_into_with_precision,
    skin_cpu_stream_with_blend_shapes_into, skin_cpu_with_weights,
};
