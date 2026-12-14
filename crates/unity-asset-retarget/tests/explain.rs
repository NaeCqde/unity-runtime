//! Offline gate: the rule table must explain every difference between the 2019.4 and the
//! 2022.3 fixture the two editors built from the same sources, in both directions.
//!
//! The fixtures are the three AssetBundles (uncompressed, lz4, lzma) produced on
//! 2026-12-03 by 2019.4.31f1 and 2022.3.22f1, copied into `tests/data`. Every object is
//! read as a [`unity_asset_io::Val`] tree, converted with the rule table and compared leaf by
//! leaf with the other version's object of the same class and name: a path that still
//! differs is a rule gap and fails the test with the offending path.
//!
//! Two classes are handled separately:
//! * the AssetBundle table (142) names path ids each editor assigns at random, so only its
//!   layout is compared, not its values;
//! * the Shader (48) is declared unconvertible, so its bytes are kept and not compared.

mod common;

use common::{comparable, differences, objects, open, pairs, Diff, VARIANTS, VOLATILE};
use unity_asset_retarget::convert::convert;
use unity_asset_retarget::rule::Dir;
use unity_asset_retarget::rules;
use unity_asset_retarget::version::Version;

/// objects compared, rule hits, kept-by-value paths, unverified-covered paths, gaps,
/// raw differing leaves, raw differing leaves that sit on a rule path.
type Report5 = (usize, usize, usize, usize, Vec<String>, usize, usize);

/// Every path a class's rules claim: the rule paths plus the name a rename produces, since
/// the two versions call the same field differently.
fn claims(class_id: i32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(class) = rules::for_class(class_id) {
        for rule in class.rules {
            out.push(rule.path.to_owned());
            if let unity_asset_retarget::rule::Op::Rename { to } = rule.op {
                let mut segments: Vec<&str> = rule.path.split('/').collect();
                let _ = segments.pop();
                segments.push(to);
                out.push(segments.join("/"));
            }
        }
    }
    out
}

/// Whether a diff path is the path of a rule (`*` matches one array index segment).
fn covered(diff_path: &str, rule_path: &str) -> bool {
    fn strip(segment: &str) -> &str {
        match segment.find('[') {
            Some(i) => &segment[..i],
            None => segment,
        }
    }
    let rule: Vec<&str> = rule_path.split('/').collect();
    let diff: Vec<&str> = diff_path.split('/').map(strip).collect();
    // A rule names a field: it also owns everything below that field, so a shorter rule
    // path covers the leaves of its sub-structure.
    rule.len() <= diff.len()
        && rule
            .iter()
            .zip(&diff)
            .all(|(a, b)| *a == "*" || a == b || b.starts_with(a))
}

/// The differences that remain after converting the source tree with the rule table.
///
/// Diffs on paths the table reported as `kept` are counted as explained: those are fields
/// whose *value* the editors disagree on (project colour space, aniso level), not fields
/// that the version changed, and the conversion deliberately keeps the source value.
fn residual(variant: &str, dir: Dir) -> Report5 {
    let (from, to) = match dir {
        Dir::Up => (Version::V2019, Version::V2022),
        Dir::Down => (Version::V2022, Version::V2019),
    };
    let source = open(variant, from);
    let target = open(variant, to);
    let mut compared = 0usize;
    let mut explained = 0usize;
    let mut raw_total = 0usize;
    let mut raw_explained = 0usize;
    let mut kept_total = 0usize;
    let mut unverified_total = 0usize;
    let mut out = Vec::new();
    for (mut left, right) in pairs(&source, &target) {
        let class_id = left.class_id;
        if class_id == 48 {
            continue;
        }
        if VOLATILE.contains(&class_id) {
            // Same field paths, different path ids: compare the shape only.
            let a = comparable(&left.value);
            let b = comparable(&right.value);
            let (ak, bk): (Vec<&String>, Vec<&String>) = (a.keys().collect(), b.keys().collect());
            if ak != bk {
                out.push(format!(
                    "{variant} {class_id} `{}` #{}: the path layout differs",
                    left.name, left.ordinal
                ));
            }
            continue;
        }
        let before = comparable(&left.value);
        let raw = differences(&before, &comparable(&right.value));
        let mut unclaimed = 0usize;
        let claimed_paths = claims(class_id);
        for diff in &raw {
            let claimed = claimed_paths.iter().any(|path| covered(&diff.path, path));
            if claimed {
                raw_explained += 1;
            } else {
                unclaimed += 1;
            }
        }
        raw_total += raw.len();
        if unclaimed > 0 {
            let paths: Vec<&str> = raw
                .iter()
                .filter(|diff| !claimed_paths.iter().any(|path| covered(&diff.path, path)))
                .map(|diff| diff.path.as_str())
                .collect();
            out.push(format!(
                "{variant} {class_id} `{}`: {unclaimed} differing path(s) belong to no rule: {paths:?}",
                left.name
            ));
        }
        let conversion = match convert(class_id, dir, &mut left.value) {
            Ok(c) => c,
            Err(e) => {
                out.push(format!("{variant} class {class_id}: {e}"));
                continue;
            }
        };
        compared += 1;
        explained += conversion.changes.len();
        let mut kept: Vec<String> = Vec::new();
        for change in &conversion.changes {
            if change.action == "kept" {
                kept.push(change.path.clone());
                kept_total += 1;
            }
        }
        let after = comparable(&left.value);
        let unverified: Vec<&'static str> = rules::for_class(class_id)
            .map(|c| {
                c.rules
                    .iter()
                    .filter(|r| !r.verified)
                    .map(|r| r.path)
                    .collect()
            })
            .unwrap_or_default();
        let mut diffs: Vec<Diff> = Vec::new();
        for diff in differences(&after, &comparable(&right.value)) {
            if kept.iter().any(|rule_path| covered(&diff.path, rule_path)) {
                continue;
            }
            if unverified
                .iter()
                .any(|rule_path| covered(&diff.path, rule_path))
            {
                unverified_total += 1;
                continue;
            }
            diffs.push(diff);
        }
        out.extend(diffs.iter().map(|d| {
            format!(
                "{variant} {class_id} `{}` #{}: {}",
                left.name,
                left.ordinal,
                d.describe()
            )
        }));
        if !out.is_empty() {
            return (
                compared,
                explained,
                kept_total,
                unverified_total,
                out,
                raw_total,
                raw_explained,
            );
        }
    }
    (
        compared,
        explained,
        kept_total,
        unverified_total,
        out,
        raw_total,
        raw_explained,
    )
}

#[test]
fn every_difference_is_explained_upwards() {
    for variant in VARIANTS {
        let (compared, explained, kept, unverified, gaps, raw, raw_explained) =
            residual(variant, Dir::Up);
        assert!(
            compared > 5,
            "{}: only {} object(s) compared, the fixture pairing is broken",
            variant,
            compared
        );
        eprintln!(
            "{variant} 2019 -> 2022: {compared} objects, {explained} rule hits, \
             {kept} kept-by-value, {unverified} covered by an unverified default, \
             {raw_explained}/{raw} differing leaves on a rule path"
        );
        assert!(
            gaps.is_empty(),
            "{} field(s) differ after converting {} to 2022.3:\n{}",
            gaps.len(),
            variant,
            gaps.join("\n")
        );
    }
}

#[test]
fn every_difference_is_explained_downwards() {
    for variant in VARIANTS {
        let (compared, explained, kept, unverified, gaps, raw, raw_explained) =
            residual(variant, Dir::Down);
        assert!(
            compared > 5,
            "{}: only {} object(s) compared, the fixture pairing is broken",
            variant,
            compared
        );
        eprintln!(
            "{variant} 2022 -> 2019: {compared} objects, {explained} rule hits, \
             {kept} kept-by-value, {unverified} covered by an unverified default, \
             {raw_explained}/{raw} differing leaves on a rule path"
        );
        assert!(
            gaps.is_empty(),
            "{} field(s) differ after converting {} to 2019.4:\n{}",
            gaps.len(),
            variant,
            gaps.join("\n")
        );
    }
}

#[test]
fn type_tables_and_headers_match_the_editors() {
    for variant in VARIANTS {
        for version in [Version::V2019, Version::V2022] {
            let bundle = open(variant, version);
            let summary = unity_asset_retarget::check::check(&bundle, version);
            assert!(
                summary.ok,
                "{} {} is not clean against itself: {:#?}",
                variant, version, summary.problems
            );
            assert!(
                summary.checked > 0,
                "{} {}: nothing checked",
                variant,
                version
            );
        }
    }
}

#[test]
fn the_two_versions_really_differ() {
    // Guard against a fixture copies mistake: the paired bundles must not be equal.
    for variant in VARIANTS {
        let a = open(variant, Version::V2019);
        let b = open(variant, Version::V2022);
        assert_ne!(a.header().version, b.header().version, "{variant}");
        assert_ne!(
            a.files()[0].unity_version(),
            b.files()[0].unity_version(),
            "{variant}"
        );
        let mut different = 0usize;
        for (l, r) in pairs(&a, &b) {
            if !differences(&comparable(&l.value), &comparable(&r.value)).is_empty() {
                different += 1;
            }
        }
        assert!(
            different > 3,
            "{variant}: only {different} object(s) differ between the versions"
        );
        assert!(
            objects(&a).len() > 5,
            "{variant}: the 2019 fixture reads too few objects"
        );
    }
}
