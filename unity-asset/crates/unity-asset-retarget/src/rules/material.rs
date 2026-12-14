//! Material (class 21): serializedVersion 6 → 8.

use crate::lit::Lit;
use crate::rule::{ClassRules, Custom, Op, Rule};

/// Material rules (binary type tree). `m_Parent`, `m_LockedProperties` and
/// `m_ModifiedSerializedProperties` appear only in the YAML ([`super::yaml_only`]).
pub const MATERIAL: ClassRules = ClassRules {
    class_id: 21,
    name: "Material",
    rules: &[
        Rule::new("", Op::NodeVersion { v19: 6, v22: 8 }),
        Rule::new("m_ShaderKeywords", Op::Custom(Custom::MaterialKeywords))
            .lossy()
            .note(
                "one space-joined string <-> m_ValidKeywords; m_InvalidKeywords has no 2019 slot",
            ),
        Rule::new("m_InvalidKeywords", Op::Add(Lit::EmptyArr))
            .lossy()
            .note("written by MaterialKeywords; listed for the tree and the drop report"),
        Rule::new("m_SavedProperties/m_Ints", Op::Custom(Custom::MaterialInts))
            .lossy()
            .unverified()
            .note("integer properties become float properties on a downgrade"),
        Rule::new("m_BuildTextureStacks", Op::Add(Lit::EmptyArr))
            .lossy()
            .note("virtual texture stacks; empty in every fixture"),
    ],
};
