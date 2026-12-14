//! Sprite (class 213): `SpriteBone` gained `guid` and `color` in 2022.

use crate::lit::Lit;
use crate::rule::{ClassRules, Op, Rule};

/// White, `ColorRGBA` packed as RGBA.
const WHITE: Lit = Lit::Obj(&[("rgba", Lit::UInt(0xFFFF_FFFF))]);

/// Sprite rules (binary type tree). Every fixture sprite has zero bones, so the defaults
/// of the new fields are inferred, not measured.
pub const SPRITE: ClassRules = ClassRules {
    class_id: 213,
    name: "Sprite",
    rules: &[
        Rule::new("m_Bones/*/guid", Op::Add(Lit::Str("")))
            .lossy()
            .unverified(),
        Rule::new("m_Bones/*/color", Op::Add(WHITE))
            .lossy()
            .unverified()
            .note("white is Unity's SpriteBone default; no fixture sprite has bones"),
    ],
};
