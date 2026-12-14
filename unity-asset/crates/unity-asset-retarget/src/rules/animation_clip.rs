//! AnimationClip (class 74): serializedVersion 6 → 7.

use crate::lit::Lit;
use crate::rule::{ClassRules, Custom, Op, Rule};

/// AnimationClip rules (binary type tree).
pub const ANIMATION_CLIP: ClassRules = ClassRules {
    class_id: 74,
    name: "AnimationClip",
    rules: &[
        Rule::new("", Op::NodeVersion { v19: 6, v22: 7 }),
        Rule::new("m_FloatCurves/*", Op::NodeVersion { v19: 1, v22: 2 }),
        Rule::new("m_FloatCurves/*/flags", Op::Add(Lit::Int(0))).lossy(),
        Rule::new("m_PPtrCurves/*", Op::NodeVersion { v19: 1, v22: 2 }),
        Rule::new("m_PPtrCurves/*/flags", Op::Add(Lit::Int(0))).lossy(),
        Rule::new(
            "m_ClipBindingConstant/genericBindings/*/isIntCurve",
            Op::Add(Lit::UInt(0)),
        )
        .lossy(),
        Rule::new(
            "m_ClipBindingConstant/genericBindings/*/isSerializeReferenceCurve",
            Op::Add(Lit::UInt(0)),
        )
        .lossy(),
        Rule::new(
            "m_MuscleClip/m_Clip/data/m_StreamedClip",
            Op::NodeVersion { v19: 1, v22: 2 },
        ),
        Rule::new(
            "m_MuscleClip/m_Clip/data/m_StreamedClip",
            Op::Custom(Custom::StreamedClipCounts),
        )
        .lossy()
        .unverified()
        .note("curveCount unsigned int -> UInt16 + new discreteCurveCount: from the type tree only, not verified by a round trip"),
    ],
};
