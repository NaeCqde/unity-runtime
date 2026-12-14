//! Acceptance test: every Unity text asset of the real export round-trips byte for byte.

use std::path::{Path, PathBuf};
use std::time::Instant;

/// Where the full export lives (override with `UNITY_YAML_FIXTURES`).
fn external_dir() -> PathBuf {
    std::env::var_os("UNITY_YAML_FIXTURES").map_or_else(
        || PathBuf::from("/Volumes/D/work/unity-asset-yaml-fixtures"),
        PathBuf::from,
    )
}

fn local_fixtures() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("fixtures dir")
        .map(|e| e.expect("entry").path())
        .collect();
    v.sort();
    v
}

/// `<guid>/asset` files of the external export that are Unity text YAML.
fn external_assets() -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(external_dir()) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .filter_map(|e| e.ok())
        .map(|e| e.path().join("asset"))
        .filter(|p| {
            std::fs::read(p)
                .is_ok_and(|b| b.starts_with(b"%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:"))
        })
        .collect();
    v.sort();
    v
}

/// Returns `Err(first differing line)` when the round trip is not byte-identical.
fn round_trip(path: &Path) -> Result<(usize, f64), String> {
    let text = std::fs::read_to_string(path).expect("read fixture");
    let t = Instant::now();
    let docs = unity_asset_yaml::parse(&text).map_err(|e| format!("{}: {e:#}", path.display()))?;
    let parse_secs = t.elapsed().as_secs_f64();
    let out = unity_asset_yaml::to_string(&docs);
    if out == text {
        return Ok((docs.len(), parse_secs));
    }
    let (n, (a, b)) = text
        .lines()
        .zip(out.lines())
        .enumerate()
        .find(|(_, (a, b))| a != b)
        .unwrap_or((0, ("<length differs>", "<length differs>")));
    Err(format!(
        "{}: line {}: {a:?} vs {b:?}",
        path.display(),
        n + 1
    ))
}

#[test]
fn copied_fixtures_round_trip() {
    let files = local_fixtures();
    assert_eq!(files.len(), 13, "13 small fixtures are checked in");
    for f in &files {
        round_trip(f).unwrap_or_else(|e| panic!("{e}"));
    }
}

#[test]
fn all_sixteen_export_assets_round_trip() {
    let files = external_assets();
    if files.is_empty() {
        eprintln!("skipping: {} not available", external_dir().display());
        return;
    }
    assert_eq!(files.len(), 16, "the export has 16 Unity text assets");
    let mut docs = 0;
    for f in &files {
        let (n, secs) = round_trip(f).unwrap_or_else(|e| panic!("{e}"));
        docs += n;
        let limit = if cfg!(debug_assertions) { 5.0 } else { 0.5 };
        assert!(secs < limit, "{} parsed in {secs}s", f.display());
    }
    assert!(docs > 100, "{docs} documents");
    eprintln!("{} assets, {docs} documents byte-identical", files.len());
}
