//! RenderTexture (class 84): serializedVersion 3 → 5.

use crate::lit::Lit;
use crate::rule::{ClassRules, Custom, Op, Rule};

/// RenderTexture rules (binary type tree + YAML agree).
pub const RENDER_TEXTURE: ClassRules = ClassRules {
    class_id: 84,
    name: "RenderTexture",
    rules: &[
        Rule::new("", Op::NodeVersion { v19: 3, v22: 5 }),
        Rule::new("m_IsAlphaChannelOptional", Op::Add(Lit::Bool(false)))
            .lossy()
            .unverified()
            .note("one data point: the 2022 fixture wrote false"),
        Rule::new("m_EnableRandomWrite", Op::Add(Lit::Bool(false))).lossy(),
        Rule::new("m_ShadowSamplingMode", Op::Add(Lit::Int(2)))
            .lossy()
            .note("2022 wrote 2 (CompareDepths) in the fixture"),
        Rule::new("m_DepthFormat", Op::Custom(Custom::DepthFormat))
            .lossy()
            .unverified()
            .note("enum 1 <-> GraphicsFormat 90 measured; other values are inferred"),
        Rule::new(
            "m_TextureSettings/m_Aniso",
            Op::Keep {
                v19: Lit::Int(0),
                v22: Lit::Int(1),
            },
        )
        .unverified()
        .note("fixture value difference (aniso level 0 vs 1), not a field difference"),
    ],
};
