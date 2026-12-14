//! The vocabulary of the rule table: one [`Rule`] is one measured difference of one field
//! between 2019.4 and 2022.3, written once in the 2019 → 2022 ("up") direction. The
//! reverse ("down") direction is derived from the same rule, so the two cannot disagree.

use crate::lit::Lit;

/// Direction of a conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// 2019.4 → 2022.3.
    Up,
    /// 2022.3 → 2019.4.
    Down,
}

/// Integer representation of a field, as far as [`unity_asset_io::Val`] distinguishes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntKind {
    /// `int` / `SInt32`.
    I32,
    /// `unsigned int` / `UInt32`.
    U32,
    /// `UInt16`.
    U16,
    /// `UInt64`.
    U64,
}

impl IntKind {
    /// The name the type tree uses.
    pub fn type_name(self) -> &'static str {
        match self {
            IntKind::I32 => "int",
            IntKind::U32 => "unsigned int",
            IntKind::U16 => "UInt16",
            IntKind::U64 => "UInt64",
        }
    }

    /// Largest value the kind holds.
    pub fn max(self) -> u64 {
        match self {
            IntKind::I32 => i32::MAX as u64,
            IntKind::U32 => u64::from(u32::MAX),
            IntKind::U16 => u64::from(u16::MAX),
            IntKind::U64 => u64::MAX,
        }
    }
}

/// Conversions that cannot be written as a single field operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Custom {
    /// Material `m_ShaderKeywords` (one string) ↔ `m_ValidKeywords` + `m_InvalidKeywords`.
    MaterialKeywords,
    /// Material `m_SavedProperties.m_Ints` (2022 only) folded into `m_Floats` on a downgrade.
    MaterialInts,
    /// `StreamedClip.curveCount` (`unsigned int`) ↔ `UInt16` curveCount + `discreteCurveCount`.
    StreamedClipCounts,
    /// RenderTexture `m_DepthFormat` (enum) ↔ `m_DepthStencilFormat` (GraphicsFormat).
    DepthFormat,
}

/// What a rule does, described for the up direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    /// The field exists only in 2022: up inserts the default, down removes the field.
    Add(Lit),
    /// The field exists only in 2019: up removes it, down inserts the default.
    Remove(Lit),
    /// The field has another name in 2022 (`to`); the value is carried over.
    Rename {
        /// The 2022 name of the field (a leaf name, not a path).
        to: &'static str,
    },
    /// The field changes integer type; values are range checked and clamped.
    Retype {
        /// The 2019 representation.
        v19: IntKind,
        /// The 2022 representation.
        v22: IntKind,
    },
    /// The `serializedVersion` of the type (or of the struct at `path`) changes.
    NodeVersion {
        /// The 2019 version.
        v19: u16,
        /// The 2022 version.
        v22: u16,
    },
    /// Same field, but the editors write different values; the value is kept as is and the
    /// field is reported as having changed meaning.
    Keep {
        /// What 2019 wrote in the fixture.
        v19: Lit,
        /// What 2022 wrote in the fixture.
        v22: Lit,
    },
    /// A conversion implemented in [`crate::custom`].
    Custom(Custom),
}

/// One measured difference.
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    /// `/`-separated path from the object root; `*` visits every array element.
    pub path: &'static str,
    /// The operation (up direction).
    pub op: Op,
    /// Whether a conversion can lose information (a value other than the default
    /// is dropped or approximated).
    pub lossy: bool,
    /// Whether the fixture round trip confirms the rule completely. `false` marks a
    /// single data point, an inference from names, or a mapping seen for one value only.
    pub verified: bool,
    /// One line of context for the report.
    pub note: &'static str,
}

impl Rule {
    /// A verified, non-lossy rule with no note.
    pub const fn new(path: &'static str, op: Op) -> Rule {
        Rule {
            path,
            op,
            lossy: false,
            verified: true,
            note: "",
        }
    }

    /// The same rule marked lossy.
    pub const fn lossy(mut self) -> Rule {
        self.lossy = true;
        self
    }

    /// The same rule marked unverified.
    pub const fn unverified(mut self) -> Rule {
        self.verified = false;
        self
    }

    /// The same rule with a note.
    pub const fn note(mut self, note: &'static str) -> Rule {
        self.note = note;
        self
    }
}

/// The rules of one class id.
#[derive(Clone, Copy, Debug)]
pub struct ClassRules {
    /// Unity class id.
    pub class_id: i32,
    /// Class name for reports.
    pub name: &'static str,
    /// The rules, up direction.
    pub rules: &'static [Rule],
}

/// A difference that exists only in the editor's YAML (not in bundle type trees).
#[derive(Clone, Copy, Debug)]
pub struct YamlOnly {
    /// Class name.
    pub class: &'static str,
    /// The field.
    pub field: &'static str,
    /// What the measurement showed.
    pub note: &'static str,
}
