//! Damaged and third-party archives: reading never panics, recovers what it can, and records
//! every irregularity through [`Package::problems`].
//!
//! The archives are assembled by hand (a minimal ustar writer in this file) so that names
//! and contents can be irregular in ways the crate's own writer cannot produce.

use std::io::Write;
use unity_asset_package::{Guid, Meta, Package};

const G: &str = "0123456789abcdef0123456789abcdef";

const DIR: u8 = b'5';
const FILE: u8 = b'0';

fn g(guid: &str) -> Guid {
    Guid::parse(guid).expect("test guid")
}

fn dir_name(guid: &str) -> String {
    format!("{guid}/")
}

fn file_name(guid: &str, file: &str) -> String {
    format!("{guid}/{file}")
}

fn meta_of(guid: &str) -> String {
    Meta::prefab(&g(guid)).text().to_owned()
}

fn folder_meta_of(guid: &str) -> String {
    Meta::folder(&g(guid)).text().to_owned()
}

/// A list of tar entries being assembled.
#[derive(Default)]
struct Raw(Vec<(String, u8, Vec<u8>)>);

impl Raw {
    fn dir(self, name: &str) -> Raw {
        self.push(name, DIR, b"")
    }

    fn file(self, name: &str, data: &[u8]) -> Raw {
        self.push(name, FILE, data)
    }

    fn push(mut self, name: &str, flag: u8, data: &[u8]) -> Raw {
        self.0.push((name.to_owned(), flag, data.to_vec()));
        self
    }

    fn tar(self) -> Vec<u8> {
        let entries: Vec<(&str, u8, &[u8])> = self
            .0
            .iter()
            .map(|(name, flag, data)| (name.as_str(), *flag, data.as_slice()))
            .collect();
        tar(&entries)
    }
}

/// A plain ustar archive.
fn tar(entries: &[(&str, u8, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for &(name, flag, data) in entries {
        assert!(name.len() <= 100, "test entry name too long: {name}");
        out.extend_from_slice(&header(name, flag, data));
        out.extend_from_slice(data);
        out.resize(out.len() + (512 - data.len() % 512) % 512, 0);
    }
    out.resize(out.len() + 1024, 0);
    out
}

fn header(name: &str, flag: u8, data: &[u8]) -> [u8; 512] {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name.as_bytes());
    octal(&mut h[100..108], 0o644);
    octal(&mut h[108..116], 0);
    octal(&mut h[116..124], 0);
    octal(&mut h[124..136], data.len() as u64);
    octal(&mut h[136..148], 1_704_067_200);
    h[148..156].fill(b' ');
    h[156] = flag;
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..154].copy_from_slice(format!("{sum:06o}").as_bytes());
    h[154] = 0;
    h[155] = b' ';
    h
}

/// `width - 1` octal digits followed by a NUL.
fn octal(field: &mut [u8], value: u64) {
    let width = field.len() - 1;
    let text = format!("{value:0width$o}");
    field[..width].copy_from_slice(&text.as_bytes()[text.len() - width..]);
    field[width] = 0;
}

fn gz(raw: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::new(6));
    encoder.write_all(raw).expect("gzip in memory");
    encoder.finish().expect("gzip in memory")
}

/// A valid package with one file asset, ready to be damaged.
fn valid() -> Raw {
    Raw::default()
        .dir(&dir_name(G))
        .file(&file_name(G, "asset"), b"body")
        .file(&file_name(G, "asset.meta"), meta_of(G).as_bytes())
        .file(&file_name(G, "pathname"), b"Assets/a.prefab")
}

fn load(raw: Raw) -> Package {
    Package::from_bytes(&gz(&raw.tar())).expect("the archive loads")
}

fn has_problem(pkg: &Package, needle: &str) -> bool {
    pkg.problems().iter().any(|p| p.contains(needle))
}

#[test]
fn plain_tar_loads_like_gzip() {
    let raw = valid().tar();
    let plain = Package::from_bytes(&raw).expect("plain tar loads");
    assert_eq!(plain.len(), 1);
    assert!(plain.problems().is_empty(), "{:?}", plain.problems());
    assert_eq!(
        plain.get(&g(G)).map(|e| e.pathname.as_str()),
        Some("Assets/a.prefab")
    );
    assert_eq!(
        plain.to_bytes().unwrap(),
        Package::from_bytes(&gz(&raw)).unwrap().to_bytes().unwrap()
    );
}

#[test]
fn leading_dot_slash_is_stripped() {
    let raw = Raw::default()
        .dir(&format!("./{G}/"))
        .file(&format!("./{G}/asset"), b"body")
        .file(&format!("./{G}/asset.meta"), meta_of(G).as_bytes())
        .file(&format!("./{G}/pathname"), b"Assets/a.prefab")
        .tar();
    let pkg = Package::from_bytes(&raw).expect("loads");
    assert_eq!(pkg.len(), 1);
    assert!(pkg.problems().is_empty(), "{:?}", pkg.problems());
}

#[test]
fn crlf_pathname_is_trimmed_without_a_problem() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"body")
            .file(&file_name(G, "asset.meta"), meta_of(G).as_bytes())
            .file(&file_name(G, "pathname"), b"Assets/a.prefab\r\n"),
    );
    assert_eq!(pkg.get(&g(G)).unwrap().pathname, "Assets/a.prefab");
    assert!(pkg.problems().is_empty(), "{:?}", pkg.problems());
}

#[test]
fn extra_lines_in_pathname_are_recorded_and_dropped() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"body")
            .file(&file_name(G, "asset.meta"), meta_of(G).as_bytes())
            .file(
                &file_name(G, "pathname"),
                b"Assets/a.prefab\nAssets/b.prefab",
            ),
    );
    assert_eq!(pkg.get(&g(G)).unwrap().pathname, "Assets/a.prefab");
    assert!(has_problem(&pkg, "extra line"), "{:?}", pkg.problems());
}

#[test]
fn non_utf8_text_is_lossy_and_recorded() {
    let mut meta = meta_of(G).into_bytes();
    meta.push(0xff);
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"body")
            .file(&file_name(G, "asset.meta"), &meta)
            .file(&file_name(G, "pathname"), b"Assets/\xff.prefab"),
    );
    let entry = pkg.get(&g(G)).unwrap();
    assert!(entry.pathname.contains('\u{fffd}'), "{:?}", entry.pathname);
    assert!(
        has_problem(&pkg, "pathname: not UTF-8"),
        "{:?}",
        pkg.problems()
    );
    assert!(
        has_problem(&pkg, "asset.meta: not UTF-8"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn missing_pathname_is_recorded() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"body")
            .file(&file_name(G, "asset.meta"), meta_of(G).as_bytes()),
    );
    assert_eq!(pkg.len(), 1);
    assert_eq!(pkg.get(&g(G)).unwrap().pathname, "");
    assert!(
        has_problem(&pkg, "pathname: missing"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn missing_meta_is_recorded() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"body")
            .file(&file_name(G, "pathname"), b"Assets/a.prefab"),
    );
    assert_eq!(pkg.len(), 1);
    assert!(pkg.get(&g(G)).unwrap().meta.text().is_empty());
    assert!(
        has_problem(&pkg, "asset.meta: missing"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn missing_asset_is_a_folder_without_a_problem() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset.meta"), folder_meta_of(G).as_bytes())
            .file(&file_name(G, "pathname"), b"Assets/Folder"),
    );
    assert!(pkg.get(&g(G)).unwrap().asset_bytes.is_none());
    assert_eq!(pkg.folders().count(), 1);
    assert!(pkg.problems().is_empty(), "{:?}", pkg.problems());
}

#[test]
fn empty_asset_file_is_kept_and_recorded() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"")
            .file(&file_name(G, "asset.meta"), meta_of(G).as_bytes())
            .file(&file_name(G, "pathname"), b"Assets/a.prefab"),
    );
    assert_eq!(pkg.get(&g(G)).unwrap().asset_bytes, Some(Vec::new()));
    assert!(
        has_problem(&pkg, "asset: empty file"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn duplicated_file_last_one_wins() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"first")
            .file(&file_name(G, "asset"), b"second")
            .file(&file_name(G, "asset.meta"), meta_of(G).as_bytes())
            .file(&file_name(G, "pathname"), b"Assets/a.prefab"),
    );
    assert_eq!(
        pkg.get(&g(G)).unwrap().asset_bytes.as_deref(),
        Some(b"second".as_slice())
    );
    assert!(
        has_problem(&pkg, "appears more than once"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn duplicated_guid_directory_is_recorded() {
    let pkg = load(
        Raw::default()
            .dir(&dir_name(G))
            .dir(&dir_name(G))
            .file(&file_name(G, "asset"), b"body")
            .file(&file_name(G, "asset.meta"), meta_of(G).as_bytes())
            .file(&file_name(G, "pathname"), b"Assets/a.prefab"),
    );
    assert_eq!(pkg.len(), 1);
    assert!(
        has_problem(&pkg, "GUID directory appears more than once"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn empty_guid_directory_is_recorded() {
    let pkg = load(Raw::default().dir(&dir_name(G)));
    assert!(pkg.is_empty());
    assert!(
        has_problem(&pkg, "GUID directory has no files"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn unknown_file_in_a_guid_directory_is_skipped() {
    let pkg = load(valid().file(&file_name(G, "notes.txt"), b"hello"));
    assert_eq!(pkg.len(), 1);
    assert_eq!(pkg.skipped(), [file_name(G, "notes.txt")]);
    assert!(has_problem(&pkg, "unknown file"), "{:?}", pkg.problems());
}

#[test]
fn entries_outside_a_guid_directory_are_skipped() {
    let pkg = load(
        Raw::default()
            .dir("NOTAGUID/")
            .file("NOTAGUID/asset", b"x")
            .file("archtemp.tar", b"x"),
    );
    assert!(pkg.is_empty());
    assert_eq!(pkg.skipped().len(), 2);
    assert!(
        has_problem(&pkg, "directory is not named by a guid"),
        "{:?}",
        pkg.problems()
    );
    assert!(
        has_problem(&pkg, "NOTAGUID/asset: not inside"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn uppercase_guid_directory_is_not_a_guid() {
    let upper = G.to_uppercase();
    let meta =
        format!("fileFormatVersion: 2\nguid: {upper}\nPrefabImporter:\n  externalObjects: {{}}\n");
    let pkg = load(
        Raw::default()
            .dir(&dir_name(&upper))
            .file(&file_name(&upper, "asset"), b"body")
            .file(&file_name(&upper, "asset.meta"), meta.as_bytes())
            .file(&file_name(&upper, "pathname"), b"Assets/a.prefab"),
    );
    assert!(pkg.is_empty());
    assert!(
        has_problem(&pkg, "directory is not named by a guid"),
        "{:?}",
        pkg.problems()
    );
}

#[test]
fn unreadable_input_is_an_error() {
    assert!(Package::from_bytes(b"definitely not a tar archive").is_err());
    assert!(Package::from_bytes(&[0x1f, 0x8b]).is_err());
    let raw = Raw::default()
        .file(&file_name(G, "asset"), &[7u8; 2000])
        .tar();
    assert!(Package::from_bytes(&raw[..1200]).is_err());
}

#[test]
fn empty_input_is_an_empty_package() {
    assert!(Package::from_bytes(b"").unwrap().is_empty());
    assert!(Package::from_bytes(&[0u8; 1024]).unwrap().is_empty());
}
