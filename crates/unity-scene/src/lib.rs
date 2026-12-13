//! The per-frame evaluation layer of `unity-render`.
//!
//! [`unity_render_core`] loads any Unity input into a [`unity_render_core::RenderScene`] and owns the
//! scene's data model; this crate is everything that runs *per frame* on top of it: sampling animation
//! clips into bone transforms ([`anim`]), turning those poses into skinned vertex output ([`skin`]), and
//! running Unity's uGUI stack — layout solving, mesh tessellation into draw lists or world-space meshes,
//! hit-testing and glyph atlas building ([`ugui`]) — so the renderer only has to upload and draw.
//!
//! Nothing here touches a GPU and nothing here parses a Unity file: parsing lives in the external
//! `unity-asset` crates next to the typed classes they describe, and the loaded scene lives in
//! `unity-render-core`. This crate sits between the two and depends only on them.

pub mod anim;
pub mod framing;
pub mod skin;
pub mod ugui;

pub use anim::{sample, sample_bones, sample_track, BonePose};
pub use framing::{frame_scene, frame_scene_at};
pub use skin::{palette, palette_from, palette_into, skin_cpu, skin_cpu_stream_into};
