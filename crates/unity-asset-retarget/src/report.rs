//! The drop report: what a retarget changed, what it dropped and what it could not convert.
//!
//! One [`Report`] is produced by [`crate::retarget::retarget`]; it is rendered as JSON (the
//! machine-readable acceptance artifact) or as Markdown (`--report`). Both contain the same
//! facts: the container header before and after, every rule of the direction with its hit
//! count, the dropped fields, the fields that kept their value but changed meaning, and the
//! warnings (unconvertible classes, unverified defaults).

use crate::check::CheckSummary;
use crate::convert::{lit_text, Change, Conversion};
use crate::rule::{ClassRules, Dir, Op, Rule};
use crate::rules;
use crate::version::Version;
mod json;
mod markdown;

use anyhow::Result;
use std::collections::BTreeMap;

/// The container header of a bundle.
#[derive(Clone, Debug, Default)]
pub struct Head {
    /// UnityFS format version.
    pub unity_fs: u32,
    /// Header flags.
    pub flags: u32,
    /// SerializedFile format version (of the first file).
    pub serialized: i32,
    /// Engine string inside the SerializedFile.
    pub unity_version: String,
}

/// Header before and after.
#[derive(Clone, Debug, Default)]
pub struct Container {
    /// The source bundle.
    pub before: Head,
    /// The written bundle.
    pub after: Head,
}

/// One row of the rule table for the direction of the run, with this run's hit counts.
#[derive(Clone, Debug)]
pub struct RuleRow {
    /// Unity class id.
    pub class_id: i32,
    /// Class name.
    pub class: &'static str,
    /// `/`-separated field path (`""` = the object node version).
    pub path: &'static str,
    /// `add`, `drop`, `rename`, `retype`, `serializedVersion`, `keep`, `custom`.
    pub kind: &'static str,
    /// What the rule does in this direction.
    pub action: String,
    /// The default inserted, or the value mapping.
    pub default: String,
    /// The rule can lose information.
    pub lossy: bool,
    /// The fixture round trip confirms it.
    pub verified: bool,
    /// The rule's note.
    pub note: &'static str,
    /// Objects the rule touched in this run.
    pub hits: usize,
    /// Objects where it actually discarded or changed a value.
    pub lost_hits: usize,
}

/// The complete retarget report.
#[derive(Clone, Debug)]
pub struct Report {
    /// Source version.
    pub from: Version,
    /// Target version.
    pub to: Version,
    /// Input path as given.
    pub input: String,
    /// Output path as given.
    pub output: String,
    /// Header before and after.
    pub container: Container,
    /// SerializedFiles in the bundle.
    pub files: usize,
    /// Objects in the bundle.
    pub objects: usize,
    /// Objects whose value changed.
    pub converted: usize,
    /// Type-table entries replaced.
    pub types_replaced: usize,
    /// The rule table for this direction.
    pub rules: Vec<RuleRow>,
    /// Per-class object counts.
    pub classes: Vec<(i32, &'static str, usize)>,
    /// Warnings (unconvertible classes, missing rule targets, unverified defaults).
    pub warnings: Vec<String>,
    /// The check of the written file against the target version.
    pub self_check: Option<CheckSummary>,
    /// The source already was the target version.
    pub already_at_target: bool,
}

/// Collects one run and turns it into a [`Report`].
pub struct Builder {
    report: Report,
    hits: BTreeMap<(i32, usize), (usize, usize)>,
    events: BTreeMap<(i32, usize), Change>,
}

impl Builder {
    /// A builder for a run from `from` to `to`.
    pub fn new(from: Version, to: Version, input: &str, output: &str) -> Builder {
        Builder {
            report: Report {
                from,
                to,
                input: input.to_owned(),
                output: output.to_owned(),
                container: Container::default(),
                files: 0,
                objects: 0,
                converted: 0,
                types_replaced: 0,
                rules: Vec::new(),
                classes: Vec::new(),
                warnings: Vec::new(),
                self_check: None,
                already_at_target: from == to,
            },
            hits: BTreeMap::new(),
            events: BTreeMap::new(),
        }
    }

    /// Count one object of `class`.
    pub fn object(&mut self, class_id: i32, changed: bool) {
        self.report.objects += 1;
        if changed {
            self.report.converted += 1;
        }
        let name = rules::for_class(class_id)
            .map(|c| c.name)
            .or_else(|| crate::rules::unconvertible(class_id).map(|u| u.name))
            .unwrap_or("(unmeasured)");
        match self
            .report
            .classes
            .iter_mut()
            .find(|(id, _, _)| *id == class_id)
        {
            Some((_, _, n)) => *n += 1,
            None => self.report.classes.push((class_id, name, 1)),
        }
    }

    /// Absorb the conversion of one object.
    pub fn absorb(&mut self, class_id: i32, conversion: &Conversion) {
        for change in &conversion.changes {
            let key = (class_id, change.rule);
            let entry = self.hits.entry(key).or_insert((0, 0));
            entry.0 += 1;
            if change.lost {
                entry.1 += 1;
            }
            let event = self.events.entry(key).or_insert_with(|| change.clone());
            if change.lost {
                event.lost = true;
            }
        }
        for warning in &conversion.warnings {
            if !self.report.warnings.iter().any(|w| w == warning) {
                self.report.warnings.push(warning.clone());
            }
        }
    }

    /// Add a warning line.
    pub fn warn(&mut self, text: String) {
        if !self.report.warnings.contains(&text) {
            self.report.warnings.push(text);
        }
    }

    /// Finish the report: build the direction's rule table with the hit counts.
    ///
    /// `dir` is `None` for the 2022.3 ↔ 6000.0 step, which has no measured value rule.
    pub fn finish(
        mut self,
        dir: Option<Dir>,
        container: Container,
        files: usize,
        types_replaced: usize,
    ) -> Report {
        self.report.container = container;
        self.report.files = files;
        self.report.types_replaced = types_replaced;
        self.report.classes.sort_by_key(|(id, _, _)| *id);
        for (class, rule) in rules::all_rules() {
            if !rule.verified {
                let text = format!(
                    "{} (class {}): `{}` is unverified — the measured default rests on one data point or on names; {}",
                    class.name,
                    class.class_id,
                    rule.path,
                    if rule.note.is_empty() { "treat it as a guess" } else { rule.note }
                );
                self.warn(text);
            }
        }
        self.report.rules = match dir {
            Some(dir) => rule_rows(Some(dir)),
            None => Vec::new(),
        }
        .into_iter()
        .map(|mut row| {
            let key_base = row.class_id;
            // Rules of a class are matched by their index in the class table.
            if let Some((index, _)) = rule_index(key_base, &row) {
                if let Some((hits, lost)) = self.hits.get(&(key_base, index)) {
                    row.hits = *hits;
                    row.lost_hits = *lost;
                }
            }
            row
        })
        .collect();
        self.report
    }

    /// Attach the self-check of the written file.
    pub fn set_check(&mut self, summary: CheckSummary) {
        self.report.self_check = Some(summary);
    }
}

/// Find the index of a rule row inside its class table (by path and kind).
fn rule_index(class_id: i32, row: &RuleRow) -> Option<(usize, ())> {
    let class = rules::for_class(class_id)?;
    class
        .rules
        .iter()
        .position(|r| r.path == row.path && kind_of(r.op) == row.kind)
        .map(|i| (i, ()))
}

fn kind_of(op: Op) -> &'static str {
    match op {
        Op::Add(_) => "add",
        Op::Remove(_) => "drop",
        Op::Rename { .. } => "rename",
        Op::Retype { .. } => "retype",
        Op::NodeVersion { .. } => "serializedVersion",
        Op::Keep { .. } => "keep",
        Op::Custom(_) => "custom",
    }
}

/// The full rule table of `dir`, without hit counts.
pub fn rule_rows(dir: Option<Dir>) -> Vec<RuleRow> {
    let mut rows = Vec::new();
    let Some(dir) = dir else { return rows };
    for class in rules::ALL {
        for rule in class.rules {
            rows.push(row_of(class, rule, dir));
        }
    }
    rows
}

fn row_of(class: &'static ClassRules, rule: &'static Rule, dir: Dir) -> RuleRow {
    let (kind, action, default) = action_text(rule, dir);
    RuleRow {
        class_id: class.class_id,
        class: class.name,
        path: rule.path,
        kind,
        action,
        default,
        lossy: rule.lossy,
        verified: rule.verified,
        note: rule.note,
        hits: 0,
        lost_hits: 0,
    }
}

/// What a rule does in `dir`, as `(kind, action, default or mapping)`.
pub fn action_text(rule: &Rule, dir: Dir) -> (&'static str, String, String) {
    let leaf = crate::rules::leaf(rule.path);
    match rule.op {
        Op::Add(lit) => match dir {
            Dir::Up => ("add", "insert".to_owned(), lit_text(lit)),
            Dir::Down => ("drop", format!("drop `{leaf}`"), lit_text(lit)),
        },
        Op::Remove(lit) => match dir {
            Dir::Up => ("drop", format!("drop `{leaf}`"), lit_text(lit)),
            Dir::Down => ("add", "insert".to_owned(), lit_text(lit)),
        },
        Op::Rename { to } => ("rename", format!("`{leaf}` <-> `{to}`"), String::new()),
        Op::Retype { v19, v22 } => (
            "retype",
            format!("{} <-> {}", v19.type_name(), v22.type_name()),
            String::new(),
        ),
        Op::NodeVersion { v19, v22 } => (
            "serializedVersion",
            format!("{v19} <-> {v22}"),
            String::new(),
        ),
        Op::Keep { v19, v22 } => (
            "keep",
            "value kept (changed meaning)".to_owned(),
            format!("{} / {}", lit_text(v19), lit_text(v22)),
        ),
        Op::Custom(_) => ("custom", rule.note.to_owned(), String::new()),
    }
}

impl Report {
    /// Whether the run lost information.
    pub fn lossy(&self) -> bool {
        self.rules.iter().any(|r| r.lost_hits > 0)
    }

    /// Rules that actually dropped or changed a value.
    fn lost_rules(&self) -> impl Iterator<Item = &RuleRow> {
        self.rules.iter().filter(|r| r.lost_hits > 0)
    }

    /// Write the Markdown report to `path` (a separate file, never the input).
    pub fn write_markdown(&self, path: &std::path::Path) -> Result<()> {
        std::fs::write(path, self.to_markdown())
            .map_err(|e| anyhow::anyhow!("writing {}: {e}", path.display()))
    }
}

pub(super) fn yes(v: bool) -> &'static str {
    if v {
        "yes"
    } else {
        "no"
    }
}
