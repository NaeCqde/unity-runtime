//! The public API: builders, accessors, emitter layout and error positions.

use unity_asset_yaml::{parse, to_string, Node, UnityDocument};

fn doc(body: Node) -> String {
    to_string(&[UnityDocument::new(114, 7, "MonoBehaviour", body)])
}

#[test]
fn builder_and_layout() {
    let body = Node::map_from([
        ("m_Name", Node::str("")),
        (
            "m_Script",
            Node::asset_ref(11500000, "0123456789abcdef0123456789abcdef", 3),
        ),
        ("m_Empty", Node::seq_from([])),
        (
            "m_List",
            Node::seq_from([Node::map_from([("component", Node::file_ref(5))])]),
        ),
        (
            "m_Nested",
            Node::map_from([("a", Node::int(1)), ("b", Node::float(0.5))]),
        ),
    ]);
    assert_eq!(
        doc(body),
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &7\nMonoBehaviour:\n  m_Name: \n  \
         m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}\n  m_Empty: []\n  \
         m_List:\n  - component: {fileID: 5}\n  m_Nested:\n    a: 1\n    b: 0.5\n"
    );
}

#[test]
fn a_flow_collection_wraps_past_column_80() {
    // Same shape as the real export: a reference inside a nested map, 100 columns long.
    let body = Node::map_from([(
        "m_Outer",
        Node::map_from([(
            "m_Mesh",
            Node::asset_ref(6488115866520380597, "1e6debf59ab72c74599a3f03dce2c0e3", 3),
        )]),
    )]);
    let text = doc(body);
    // A comma that lands past column 80 starts a new line, the way libyaml writes it.
    assert!(
        text.contains(
            "    m_Mesh: {fileID: 6488115866520380597, guid: 1e6debf59ab72c74599a3f03dce2c0e3,\n      type: 3}\n"
        ),
        "text: {text}"
    );
    // A flow collection Unity itself wrapped still parses (and is read as one value).
    let wrapped = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &7\nMonoBehaviour:\n  m_Outer:\n    m_Mesh: {fileID: 6488115866520380597, guid: 1e6debf59ab72c74599a3f03dce2c0e3,\n      type: 3}\n";
    let docs = parse(wrapped).expect("a wrapped flow parses");
    let mesh = docs[0].body.get("m_Outer").and_then(|o| o.get("m_Mesh"));
    assert_eq!(
        mesh.and_then(|m| m.get("type")).and_then(Node::as_i64),
        Some(3)
    );
    assert_eq!(
        mesh.and_then(|m| m.get("guid")).and_then(Node::as_str),
        Some("1e6debf59ab72c74599a3f03dce2c0e3")
    );
}

#[test]
fn accessors_and_editing() {
    let text = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &-5 stripped\nGameObject:\n  m_Layer: 0x10\n  m_Speed: 2.5\n  m_Name: héllo\n";
    let mut docs = parse(text).expect("parse");
    let d = &mut docs[0];
    assert_eq!((d.class_id, d.file_id, d.stripped), (1, -5, true));
    assert_eq!(d.body.get("m_Layer").and_then(Node::as_i64), Some(16));
    assert_eq!(d.body.get("m_Speed").and_then(Node::as_f32), Some(2.5));
    assert_eq!(d.body.get("m_Name").and_then(Node::as_str), Some("héllo"));
    assert_eq!(to_string(&docs), text);
    let body = &mut docs[0].body;
    assert!(body
        .map_insert("m_Layer", Node::int(3))
        .expect("insert")
        .is_some());
    assert!(body
        .map_insert("m_New", Node::int(1))
        .expect("insert")
        .is_none());
    assert!(body.map_remove("m_Speed").is_some());
    assert!(to_string(&docs).ends_with("  m_Layer: 3\n  m_Name: héllo\n  m_New: 1\n"));
}

#[test]
fn quoting_and_block_scalars_round_trip() {
    let text = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &1\nMonoBehaviour:\n  a: 'it''s'\n  b: \"tab\\there \\u00e9\"\n  c: |\n    line one\n      indented\n    last\n  d: |+\n    keep\n\n  e: >\n    folded\n    text\n  f: 'a long quoted string that goes on and on and on and on and on and on and\n    wraps like Unity does it'\n  g: plain words that\n    continue here\n  h: 12345678901234567890123\n  i: ''\n";
    let docs = parse(text).expect("parse");
    assert_eq!(to_string(&docs), text);
    assert_eq!(docs[0].body.get("a").and_then(Node::as_str), Some("it's"));
    assert_eq!(
        docs[0].body.get("b").and_then(Node::as_str),
        Some("tab\there é")
    );
    assert_eq!(
        docs[0].body.get("c").and_then(Node::as_str),
        Some("line one\n  indented\nlast\n")
    );
}

#[test]
fn crlf_input_is_accepted_and_never_emitted() {
    let text = "%YAML 1.1\r\n%TAG !u! tag:unity3d.com,2011:\r\n--- !u!1 &1\r\nGameObject:\r\n  m_Name: x\r\n";
    let docs = parse(text).expect("parse");
    assert_eq!(docs[0].body.get("m_Name").and_then(Node::as_str), Some("x"));
    assert!(!to_string(&docs).contains('\r'));
}

#[test]
fn errors_carry_line_and_column() {
    for (text, line) in [
        (
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!x &1\nGameObject:\n",
            3,
        ),
        (
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  a: {b: 1\n",
            5,
        ),
        (
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  a: \"open\n",
            5,
        ),
    ] {
        let err = parse(text).expect_err("must fail");
        let msg = format!("{err:#}");
        assert!(msg.contains(&format!("line {line},")), "{msg}");
        assert!(msg.contains("column"), "{msg}");
    }
}
