//! Tests against the real sample bundles in `/tmp/sm4task` (offline, read-only).

use std::collections::BTreeMap;
use std::path::PathBuf;
use unity_asset_io::sha256::sha256_hex;
use unity_asset_io::Bundle;

/// Where a sample bundle is, or `None` (with a note) when it is not installed.
fn sample(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from("/tmp/sm4task").join(name);
    if !p.exists() {
        eprintln!("skipping: {} is missing", p.display());
        return None;
    }
    Some(p)
}

fn inventory(b: &Bundle) -> BTreeMap<i32, usize> {
    let mut m = BTreeMap::new();
    for f in b.files() {
        for (id, n) in f.class_counts() {
            *m.entry(id).or_default() += n;
        }
    }
    m
}

#[test]
fn sample_b_inventory_is_exact() {
    let Some(path) = sample("sample_b.bundle") else {
        return;
    };
    let b = Bundle::open(path).expect("open sample_b");
    let want: BTreeMap<i32, usize> = [
        (1, 364),
        (4, 364),
        (21, 15),
        (23, 4),
        (28, 141),
        (33, 4),
        (43, 15),
        (48, 10),
        (74, 595),
        (82, 7),
        (83, 7),
        (90, 1),
        (91, 8),
        (95, 1),
        (108, 9),
        (114, 1750),
        (115, 20),
        (137, 13),
        (142, 1),
        (319, 1),
    ]
    .into_iter()
    .collect();
    assert_eq!(inventory(&b), want);
    assert_eq!(want.values().sum::<usize>(), 3330);
}

#[test]
fn every_object_of_every_sample_parses_without_trailing_bytes() {
    for (name, objects) in [
        ("sample_a.bundle", 4919),
        ("sample_b.bundle", 3330),
        ("reference_b.bundle", 3216),
    ] {
        let Some(path) = sample(name) else {
            continue;
        };
        let b = Bundle::open(path).expect("open");
        let (mut total, mut failures, mut trailing) = (0, 0, 0);
        for f in b.files() {
            assert!(
                f.layout_issues().is_empty(),
                "{name}: {:?}",
                f.layout_issues()
            );
            for o in f.objects() {
                total += 1;
                match f.read_object_checked(o) {
                    Ok(r) => trailing += r.trailing(),
                    Err(_) => failures += 1,
                }
            }
        }
        assert_eq!(total, objects, "{name} object count");
        assert_eq!(failures, 0, "{name} parse failures");
        assert_eq!(trailing, 0, "{name} trailing bytes");
    }
}

/// SHA-256 of the directory nodes of `sample_a.bundle`, produced independently by the
/// prototype's reader (`codec::bundle::read_bundle`, the `vrca-up` container reader) and
/// `shasum -a 256`. The prototype binary has no `extract` command, so its node bytes were
/// dumped with a throwaway program linked against that reader.
const SAMPLE_A_NODES: [(&str, &str, usize); 3] = [
    (
        "CAB-89e4d721a0084989f4ed6a3a51713885",
        "f54d4702a5956b6bb5cbbce2e4b2e23b737985ee3065823e5a736e060509ea3f",
        77_091_372,
    ),
    (
        "CAB-89e4d721a0084989f4ed6a3a51713885.resS",
        "ac3c86a4d815a079a938a5447b40572c102e5753af2f184c8d7de455db82d371",
        231_357_504,
    ),
    (
        "CAB-89e4d721a0084989f4ed6a3a51713885.resource",
        "b9f1db8b13076c69a61e97c98dd28017b6a662cd4492f1efdae8eb2b7ea7e9ee",
        6_171_328,
    ),
];

#[test]
fn sample_a_node_bytes_match_the_prototype_reader() {
    let Some(path) = sample("sample_a.bundle") else {
        return;
    };
    let b = Bundle::open(path).expect("open sample_a");
    assert_eq!(b.nodes().len(), SAMPLE_A_NODES.len());
    for (node, (path, sha, size)) in b.nodes().iter().zip(SAMPLE_A_NODES) {
        assert_eq!(node.path, path);
        let bytes = b.node_bytes(node).expect("node bytes");
        assert_eq!(bytes.len(), size, "{path} size");
        assert_eq!(sha256_hex(bytes), sha, "{path} sha256");
    }
}

#[test]
fn opening_twice_is_stable() {
    let digest = |b: &Bundle| -> Vec<String> {
        b.nodes()
            .iter()
            .map(|n| sha256_hex(b.node_bytes(n).unwrap_or(&[])))
            .collect()
    };
    let Some(path) = sample("sample_b.bundle") else {
        return;
    };
    let one = Bundle::open(&path).expect("first open");
    let two = Bundle::open(&path).expect("second open");
    assert_eq!(digest(&one), digest(&two));
}

#[test]
fn resources_resolve_by_full_path_or_basename() {
    let Some(path) = sample("sample_b.bundle") else {
        return;
    };
    let b = Bundle::open(path).expect("open");
    let (node, bytes) = b
        .resources()
        .find(|(n, _)| n.path.ends_with(".resS"))
        .expect("a .resS node");
    let by_name = b.resource(&node.path).expect("by name");
    assert_eq!(by_name.len(), bytes.len());
    let nested = format!("archive:/CAB/{}", node.path);
    assert_eq!(b.resource(&nested).map(<[u8]>::len), Some(bytes.len()));
    assert!(b.resource("nope.resS").is_none());
}

#[test]
fn garbage_is_an_error() {
    assert!(Bundle::from_bytes(b"not a bundle").is_err());
    assert!(Bundle::from_bytes(b"UnityFS\0").is_err());
    assert!(Bundle::from_bytes(b"UnityWeb\0").is_err());
}
