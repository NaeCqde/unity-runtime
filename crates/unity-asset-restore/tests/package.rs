#![cfg(feature = "export")]

//! End-to-end checks of the exporter on the sample bundles (skipped when they are missing).

use std::collections::{BTreeMap, BTreeSet};
use unity_asset_io::Bundle;
use unity_asset_model::classes::texture::Texture2D;
use unity_asset_model::export::texture::decode_image;
use unity_asset_model::Resolver;
use unity_asset_package::{Guid, Importer, Package};
use unity_asset_restore::{export, Exported, Options};
use unity_asset_yaml::Node;

const SAMPLE_B: &str = "/tmp/sm4task/sample_b.bundle";
const SAMPLE_A: &str = "/tmp/sm4task/sample_a.bundle";

fn run(path: &str, name: &str) -> Option<(Bundle, Exported)> {
    if !std::path::Path::new(path).is_file() {
        eprintln!("skipping: {path} is missing");
        return None;
    }
    let bundle = Bundle::open(path).unwrap();
    let out = export(&bundle, name, &Options::default()).unwrap();
    Some((bundle, out))
}

#[test]
fn archives_are_byte_identical_between_runs() {
    let Some((bundle, first)) = run(SAMPLE_B, "sample_b") else {
        return;
    };
    let second = export(&bundle, "sample_b", &Options::default()).unwrap();
    assert_eq!(
        first.package.to_bytes().unwrap(),
        second.package.to_bytes().unwrap()
    );
    assert_eq!(first.report.to_json(), second.report.to_json());
}

#[test]
fn every_entry_is_well_formed() {
    for (path, name) in [(SAMPLE_B, "sample_b"), (SAMPLE_A, "sample_a")] {
        let Some((_, out)) = run(path, name) else {
            continue;
        };
        let pkg = Package::from_bytes(&out.package.to_bytes().unwrap()).unwrap();
        assert!(pkg.problems().is_empty(), "{:?}", pkg.problems());
        assert!(pkg.skipped().is_empty(), "{:?}", pkg.skipped());
        let mut paths = BTreeSet::new();
        for (guid, e) in pkg.entries() {
            assert_eq!(e.meta.guid().as_ref(), Some(guid));
            assert_eq!(e.meta.file_format_version(), Some(2));
            assert!(e.pathname.starts_with("Assets/"), "{}", e.pathname);
            assert!(paths.insert(e.pathname.clone()), "duplicate {}", e.pathname);
            let want = match e.pathname.rsplit('.').next().unwrap_or("") {
                _ if e.asset_bytes.is_none() => Importer::Default,
                "prefab" => Importer::Prefab,
                "png" => Importer::Texture,
                "ogg" | "wav" | "mp3" | "aac" | "fsb" => Importer::Other("AudioImporter".into()),
                "json" => Importer::Other("TextScriptImporter".into()),
                _ => Importer::NativeFormat,
            };
            assert_eq!(e.meta.importer(), Some(want), "{}", e.pathname);
        }
        assert_eq!(pkg.len(), out.report.assets.len());
    }
}

/// `fileID` of every document of a YAML asset.
fn ids(text: &str) -> BTreeSet<i64> {
    unity_asset_yaml::parse(text)
        .unwrap()
        .iter()
        .map(|d| d.file_id)
        .collect()
}

fn refs(n: &Node, out: &mut Vec<(i64, Option<String>)>) {
    match n {
        Node::Map(m) | Node::Flow(m) => {
            let find = |k: &str| m.iter().find(|(key, _)| key == k).map(|(_, v)| v);
            if let Some(Node::Int(id)) = find("fileID") {
                let guid = find("guid").and_then(|g| match g {
                    Node::Str(t) => Some(t.value().to_owned()),
                    _ => None,
                });
                out.push((id.as_i64().unwrap_or(i64::MAX), guid));
            }
            for (_, v) in m {
                refs(v, out);
            }
        }
        Node::Seq(s) | Node::FlowSeq(s) => s.iter().for_each(|v| refs(v, out)),
        _ => {}
    }
}

/// Whether an asset file holds Unity YAML: a `.png`, an audio clip or a `.json` does not.
fn is_yaml(pathname: &str) -> bool {
    !matches!(
        pathname.rsplit('.').next().unwrap_or(""),
        "png" | "json" | "ogg" | "wav" | "mp3" | "aac" | "fsb" | "bin"
    )
}

#[test]
fn references_resolve_inside_the_package() {
    let Some((_, out)) = run(SAMPLE_B, "sample_b") else {
        return;
    };
    let pkg = &out.package;
    let mut targets: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    for (g, e) in pkg.entries() {
        if let Some(b) = e.asset_bytes.as_ref().filter(|_| is_yaml(&e.pathname)) {
            targets.insert(g.as_str().to_owned(), ids(std::str::from_utf8(b).unwrap()));
        }
    }
    let (mut local, mut cross) = (0, 0);
    for (g, e) in pkg.entries() {
        let Some(b) = e.asset_bytes.as_ref().filter(|_| is_yaml(&e.pathname)) else {
            continue;
        };
        for doc in unity_asset_yaml::parse(std::str::from_utf8(b).unwrap()).unwrap() {
            let mut found = Vec::new();
            refs(&doc.body, &mut found);
            for (id, guid) in found {
                match guid {
                    None if id == 0 => {}
                    None => {
                        local += 1;
                        assert!(
                            targets[g.as_str()].contains(&id),
                            "{}: dangling {id}",
                            e.pathname
                        );
                    }
                    Some(t) => {
                        cross += 1;
                        assert!(
                            pkg.get(&Guid::parse(&t).unwrap()).is_some(),
                            "{}: unknown guid {t}",
                            e.pathname
                        );
                        if let Some(ids) = targets.get(&t) {
                            assert!(ids.contains(&id), "{}: {t} has no object {id}", e.pathname);
                        } else {
                            // A file reference: the main object of a texture or an audio clip.
                            assert!(
                                matches!(id, 2_800_000 | 8_300_000),
                                "{}: {t} has no object {id}",
                                e.pathname
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(local > 100 && cross > 100, "local {local}, cross {cross}");
}

#[test]
fn every_object_is_accounted_for() {
    let Some((_, out)) = run(SAMPLE_B, "sample_b") else {
        return;
    };
    let r = &out.report;
    for (class, n) in [
        ("GameObject", 364),
        ("Mesh", 15),
        ("Material", 15),
        ("Texture2D", 141),
        ("AnimationClip", 595),
        ("Avatar", 1),
    ] {
        let c = &r.classes[class];
        assert_eq!(c.total, n, "{class}");
        assert_eq!(
            c.in_prefab + c.as_asset + c.rejected,
            n,
            "{class} accounted"
        );
        let reasons = r.rejected.iter().filter(|x| x.class == class).count();
        assert_eq!(reasons, c.rejected, "{class}: every rejection has a reason");
    }
    let (total, in_prefab, as_asset, rejected) = r.totals();
    assert_eq!(total, in_prefab + as_asset + rejected);
    assert_eq!(rejected, r.rejected.len());
    assert!(r.rejected.iter().all(|x| !x.reason.is_empty()));
    let written: usize = r
        .assets
        .iter()
        .filter(|a| a.class != "Folder")
        .map(|a| a.objects)
        .sum();
    assert_eq!(written, in_prefab + as_asset);
}

fn dims(png: &[u8]) -> (u32, u32) {
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[12..16], b"IHDR");
    let be = |i: usize| u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]);
    (be(16), be(20))
}

#[test]
fn textures_match_the_decoder() {
    let Some((bundle, out)) = run(SAMPLE_B, "sample_b") else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let mut decoded = Vec::new();
    for (fi, file) in bundle.files().iter().enumerate() {
        for e in file.objects().iter().filter(|e| e.class_id == 28) {
            let Some(obj) = resolver.find(fi, e.path_id) else {
                continue;
            };
            let tex = obj.typed::<Texture2D>().unwrap();
            if let Ok(img) = decode_image(&resolver, &tex) {
                decoded.push(img);
            }
        }
    }
    assert!(decoded.len() >= 100, "decoded {}", decoded.len());
    let pngs: Vec<_> = out
        .package
        .entries()
        .filter(|(_, e)| e.pathname.ends_with(".png"))
        .collect();
    assert_eq!(pngs.len(), 141);
    for (_, e) in &pngs {
        let b = e.asset_bytes.as_ref().unwrap();
        let (w, h) = dims(b);
        assert!(
            decoded.iter().any(|i| (i.width, i.height) == (w, h)),
            "{}",
            e.pathname
        );
    }
    let step = decoded.len() / 5;
    for img in decoded.iter().step_by(step.max(1)).take(5) {
        let hit = pngs.iter().any(|(_, e)| {
            let b = e.asset_bytes.as_ref().unwrap();
            if dims(b) != (img.width, img.height) {
                return false;
            }
            let mut rd = png::Decoder::new(std::io::Cursor::new(b.as_slice()))
                .read_info()
                .unwrap();
            let mut buf = vec![0; rd.output_buffer_size().unwrap()];
            let info = rd.next_frame(&mut buf).unwrap();
            info.color_type == png::ColorType::Rgba
                && info.bit_depth == png::BitDepth::Eight
                && buf[..info.buffer_size()] == img.rgba[..]
        });
        assert!(
            hit,
            "no PNG carries the pixels of a {}x{} texture",
            img.width, img.height
        );
    }
}
