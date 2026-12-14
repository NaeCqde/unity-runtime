//! Texture2D (class 28).

use crate::lit::Lit;
use crate::rule::{ClassRules, IntKind, Op, Rule};

/// Texture2D rules (binary type tree).
pub const TEXTURE2D: ClassRules = ClassRules {
    class_id: 28,
    name: "Texture2D",
    rules: &[
        Rule::new("m_IsAlphaChannelOptional", Op::Add(Lit::Bool(false)))
            .lossy()
            .unverified()
            .note("2022 derives it per texture (fixture: false on 2 of 3, true on 1)"),
        Rule::new("m_MipsStripped", Op::Add(Lit::Int(0))).lossy(),
        Rule::new("m_MipmapLimitGroupName", Op::Add(Lit::Str(""))).lossy(),
        Rule::new("m_PlatformBlob", Op::Add(Lit::EmptyBytes)).lossy(),
        Rule::new(
            "m_IgnoreMasterTextureLimit",
            Op::Rename {
                to: "m_IgnoreMipmapLimit",
            },
        )
        .unverified()
        .note("renamed with the mipmap limit groups; both fixtures hold false"),
        Rule::new(
            "m_CompleteImageSize",
            Op::Retype {
                v19: IntKind::I32,
                v22: IntKind::U32,
            },
        )
        .lossy()
        .note("lossless for sizes below 2 GiB"),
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
        Rule::new(
            "m_ColorSpace",
            Op::Keep {
                v19: Lit::Int(0),
                v22: Lit::Int(1),
            },
        )
        .unverified()
        .note(
            "2019 wrote 0, 2022 wrote 1 for a script-created texture; value kept, not re-derived",
        ),
    ],
};
