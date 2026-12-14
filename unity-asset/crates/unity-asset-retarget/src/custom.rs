//! The conversions that are not a single field operation (see [`crate::rule::Custom`]).
//!
//! Each one walks from the object root itself, because the fields it needs are siblings of
//! the rule's path rather than the path's own value. All of them follow the same contract:
//! never fail on unusual input, record what was lost, and leave a value the target type
//! tree can encode.

use crate::convert::{Change, Conversion};
use crate::rule::{Custom, Dir, Rule};
use anyhow::Result;
use unity_asset_io::Val;

/// Apply one custom conversion to `root`.
pub fn apply(
    kind: Custom,
    dir: Dir,
    rule: &'static Rule,
    index: usize,
    root: &mut Val,
    out: &mut Conversion,
) -> Result<()> {
    let mut target = Target { rule, index, out };
    match kind {
        Custom::MaterialKeywords => keywords(dir, root, &mut target),
        Custom::MaterialInts => ints(dir, root, &mut target),
        Custom::StreamedClipCounts => clip_counts(dir, root, &mut target),
        Custom::DepthFormat => depth(dir, root, &mut target),
    }
    Ok(())
}

/// Where a custom conversion records what it did.
struct Target<'a> {
    rule: &'static Rule,
    index: usize,
    out: &'a mut Conversion,
}

impl Target<'_> {
    fn record(&mut self, action: &'static str, detail: String, lost: bool) {
        let mut change = Change::new(self.rule, self.index, action, detail);
        change.lost = lost;
        self.out.changes.push(change);
    }
}

/// The struct at a plain `/`-separated path (`*` is not used by custom rules).
fn dig_mut<'a>(root: &'a mut Val, path: &str) -> Option<&'a mut Vec<(String, Val)>> {
    let mut cur = root;
    for name in path.split('/') {
        let fields = match cur {
            Val::Obj(f) => f,
            _ => return None,
        };
        cur = &mut fields.iter_mut().find(|(n, _)| n == name)?.1;
    }
    match cur {
        Val::Obj(f) => Some(f),
        _ => None,
    }
}

fn get<'a>(fields: &'a [(String, Val)], name: &str) -> Option<&'a Val> {
    fields.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn take(fields: &mut Vec<(String, Val)>, name: &str) -> Option<Val> {
    fields
        .iter()
        .position(|(n, _)| n == name)
        .map(|i| fields.remove(i).1)
}

fn set(fields: &mut Vec<(String, Val)>, name: &str, value: Val) {
    match fields.iter_mut().find(|(n, _)| n == name) {
        Some((_, v)) => *v = value,
        None => fields.push((name.to_owned(), value)),
    }
}

fn strings(v: Option<&Val>) -> Vec<String> {
    match v {
        Some(Val::Arr(items)) => items
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// Material: `m_ShaderKeywords` (2019) <-> `m_ValidKeywords` + `m_InvalidKeywords` (2022).
fn keywords(dir: Dir, root: &mut Val, target: &mut Target<'_>) {
    let Val::Obj(fields) = root else {
        return;
    };
    match dir {
        Dir::Up => {
            let Some(Val::Str(text)) = take(fields, "m_ShaderKeywords") else {
                return;
            };
            let valid: Vec<Val> = text
                .split_whitespace()
                .map(|k| Val::Str(k.to_owned()))
                .collect();
            let n = valid.len();
            set(fields, "m_ValidKeywords", Val::Arr(valid));
            set(fields, "m_InvalidKeywords", Val::Arr(Vec::new()));
            target.record(
                "custom",
                format!("`m_ShaderKeywords` ({n} keywords) -> `m_ValidKeywords`; none can be known to be invalid"),
                false,
            );
        }
        Dir::Down => {
            let valid = strings(get(fields, "m_ValidKeywords"));
            let invalid = strings(get(fields, "m_InvalidKeywords"));
            take(fields, "m_ValidKeywords");
            take(fields, "m_InvalidKeywords");
            let joined = valid
                .iter()
                .chain(invalid.iter())
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
            set(fields, "m_ShaderKeywords", Val::Str(joined));
            target.record(
                "custom",
                format!(
                    "`m_ValidKeywords` ({}) + `m_InvalidKeywords` ({}) -> one `m_ShaderKeywords` string",
                    valid.len(),
                    invalid.len()
                ),
                !invalid.is_empty(),
            );
        }
    }
}

/// Material: `m_SavedProperties.m_Ints` (2022) has no 2019 slot; values move to `m_Floats`.
fn ints(dir: Dir, root: &mut Val, target: &mut Target<'_>) {
    let Some(saved) = dig_mut(root, "m_SavedProperties") else {
        return;
    };
    match dir {
        Dir::Up => {
            if get(saved, "m_Ints").is_none() {
                set(saved, "m_Ints", Val::Arr(Vec::new()));
                target.record("added", "`m_Ints` = []".to_owned(), false);
            }
        }
        Dir::Down => {
            let Some(Val::Arr(entries)) = take(saved, "m_Ints") else {
                return;
            };
            let floats = saved
                .iter_mut()
                .find(|(n, _)| n == "m_Floats")
                .map(|(_, v)| v);
            let Some(Val::Arr(floats)) = floats else {
                target.record(
                    "dropped",
                    "`m_Ints` dropped: the object has no `m_Floats` to fold into".to_owned(),
                    !entries.is_empty(),
                );
                return;
            };
            let mut names: Vec<String> = floats
                .iter()
                .filter_map(|e| e.get("first").and_then(|v| v.as_str()).map(str::to_owned))
                .collect();
            let mut moved = 0usize;
            for entry in entries {
                let Some(name) = entry.get("first").and_then(|v| v.as_str()) else {
                    continue;
                };
                if names.iter().any(|n| n == name) {
                    continue;
                }
                let Some(value) = entry.get("second").and_then(|v| v.as_i64()) else {
                    continue;
                };
                names.push(name.to_owned());
                floats.push(Val::Obj(vec![
                    ("first".to_owned(), Val::Str(name.to_owned())),
                    ("second".to_owned(), Val::F32(value as f32)),
                ]));
                moved += 1;
            }
            target.record(
                "custom",
                format!("`m_Ints` ({moved} integer properties) folded into `m_Floats` as floats"),
                moved > 0,
            );
        }
    }
}

/// AnimationClip: `m_StreamedClip.curveCount` (`unsigned int` in 2019, `UInt16` + the new
/// `discreteCurveCount` in 2022).
fn clip_counts(dir: Dir, root: &mut Val, target: &mut Target<'_>) {
    let Some(streamed) = dig_mut(root, "m_MuscleClip/m_Clip/data/m_StreamedClip") else {
        return;
    };
    match dir {
        Dir::Up => {
            if let Some(v) = streamed
                .iter_mut()
                .find(|(n, _)| n == "curveCount")
                .map(|(_, v)| v)
            {
                let n = v.as_u32().unwrap_or(0);
                *v = Val::UInt(u64::from(n.min(u32::from(u16::MAX))));
                if n > u32::from(u16::MAX) {
                    target.record("clamped", format!("curveCount {n} -> {}", u16::MAX), true);
                }
            }
            if get(streamed, "discreteCurveCount").is_none() {
                set(streamed, "discreteCurveCount", Val::UInt(0));
                target.record(
                    "added",
                    "`discreteCurveCount` = 0 (field added in 2022)".to_owned(),
                    false,
                );
            }
        }
        Dir::Down => {
            if let Some(v) = take(streamed, "discreteCurveCount") {
                let n = v.as_u32().unwrap_or(0);
                target.record(
                    "dropped",
                    format!("`discreteCurveCount` = {n} has no 2019 slot"),
                    n != 0,
                );
            }
            if let Some(v) = streamed
                .iter_mut()
                .find(|(n, _)| n == "curveCount")
                .map(|(_, v)| v)
            {
                let n = v.as_u32().unwrap_or(0);
                *v = Val::UInt(u64::from(n));
            }
        }
    }
}

/// RenderTexture: `m_DepthFormat` (enum) <-> `m_DepthStencilFormat` (GraphicsFormat).
fn depth(dir: Dir, root: &mut Val, target: &mut Target<'_>) {
    let Val::Obj(fields) = root else {
        return;
    };
    let (from, to) = match dir {
        Dir::Up => ("m_DepthFormat", "m_DepthStencilFormat"),
        Dir::Down => ("m_DepthStencilFormat", "m_DepthFormat"),
    };
    let Some(value) = take(fields, from) else {
        return;
    };
    let n = value.as_u32().unwrap_or(0);
    let mapped = match (dir, n) {
        (_, 0) => 0,
        (Dir::Up, 1) => 90,
        (Dir::Down, 90) => 1,
        _ => n,
    };
    set(fields, to, Val::Int(i64::from(mapped)));
    if mapped == n && n != 0 {
        let mut change = Change::new(
            target.rule,
            target.index,
            "renamed",
            format!(
                "`{from}` = {n} -> `{to}` = {n}: no measured mapping for this value, number kept"
            ),
        );
        change.lost = true;
        change.verified = false;
        target.out.changes.push(change);
    } else {
        target.record(
            "renamed",
            format!("`{from}` = {n} -> `{to}` = {mapped}"),
            false,
        );
    }
}
