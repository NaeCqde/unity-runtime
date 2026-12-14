//! Mesh (class 43): serializedVersion 10 → 11.

use crate::lit::Lit;
use crate::rule::{ClassRules, IntKind, Op, Rule};

/// Mesh rules. Measured on `grid_mesh` / `grid_mesh_skinned` (binary type trees).
pub const MESH: ClassRules = ClassRules {
    class_id: 43,
    name: "Mesh",
    rules: &[
        Rule::new("", Op::NodeVersion { v19: 10, v22: 11 }),
        Rule::new("m_CookingOptions", Op::Add(Lit::Int(30)))
            .lossy()
            .note("collider cooking flags; 2022 wrote 30 for both fixtures"),
        Rule::new("m_StreamData", Op::NodeVersion { v19: 1, v22: 2 }),
        Rule::new(
            "m_StreamData/offset",
            Op::Retype {
                v19: IntKind::U32,
                v22: IntKind::U64,
            },
        )
        .lossy()
        .note("lossless below 4 GiB; larger offsets are clamped"),
    ],
};
