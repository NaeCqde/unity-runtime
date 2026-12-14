//! `TypelessData` spelling: `<key>: <size>` plus a sibling `_typelessdata: <hex>`.

use unity_asset_io::Val;
use unity_asset_yaml_bridge::{identical, object_document, read_asset_like, write_asset};

fn wrap(inner: Val) -> Val {
    Val::Obj(vec![
        ("m_Name".to_owned(), Val::Str("x".to_owned())),
        (
            "m_VertexData".to_owned(),
            Val::Obj(vec![
                ("m_VertexCount".to_owned(), Val::UInt(4)),
                ("m_DataSize".to_owned(), inner),
                ("m_After".to_owned(), Val::Int(7)),
            ]),
        ),
    ])
}

fn text_of(v: &Val) -> String {
    write_asset(&object_document(43, 4_300_000, v))
}

#[test]
fn empty_typeless_has_only_the_size_line() {
    let text = text_of(&wrap(Val::Typeless(Vec::new())));
    assert!(
        text.contains("    m_DataSize: 0\n    m_After: 7\n"),
        "{text}"
    );
    assert!(!text.contains("_typelessdata"), "{text}");
}

#[test]
fn typeless_is_a_size_and_a_sibling_payload() {
    let bytes: Vec<u8> = (0..128u8).collect();
    let text = text_of(&wrap(Val::Typeless(bytes.clone())));
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let want = format!("    m_DataSize: 128\n    _typelessdata: {hex}\n    m_After: 7\n");
    assert!(text.contains(&want), "{text}");
    assert_eq!(hex.len(), 256);
}

#[test]
fn typeless_round_trips_to_the_same_size_and_data() {
    for len in [0usize, 1, 128] {
        let bytes: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
        let val = wrap(Val::Typeless(bytes));
        let text = text_of(&val);
        let back = read_asset_like(&text, &val).expect("read");
        assert!(identical(&val, &back), "len {len}: {back:?}");
    }
}

#[test]
fn a_plain_byte_vector_stays_one_hex_key() {
    let val = Val::Obj(vec![(
        "m_IndexBuffer".to_owned(),
        Val::Bytes(vec![0, 1, 2]),
    )]);
    let text = text_of(&val);
    assert!(text.contains("  m_IndexBuffer: 000102\n"), "{text}");
    assert!(!text.contains("_typelessdata"));
}
