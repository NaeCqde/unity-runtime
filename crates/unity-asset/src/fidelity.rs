//! What a text asset cannot represent: spelling differences between Unity's text and the
//! field tree inferred from it.
//!
//! Two reports, both objective (a line diff, not a guess):
//!
//! * [`Fidelity`] — the whole file Unity wrote vs what this crate writes back. It must be
//!   `byte_identical` for every Unity-written file.
//! * [`Loss`] — per document, Unity's text vs what the *field tree* would write. A loss
//!   means the text form dropped a type (see the crate docs); the file still round-trips
//!   as long as the document is untouched.

use crate::TextDocument;

/// At most this many differing lines are kept per report.
pub const MAX_DIFFERENCES: usize = 8;

/// One differing line: the line number (1-based), the text Unity wrote and ours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Difference {
    /// 1-based line number in the compared text.
    pub line: usize,
    /// The line as Unity wrote it (`""` when the file ends earlier).
    pub unity: String,
    /// The line as this crate writes it (`""` when our text ends earlier).
    pub ours: String,
}

impl Difference {
    /// `line N: unity=`...` ours=`...`` for reports.
    pub fn describe(&self) -> String {
        format!(
            "line {}: unity `{}` ours `{}`",
            self.line, self.unity, self.ours
        )
    }
}

/// The result of comparing a source text with the text this crate writes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fidelity {
    /// True when the two texts are byte-identical.
    pub byte_identical: bool,
    /// The first differing lines (at most [`MAX_DIFFERENCES`]).
    pub differences: Vec<Difference>,
}

impl Fidelity {
    /// The report of an identical round trip.
    pub fn exact() -> Fidelity {
        Fidelity {
            byte_identical: true,
            differences: Vec::new(),
        }
    }

    /// Compare what Unity wrote with what this crate writes.
    pub fn compare(unity: &str, ours: &str) -> Fidelity {
        if unity == ours {
            return Fidelity::exact();
        }
        let theirs: Vec<&str> = unity.split('\n').collect();
        let mine: Vec<&str> = ours.split('\n').collect();
        let mut differences = Vec::new();
        for i in 0..theirs.len().max(mine.len()) {
            let a = theirs.get(i).copied().unwrap_or("");
            let b = mine.get(i).copied().unwrap_or("");
            if a == b {
                continue;
            }
            differences.push(Difference {
                line: i + 1,
                unity: a.to_owned(),
                ours: b.to_owned(),
            });
            if differences.len() == MAX_DIFFERENCES {
                break;
            }
        }
        Fidelity {
            byte_identical: false,
            differences,
        }
    }
}

/// One document whose field tree does not spell the text Unity wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loss {
    /// The Unity class id.
    pub class_id: i32,
    /// The document's file id.
    pub file_id: i64,
    /// The class name.
    pub type_name: String,
    /// The differing lines (at most [`MAX_DIFFERENCES`]).
    pub differences: Vec<Difference>,
}

impl Loss {
    /// The loss of one document, or `None` when its field tree reproduces its text.
    pub fn of(doc: &TextDocument) -> Option<Loss> {
        // The chunk has no trailing blank line; the written text has one.
        let unity = doc.source().trim_end_matches('\n');
        let ours = doc.from_val_text();
        let report = Fidelity::compare(unity, ours.trim_end_matches('\n'));
        if report.byte_identical {
            return None;
        }
        Some(Loss {
            class_id: doc.class_id(),
            file_id: doc.file_id(),
            type_name: doc.type_name().to_owned(),
            differences: report.differences,
        })
    }
}
