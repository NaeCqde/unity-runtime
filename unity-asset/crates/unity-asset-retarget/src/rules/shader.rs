//! Classes that are measured and not convertible, and classes measured identical.

/// A class the rule table cannot convert.
#[derive(Clone, Copy, Debug)]
pub struct Unconvertible {
    /// Unity class id.
    pub class_id: i32,
    /// Class name.
    pub name: &'static str,
    /// Why.
    pub reason: &'static str,
}

/// Classes kept as they are, with a warning in every report.
pub const UNCONVERTIBLE: &[Unconvertible] = &[Unconvertible {
    class_id: 48,
    name: "Shader",
    reason: "the type tree is restructured (1481 vs 2324 nodes) and compiled programs are \
             version specific; the object is kept unchanged and must be rebuilt for the target",
}];

/// Classes whose type tree and values were measured identical (no rule needed).
pub const IDENTICAL: &[(i32, &str)] = &[
    (1, "GameObject"),
    (33, "MeshFilter"),
    (91, "AnimatorController"),
    (142, "AssetBundle"),
    (319, "AvatarMask"),
];
