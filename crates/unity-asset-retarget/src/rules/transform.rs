//! Transform (class 4): only the type version differs in the binary type tree.

use crate::rule::{ClassRules, Op, Rule};

/// Transform rules. The binary tree has the same 26 fields in both versions; the
/// YAML-only differences (`m_RootOrder`, `m_ConstrainProportionsScale`) are listed in
/// [`super::yaml_only`].
pub const TRANSFORM: ClassRules = ClassRules {
    class_id: 4,
    name: "Transform",
    rules: &[Rule::new("", Op::NodeVersion { v19: 1, v22: 2 })],
};
