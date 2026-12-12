//! Applying the rule table to one object's field tree ([`unity_asset_io::Val`]).
//!
//! [`convert`] takes a class id, a direction and the decoded object and returns the same
//! object in the other version plus the list of conversions. A rule that cannot find its
//! parent is skipped: the object is kept readable and the caller's self-check reports the
//! mismatch. Type-tree node versions (`serializedVersion`) are not values — they live in
//! the type tree, which [`crate::trees`] replaces wholesale — so `Op::NodeVersion` rules
//! only document the difference and are checked by [`crate::check`].

use crate::custom;
use crate::lit::Lit;
use crate::rule::{Dir, IntKind, Op, Rule};
use crate::rules;
use crate::version::Step;
use anyhow::Result;
use unity_asset_io::Val;

/// The callback shape [`walk`] drives: it receives the owning field list and the leaf name.
type FieldsFn<'a> = dyn FnMut(&mut Vec<(String, Val)>, &str) + 'a;

/// One field a conversion touched.
#[derive(Clone, Debug)]
pub struct Change {
    /// Index of the rule in its class table.
    pub rule: usize,
    /// `/`-separated path from the object root.
    pub path: String,
    /// `added`, `dropped`, `renamed`, `retyped`, `clamped`, `kept`.
    pub action: &'static str,
    /// What happened, with the 2019 value and the 2022 value where useful.
    pub detail: String,
    /// The rule is lossy by nature.
    pub lossy: bool,
    /// This object actually had information to lose (a non-default value was discarded).
    pub lost: bool,
    /// The fixture round trip confirms the rule.
    pub verified: bool,
}

impl Change {
    pub(crate) fn new(rule: &Rule, index: usize, action: &'static str, detail: String) -> Change {
        Change {
            rule: index,
            path: rule.path.to_owned(),
            action,
            detail,
            lossy: rule.lossy,
            lost: rule.lossy,
            verified: rule.verified,
        }
    }
}

/// The result of converting one object.
#[derive(Clone, Debug, Default)]
pub struct Conversion {
    /// Every rule that changed the object.
    pub changes: Vec<Change>,
    /// Problems that did not stop the conversion (unconvertible class, skipped path).
    pub warnings: Vec<String>,
}

impl Conversion {
    /// Whether anything was actually lost.
    pub fn lost_anything(&self) -> bool {
        self.changes.iter().any(|c| c.lost)
    }
}

/// Convert `value` (an object of `class_id`) from one version to the other.
pub fn convert(class_id: i32, dir: Dir, value: &mut Val) -> Result<Conversion> {
    let mut out = Conversion::default();
    let Some(class) = rules::for_class(class_id) else {
        if let Some(u) = rules::unconvertible(class_id) {
            out.warnings.push(format!(
                "{} (class {}): {}. Its values cannot be converted, so the object is re-encoded \
                 against the target type tree (it loads, but the payload is meaningless).",
                u.name, u.class_id, u.reason
            ));
        }
        return Ok(out);
    };
    for (index, rule) in class.rules.iter().enumerate() {
        match rule.op {
            Op::Custom(kind) => custom::apply(kind, dir, rule, index, value, &mut out)?,
            Op::NodeVersion { .. } => {}
            op => apply_rule(rule, index, op, dir, value, &mut out)?,
        }
    }
    Ok(out)
}

/// The direction as `2019.4 -> 2022.3` or the reverse.
pub fn dir_label(dir: Dir) -> &'static str {
    match dir {
        Dir::Up => "2019.4 -> 2022.3",
        Dir::Down => "2022.3 -> 2019.4",
    }
}

/// Convert one object along `step`.
///
/// The 2019.4 ↔ 2022.3 steps apply the rule table. The 6000.0 steps have no value rule:
/// every class measured in a real 6000.0 bundle has a type tree byte-identical to its
/// 2022.3 one (see [`crate::rules::unity6`]), so the values are carried over unchanged and
/// a class whose 6000.0 delta is not measured is reported instead of silently accepted.
pub fn convert_step(class_id: i32, step: Step, value: &mut Val) -> Result<Conversion> {
    let Some(dir) = step.dir() else {
        let mut out = Conversion::default();
        if rules::unity6::delta(class_id) != Some(rules::unity6::Delta::Unchanged) {
            out.warnings.push(format!(
                "{} (class {}): the {} delta of this class is not measured; its values are \
                 copied unchanged",
                rules::name_or(class_id),
                class_id,
                step.label()
            ));
        }
        return Ok(out);
    };
    convert(class_id, dir, value)
}

fn apply_rule(
    rule: &'static Rule,
    index: usize,
    op: Op,
    dir: Dir,
    value: &mut Val,
    out: &mut Conversion,
) -> Result<()> {
    if rule.path.is_empty() {
        // The root path carries the node version only.
        return Ok(());
    }
    let segments: Vec<&str> = rule.path.split('/').collect();
    walk(value, &segments, &mut |fields, leaf| {
        field_op(rule, index, op, dir, fields, leaf, out);
    });
    Ok(())
}

/// Visit the struct that owns the field at `segments`; `*` iterates array elements.
fn walk(value: &mut Val, segments: &[&str], act: &mut FieldsFn<'_>) {
    let Some((head, rest)) = segments.split_first() else {
        return;
    };
    if *head == "*" {
        if let Val::Arr(items) = value {
            for item in items.iter_mut() {
                walk(item, rest, act);
            }
        }
        return;
    }
    let Val::Obj(fields) = value else {
        return;
    };
    let Some((next, tail)) = rest.split_first() else {
        act(fields, head);
        return;
    };
    let Some((_, child)) = fields.iter_mut().find(|(n, _)| n == head) else {
        return;
    };
    if *next == "*" {
        // `head/*/...`: every element of the array field `head`.
        if let Val::Arr(items) = child {
            for item in items.iter_mut() {
                walk(item, tail, act);
            }
        }
    } else {
        walk(child, rest, act);
    }
}

fn find(fields: &[(String, Val)], name: &str) -> Option<usize> {
    fields.iter().position(|(n, _)| n == name)
}

fn field_op(
    rule: &'static Rule,
    index: usize,
    op: Op,
    dir: Dir,
    fields: &mut Vec<(String, Val)>,
    leaf: &str,
    out: &mut Conversion,
) {
    match (op, dir) {
        (Op::Add(default), Dir::Up) => {
            if find(fields, leaf).is_none() {
                fields.push((leaf.to_owned(), default.to_val()));
                let mut change = Change::new(
                    rule,
                    index,
                    "added",
                    format!("= {}", describe(&default.to_val())),
                );
                // Adding a field loses nothing; only dropping it can.
                change.lost = false;
                out.changes.push(change);
            }
        }
        (Op::Add(default), Dir::Down) => {
            if let Some(i) = find(fields, leaf) {
                let (_, old) = fields.remove(i);
                let mut change = Change::new(rule, index, "dropped", describe(&old));
                change.lost = !default.matches(&old);
                out.changes.push(change);
            }
        }
        (Op::Remove(default), Dir::Up) => {
            if let Some(i) = find(fields, leaf) {
                let (_, old) = fields.remove(i);
                let mut change = Change::new(rule, index, "dropped", describe(&old));
                change.lost = !default.matches(&old);
                out.changes.push(change);
            }
        }
        (Op::Remove(default), Dir::Down) => {
            if find(fields, leaf).is_none() {
                fields.push((leaf.to_owned(), default.to_val()));
                let mut change = Change::new(rule, index, "added", describe(&default.to_val()));
                change.lost = false;
                out.changes.push(change);
            }
        }
        (Op::Rename { to }, dir) => {
            let (from, to) = match dir {
                Dir::Up => (leaf, to),
                Dir::Down => (to, leaf),
            };
            if let Some(i) = find(fields, from) {
                if find(fields, to).is_none() {
                    fields[i].0 = to.to_owned();
                    out.changes.push(Change::new(
                        rule,
                        index,
                        "renamed",
                        format!("`{from}` -> `{to}`"),
                    ));
                }
            }
        }
        (Op::Retype { v19, v22 }, dir) => {
            let target = match dir {
                Dir::Up => v22,
                Dir::Down => v19,
            };
            if let Some(i) = find(fields, leaf) {
                let (new, clamped, from) = narrow(&fields[i].1, target);
                if clamped {
                    let mut change = Change::new(
                        rule,
                        index,
                        "clamped",
                        format!("{} -> {}", describe(&fields[i].1), describe(&new)),
                    );
                    change.lost = true;
                    out.changes.push(change);
                } else if from {
                    let mut change = Change::new(
                        rule,
                        index,
                        "retyped",
                        format!("{} ({})", describe(&new), target.type_name()),
                    );
                    // A representation change loses information only when a value fails to
                    // fit; `narrow` reports that case above.
                    change.lost = false;
                    out.changes.push(change);
                }
                fields[i].1 = new;
            }
        }
        (Op::Keep { v19, v22 }, dir) => {
            if let Some(i) = find(fields, leaf) {
                let (a, b) = (describe(&v19.to_val()), describe(&v22.to_val()));
                let note = if dir == Dir::Up {
                    format!("value kept (2019 wrote {a}, 2022 wrote {b})")
                } else {
                    format!("value kept (2022 wrote {b}, 2019 wrote {a})")
                };
                let mut change = Change::new(rule, index, "kept", note);
                change.lost = false;
                out.changes.push(change);
                let _ = i;
            }
        }
        (Op::Custom(_), _) | (Op::NodeVersion { .. }, _) => {}
    }
}

/// Convert an integer value to `kind`; returns the value, whether it was clamped and
/// whether the representation changed at all.
fn narrow(value: &Val, kind: IntKind) -> (Val, bool, bool) {
    let wide: i128 = match value {
        Val::UInt(u) => i128::from(*u),
        Val::Int(i) => i128::from(*i),
        other => return (other.clone(), false, false),
    };
    let max = i128::from(kind.max());
    let clamped = if kind == IntKind::I32 {
        wide < i128::from(i32::MIN) || wide > max
    } else {
        wide < 0 || wide > max
    };
    let v = wide.clamp(
        if kind == IntKind::I32 {
            i128::from(i32::MIN)
        } else {
            0
        },
        max,
    );
    let changed = !matches!(
        (kind, value),
        (IntKind::I32, Val::Int(_)) | (IntKind::U64 | IntKind::U32, Val::UInt(_))
    );
    let out = match kind {
        IntKind::I32 => Val::Int(v as i64),
        IntKind::U32 | IntKind::U16 | IntKind::U64 => Val::UInt(v as u64),
    };
    (out, clamped, changed)
}

/// A short human rendering of a value, for the report.
pub(crate) fn describe(v: &Val) -> String {
    match v {
        Val::Int(i) => i.to_string(),
        Val::UInt(u) => u.to_string(),
        Val::Bool(b) => b.to_string(),
        Val::Str(s) if s.is_empty() => "\"\"".to_owned(),
        Val::Str(s) => format!("{s:?}"),
        Val::F32(f) => f.to_string(),
        Val::F64(f) => f.to_string(),
        Val::Bytes(b) => format!("<{} bytes>", b.len()),
        Val::Typeless(b) => format!("<typeless {} bytes>", b.len()),
        Val::Arr(a) if a.is_empty() => "[]".to_owned(),
        Val::Arr(a) => format!("<array of {}>", a.len()),
        Val::Obj(f) => format!("<struct of {}>", f.len()),
    }
}

/// The default value of a rule, rendered for reports.
pub fn default_text(op: Op) -> String {
    match op {
        Op::Add(lit) | Op::Remove(lit) => describe(&lit.to_val()),
        Op::Rename { to } => format!("(renamed to `{to}`)"),
        Op::Retype { v19, v22 } => format!("{} <-> {}", v19.type_name(), v22.type_name()),
        Op::NodeVersion { v19, v22 } => format!("serializedVersion {v19} <-> {v22}"),
        Op::Keep { v19, v22 } => format!(
            "kept ({} / {})",
            describe(&v19.to_val()),
            describe(&v22.to_val())
        ),
        Op::Custom(_) => String::new(),
    }
}

/// A literal rendered for reports.
pub fn lit_text(lit: Lit) -> String {
    describe(&lit.to_val())
}
