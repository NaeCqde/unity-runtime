//! MeshRenderer (class 23) and SkinnedMeshRenderer (class 137).

use crate::lit::Lit;
use crate::rule::{ClassRules, Op, Rule};

/// MeshRenderer rules (binary type tree).
pub const MESH_RENDERER: ClassRules = ClassRules {
    class_id: 23,
    name: "MeshRenderer",
    rules: &[
        Rule::new("m_StaticShadowCaster", Op::Add(Lit::UInt(0))).lossy(),
        Rule::new("m_RayTraceProcedural", Op::Add(Lit::UInt(0))).lossy(),
        Rule::new("m_EnlightenVertexStream", Op::Add(Lit::NULL_PPTR))
            .lossy()
            .note("2022 replaced the YAML m_AdditionalVertexStreams by this PPtr"),
        Rule::new(
            "m_RayTracingMode",
            Op::Keep {
                v19: Lit::UInt(0),
                v22: Lit::UInt(3),
            },
        )
        .unverified()
        .note("editor default 0 (2019) vs 3 (2022); one data point, the value is kept"),
    ],
};

/// SkinnedMeshRenderer rules (binary type tree).
pub const SKINNED_MESH_RENDERER: ClassRules = ClassRules {
    class_id: 137,
    name: "SkinnedMeshRenderer",
    rules: &[
        Rule::new("m_StaticShadowCaster", Op::Add(Lit::UInt(0))).lossy(),
        Rule::new("m_RayTraceProcedural", Op::Add(Lit::UInt(0))).lossy(),
        Rule::new(
            "m_RayTracingMode",
            Op::Keep {
                v19: Lit::UInt(0),
                v22: Lit::UInt(3),
            },
        )
        .unverified()
        .note("editor default 0 (2019) vs 3 (2022); one data point, the value is kept"),
    ],
};
