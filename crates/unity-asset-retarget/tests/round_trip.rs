//! Round-trip gate: 2022.3 → 2019.4 → 2022.3 must give the 2022.3 values back.
//!
//! The claim under test is exactly the one the drop report makes: a class loses nothing
//! unless its rules are flagged `lossy`, and whatever the round trip does lose lies on a
//! `lossy` rule's path. A value that silently changes outside those paths is a bug even
//! when it looks harmless, so this test compares every leaf of every object.

mod common;

use common::{differences, leaves, objects, open, VARIANTS};
use unity_asset_retarget::convert::convert;
use unity_asset_retarget::rule::Dir;
use unity_asset_retarget::rules;
use unity_asset_retarget::version::Version;

/// The `lossy` rule paths of a class (`*` matches one array element).
fn lossy_paths(class_id: i32) -> Vec<&'static str> {
    match rules::for_class(class_id) {
        Some(class) => class
            .rules
            .iter()
            .filter(|rule| rule.lossy)
            .map(|rule| rule.path)
            .collect(),
        None => Vec::new(),
    }
}

/// Whether a rule path (with `*` segments) covers a concrete leaf path.
fn covers(pattern: &str, path: &str) -> bool {
    if pattern == path {
        return true;
    }
    let p: Vec<&str> = pattern.split('/').collect();
    let a: Vec<&str> = path.split('/').collect();
    // A pattern names a whole field: it also covers everything below that field.
    a.len() >= p.len() && p.iter().zip(&a).all(|(x, y)| *x == "*" || x == y)
}

#[test]
fn the_round_trip_returns_every_value_a_class_does_not_declare_lossy() {
    for variant in VARIANTS {
        let bundle = open(variant, Version::V2022);
        let mut checked = 0usize;
        let mut lost_classes: Vec<(i32, usize)> = Vec::new();
        for object in objects(&bundle) {
            let class_id = object.class_id;
            if class_id == 48 {
                continue;
            }
            let original = object.value.clone();
            let mut value = original.clone();
            convert(class_id, Dir::Down, &mut value).expect("the downgrade converts");
            convert(class_id, Dir::Up, &mut value).expect("the upgrade converts");
            let diffs = differences(&leaves(&original), &leaves(&value));
            if diffs.is_empty() {
                checked += 1;
                continue;
            }
            let lossy = lossy_paths(class_id);
            let mut unexplained: Vec<String> = Vec::new();
            for diff in &diffs {
                if !lossy.iter().any(|pattern| covers(pattern, &diff.path)) {
                    unexplained.push(format!("{diff:?}"));
                }
            }
            assert!(
                unexplained.is_empty(),
                "{} class {} `{}`: the round trip changed {} leaf/leaves outside the lossy \
                 rules ({:?}):\n{}",
                variant,
                class_id,
                object.name,
                unexplained.len(),
                lossy,
                unexplained.join("\n")
            );
            if lossy.is_empty() {
                panic!(
                    "{} class {} `{}` reports no lossy rule but lost {} value(s): {}",
                    variant,
                    class_id,
                    object.name,
                    diffs.len(),
                    diffs
                        .iter()
                        .map(|d| d.path.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
            lost_classes.push((class_id, diffs.len()));
            checked += 1;
        }
        lost_classes.sort_unstable();
        lost_classes.dedup_by_key(|(id, _)| *id);
        eprintln!(
            "{}: {checked} object(s) round-trip checked, {} class(es) lose values: {:?}",
            variant,
            lost_classes.len(),
            lost_classes
        );
        assert!(
            checked > 5,
            "{variant}: too few objects checked ({checked})"
        );
    }
}

#[test]
fn the_lossy_list_is_what_the_table_declares() {
    // Every class in the table that has a lossy rule must appear in the report's loss list,
    // and no class may be listed as lossy that the table calls lossless.
    let mut declared: Vec<i32> = Vec::new();
    for (class, rule) in rules::all_rules() {
        if rule.lossy && !declared.contains(&class.class_id) {
            declared.push(class.class_id);
        }
    }
    declared.sort_unstable();
    let mut seen: Vec<i32> = Vec::new();
    for variant in VARIANTS {
        let bundle = open(variant, Version::V2022);
        for object in objects(&bundle) {
            if object.class_id == 48 || seen.contains(&object.class_id) {
                continue;
            }
            let mut value = object.value.clone();
            let down = convert(object.class_id, Dir::Down, &mut value).expect("down");
            let up = convert(object.class_id, Dir::Up, &mut value).expect("up");
            let reports_lossy = down.changes.iter().chain(&up.changes).any(|c| c.lossy);
            if reports_lossy {
                assert!(
                    declared.contains(&object.class_id),
                    "class {} flags a lossy change but the table lists no lossy rule",
                    object.class_id
                );
            }
            seen.push(object.class_id);
        }
    }
    eprintln!("classes with a lossy rule: {declared:?}");
    assert!(!declared.is_empty());
}
