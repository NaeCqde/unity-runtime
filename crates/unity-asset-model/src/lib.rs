//! Typed model layer over [`unity_asset_io`]: one module per Unity class, a scene graph and
//! asset export.
//!
//! `unity-asset-io` stays a pure parser; everything that knows what a `Transform` or a `Mesh`
//! *is* lives here.
//!
//! * [`math`] and [`types`]: vectors, quaternions, matrices, `PPtr`.
//! * [`object`]: [`object::Resolver`] resolves `PPtr`s against a bundle.
//! * [`classes`]: typed classes with a faithful `from_val` / `to_val` round trip.
//! * [`scene`]: the GameObject/Transform hierarchy with local and world matrices.
//! * [`export`]: meshes, textures and materials as neutral JSON, OBJ/MTL and PNG.

pub mod classes;
pub mod export;
pub mod fields;
pub mod hash;
pub mod math;
pub mod object;
pub mod scene;
pub mod types;

pub use fields::{Model, Residual};
pub use object::{Class, Object, Resolver};
pub use types::PPtr;
