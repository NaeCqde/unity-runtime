//! Round trips of the real fixtures on this machine (skipped when they are missing).

use std::io::Read;
use std::path::Path;
use unity_asset_package::Package;

/// A package extracted by Unity (28 GUID directories, 6 of them folders).
const FIXTURES: &str = "/Volumes/D/work/unity-asset-yaml-fixtures";

/// `.unitypackage` files written by Unity 2019 and 2022 (15 assets each).
const PACKAGES: &str = "/Volumes/D/work/unity-version-diff/packages";

#[test]
fn real_package_survives_write_and_read() {
    if !Path::new(FIXTURES).is_dir() {
        eprintln!("skipped: {FIXTURES} is missing");
        return;
    }
    let original = Package::from_dir(FIXTURES).unwrap();
    assert!(original.len() >= 28, "only {} entries", original.len());
    assert!(original.problems().is_empty(), "{:?}", original.problems());
    // No two entries share a pathname, so the index covers every entry.
    assert_eq!(original.by_path().len(), original.len());
    assert_eq!(original.folders().count(), 6);
    let mat = "Assets/harusamezakka/Shabon Angel Set/02_mat/New Material.mat";
    assert!(original.get_by_path(mat).is_some(), "{mat} is not indexed");

    let bytes = original.to_bytes().unwrap();
    let again = Package::from_bytes(&bytes).unwrap();
    assert_eq!(original.len(), again.len());
    for ((ga, ea), (gb, eb)) in original.entries().zip(again.entries()) {
        assert_eq!(ga, gb, "entry order");
        assert_eq!(ea.asset_bytes, eb.asset_bytes, "{ga} asset");
        assert_eq!(ea.meta.text(), eb.meta.text(), "{ga} meta");
        assert_eq!(ea.pathname, eb.pathname, "{ga} pathname");
        assert_eq!(ea.preview, eb.preview, "{ga} preview");
    }
    // Writing the re-read package is byte-stable.
    assert_eq!(bytes, again.to_bytes().unwrap());
}

#[test]
fn unpack_then_load_gives_the_same_package() {
    if !Path::new(FIXTURES).is_dir() {
        eprintln!("skipped: {FIXTURES} is missing");
        return;
    }
    let original = Package::from_dir(FIXTURES).unwrap();
    let dir =
        std::env::temp_dir().join(format!("unity-asset-package-unpack-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    original.unpack(&dir).unwrap();
    let loaded = Package::from_dir(&dir).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(original.to_bytes().unwrap(), loaded.to_bytes().unwrap());
}

#[test]
fn unity_made_packages_round_trip() {
    for name in ["2019-fixtures.unitypackage", "2022-fixtures.unitypackage"] {
        let path = Path::new(PACKAGES).join(name);
        if !path.is_file() {
            eprintln!("skipped: {} is missing", path.display());
            continue;
        }
        let package = Package::read(&path).unwrap();
        // The two fixture sets hold 15 assets each, all files (no folders).
        assert!(
            package.len() >= 15,
            "{name}: only {} entries",
            package.len()
        );
        assert!(
            package.problems().is_empty(),
            "{name}: {:?}",
            package.problems()
        );
        assert_eq!(package.by_path().len(), package.len(), "{name}");
        assert!(
            package
                .get_by_path("Assets/fixtures/mat_standard.mat")
                .is_some(),
            "{name}: known path is not indexed"
        );
        assert_eq!(package.folders().count(), 0, "{name}");

        let bytes = package.to_bytes().unwrap();
        let again = Package::from_bytes(&bytes).unwrap();
        assert_eq!(again.len(), package.len(), "{name}");
        assert_eq!(
            bytes,
            again.to_bytes().unwrap(),
            "{name}: write is not byte-identical"
        );

        // The same archive without the gzip wrapper loads to the same package.
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .read_to_end(&mut raw)
            .unwrap();
        let plain = Package::from_bytes(&raw).unwrap();
        assert_eq!(
            plain.to_bytes().unwrap(),
            bytes,
            "{name}: plain tar input differs"
        );
    }
}
