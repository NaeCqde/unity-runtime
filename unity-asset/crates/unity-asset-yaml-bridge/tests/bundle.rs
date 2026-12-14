//! `Val → Node → text → Node → Val` on every object of the real sample bundle.

use std::collections::BTreeMap;
use unity_asset_io::{Bundle, Val};
use unity_asset_yaml_bridge::{identical, object_document, read_asset_like, write_asset};

const SAMPLE: &str = "/tmp/sm4task/sample_b.bundle";

#[test]
fn every_object_of_sample_b_round_trips() {
    let Ok(bundle) = Bundle::open(SAMPLE) else {
        eprintln!("skipping: {SAMPLE} not available");
        return;
    };
    let mut per_class: BTreeMap<i32, usize> = BTreeMap::new();
    let mut bytes = 0usize;
    for file in bundle.files() {
        for obj in file.objects() {
            let val = file.read_object(obj).expect("read object");
            let doc = object_document(obj.class_id, obj.path_id, &val);
            let text = write_asset(&doc);
            bytes += text.len();
            // Parse and re-emit: the writer's own output must be a fixed point.
            let docs = unity_asset_yaml::parse(&text).expect("parse written asset");
            assert_eq!(
                unity_asset_yaml::to_string(&docs),
                text,
                "class {}",
                obj.class_id
            );
            let back = read_asset_like(&text, &val).expect("read asset");
            assert!(
                identical(&val, &back),
                "class {} path id {} changed in the YAML round trip",
                obj.class_id,
                obj.path_id
            );
            *per_class.entry(obj.class_id).or_default() += 1;
        }
    }
    eprintln!("{per_class:?}, {bytes} bytes of YAML");
    for (class, min) in [
        (1, 300),
        (4, 300),
        (43, 10),
        (28, 100),
        (21, 10),
        (74, 500),
        (90, 1),
    ] {
        assert!(
            per_class.get(&class).copied().unwrap_or(0) >= min,
            "class {class}"
        );
    }
}

#[test]
fn awkward_values_survive() {
    let val = Val::Obj(vec![
        ("m_Name".into(), Val::Str(String::new())),
        ("digits".into(), Val::Str("123".into())),
        ("word".into(), Val::Str("true".into())),
        ("colon".into(), Val::Str("a: b # c".into())),
        ("quote".into(), Val::Str("it's \"x\"\nline2".into())),
        ("unicode".into(), Val::Str("天使の翼 ✨".into())),
        ("flag".into(), Val::Bool(true)),
        ("big".into(), Val::UInt(u64::MAX)),
        ("neg".into(), Val::Int(i64::MIN)),
        ("nan".into(), Val::F32(f32::NAN)),
        ("inf".into(), Val::F32(f32::NEG_INFINITY)),
        ("negzero".into(), Val::F32(-0.0)),
        ("pi".into(), Val::F64(std::f64::consts::PI)),
        ("tiny".into(), Val::F32(1.0e-7)),
        ("blob".into(), Val::Bytes(vec![0, 1, 0xab, 0xff])),
        ("none".into(), Val::Bytes(Vec::new())),
        ("empty".into(), Val::Arr(Vec::new())),
        ("ints".into(), Val::Arr(vec![Val::Int(1), Val::Int(-2)])),
        (
            "ptr".into(),
            Val::Obj(vec![
                ("m_FileID".into(), Val::Int(2)),
                ("m_PathID".into(), Val::Int(-77)),
            ]),
        ),
        (
            "v".into(),
            Val::Obj(vec![
                ("x".into(), Val::F32(1.5)),
                ("y".into(), Val::F32(0.0)),
                ("z".into(), Val::F32(-3.0)),
            ]),
        ),
    ]);
    let text = write_asset(&object_document(114, 11500000, &val));
    let back = read_asset_like(&text, &val).expect("read");
    assert!(identical(&val, &back), "{text}");
    assert!(text.contains("  m_Name: \n"), "{text}");
    assert!(text.contains("  v: {x: 1.5, y: 0, z: -3}\n"), "{text}");
    assert!(
        text.contains("  ptr: {fileID: -77, m_FileID: 2}\n"),
        "{text}"
    );
}

#[test]
fn inference_without_a_template() {
    let text = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &5\nGameObject:\n  m_Name: Cube\n  m_Layer: 3\n  m_Scale: {x: 1, y: 0.5}\n  m_Mesh: {fileID: 9}\n  m_Icon: {fileID: 2, guid: 0123456789abcdef0123456789abcdef, type: 3}\n";
    let val = unity_asset_yaml_bridge::read_asset(text).expect("read");
    assert_eq!(val.get("m_Name").and_then(Val::as_str), Some("Cube"));
    assert_eq!(val.get("m_Layer"), Some(&Val::Int(3)));
    // A reference is read as it is spelled, not as the bundle's `{m_FileID, m_PathID}` pair...
    assert_eq!(
        val.get("m_Mesh"),
        Some(&Val::Obj(vec![("fileID".into(), Val::Int(9))]))
    );
    // ...yet it is still a pointer to the model layer, whichever spelling it has.
    assert_eq!(val.get("m_Mesh").and_then(Val::pptr), Some((0, 9)));
    assert_eq!(val.dig(&["m_Scale", "y"]), Some(&Val::F32(0.5)));
    assert!(val.dig(&["m_Icon", "guid"]).is_some());
    // A reference that names a GUID points into another file, so there is no file index.
    assert_eq!(val.get("m_Icon").and_then(Val::pptr), None);
}

#[test]
fn a_reference_reads_as_one_value_whatever_its_spelling() {
    let text = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!4 &1\nTransform:\n  m_Father: {fileID: 963194225}\n";
    let val = unity_asset_yaml_bridge::read_asset(text).expect("read");
    let father = val.get("m_Father").expect("m_Father");
    assert_eq!(father.get("fileID").and_then(Val::as_i64), Some(963194225));
    assert!(father.get("m_PathID").is_none(), "{father:?}");
    assert_eq!(father.pptr(), Some((0, 963194225)));

    // A file index the text spells as `m_FileID` still comes back as the bundle's pair.
    let text = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!4 &1\nTransform:\n  m_Father: {fileID: 7, m_FileID: 2}\n";
    let val = unity_asset_yaml_bridge::read_asset(text).expect("read");
    assert_eq!(
        val.get("m_Father").and_then(Val::pptr),
        Some((2, 7)),
        "{val:?}"
    );

    // Writing a local reference back spells Unity's one-line form, not a pair.
    let val = Val::Obj(vec![(
        "m_Father".into(),
        Val::Obj(vec![("fileID".into(), Val::Int(963194225))]),
    )]);
    let out = unity_asset_yaml::node_to_string(&unity_asset_yaml_bridge::val_to_node(&val), 0);
    assert_eq!(out, "m_Father: {fileID: 963194225}\n");
}
