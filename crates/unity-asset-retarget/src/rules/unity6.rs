//! Unity 6000.0: what a real Unity 6 bundle shows about the type trees.
//!
//! Measured on one real `6000.0.67f1` bundle (a 200.2 MiB avatar `.vrca`: UnityFS v8,
//! 1820 blocks, one SerializedFile, 5143 objects) against the 2022.3 snapshots in
//! `data/trees/2022`. `examples/gen_trees6.rs` exports the 6000.0 trees of any bundle and
//! `examples/tree_diff.rs` prints the per-class differences against a snapshot.
//!
//! The result of that comparison: every class the bundle contains has a 6000.0 type tree
//! **byte-identical** to its 2022.3 snapshot — same `old_type_hash`, same node
//! `serializedVersion`s, same fields — and all 5143 objects re-encode to the same bytes on
//! a round trip. So for those classes the measured value delta of the 2022.3 → 6000.0 step
//! is empty: the step only rewrites the engine string and the container, and the report
//! says so instead of claiming conversions it did not make.
//!
//! Classes the bundle does not contain have no 6000.0 tree at all; they are reported as
//! unknown (`retarget check --at 6000.0` prints them, it does not pass them).

/// Classes whose 6000.0 type tree and object encoding are byte-identical to 2022.3.
pub const IDENTICAL: &[i32] = &[1, 4, 21, 28, 43, 48, 74, 91, 137, 142, 319];

/// Classes with a measured 6000.0 type tree but no 2022.3 counterpart (they appear in the
/// Unity 6 bundle only), so the 2022.3 → 6000.0 delta is unproven: the tree is used to
/// re-encode, and the report calls the delta unknown.
pub const TREE_ONLY: &[i32] = &[82, 83, 89, 90, 95, 108, 115, 198, 199];

/// What is known about one class in the 2022.3 → 6000.0 step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delta {
    /// The type tree is identical and the encoded values needed no change.
    Unchanged,
    /// The 6000.0 tree is measured, but not the delta from 2022.3.
    TreeOnly,
}

/// The 6000.0 delta of `class_id`, if one was measured.
pub fn delta(class_id: i32) -> Option<Delta> {
    if IDENTICAL.contains(&class_id) {
        Some(Delta::Unchanged)
    } else if TREE_ONLY.contains(&class_id) {
        Some(Delta::TreeOnly)
    } else {
        None
    }
}

/// Class ids with a 6000.0 type tree (identical or tree-only).
pub fn classes() -> Vec<i32> {
    let mut ids = IDENTICAL.to_vec();
    ids.extend_from_slice(TREE_ONLY);
    ids.sort_unstable();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_measured_class_has_a_tree() {
        for class_id in classes() {
            assert!(crate::trees::has(crate::version::Version::V6000, class_id));
        }
    }

    #[test]
    fn identical_classes_match_the_2022_tree() {
        for &class_id in IDENTICAL {
            let a = crate::trees::snapshot(crate::version::Version::V2022, class_id)
                .map(|s| s.old_type_hash);
            let b = crate::trees::snapshot(crate::version::Version::V6000, class_id)
                .map(|s| s.old_type_hash);
            assert!(a.is_some() && a == b, "class {class_id}");
        }
    }
}
