//! Generic Unity shader-bytecode and mesh-buffer helpers, built on `unity-asset-io`.
//!
//! * [`dxbc`] parses the `DXBC` container and decodes the D3D10/SM4 instruction stream of a
//!   compiled shader program, so a caller can walk the instructions of a shader stored in a
//!   bundle without a GPU or an external disassembler.
//! * [`spirv`] identifies raw SPIR-V modules inside a shader blob segment and slices them
//!   out exactly, for a caller that transpiles them (the renderer's real-shader path).
//! * [`smolv`] decodes SMOL-V, the compact encoding Unity applies to Vulkan SPIR-V
//!   programs, back into the SPIR-V module it was made from.
//! * [`mesh`] turns a `Mesh` object's `Val` into its vertex streams and index buffers, and
//!   patches those buffers back, which is what a caller needs to inspect or rewrite geometry
//!   while keeping the object's field tree intact.
//!
//! The crate carries no knowledge of any particular third-party product or protection scheme:
//! it only knows the container format, the instruction encoding and Unity's mesh field layout.

pub mod dxbc;
pub mod mesh;
pub mod smolv;
pub mod spirv;
