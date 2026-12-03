//! Keeping Unity's spelling when a document is written from its field tree.
//!
//! The text form carries spelling the field tree drops: a collection is a block one or a
//! one-line flow one, a scalar is plain or quoted or zero-padded, an empty collection is `{}`
//! or `[]`. The parsed nodes keep all of it — [`Node::Map`]/[`Node::Flow`] and
//! [`Node::Seq`]/[`Node::FlowSeq`] are the collection kinds, [`unity_asset_yaml::Text`] keeps a
//! scalar's original lexeme and quote style, and a [`unity_asset_yaml::Number`] keeps its digits —
//! so writing the field tree reuses them:
//!
//! * a node that still reads back as the same value is kept **verbatim**, which is how
//!   `m_Mask: 000…0` stays 96 zeros instead of becoming a quoted string and
//!   `Hash: 0000…0000` stays 32 zeros instead of becoming `0`;
//! * a field or item the value changed is written from the value
//!   ([`unity_asset_yaml_bridge::val_to_node`]), keeping the collection kind the field had;
//! * a field or item the value gained is written from the value, and one it lost is dropped.
//!
//! What stays lost is only what a *changed* value cannot say: a string whose text is a
//! number is spelled quoted (the text dialect would read it back as a number), and a value
//! that changes kind is written as its new kind. Untouched documents lose nothing, so
//! [`crate::TextAsset::losses`] is empty for a file Unity wrote.

use unity_asset_io::Val;
use unity_asset_yaml::Node;
use unity_asset_yaml_bridge::{identical, node_to_val, val_to_node, TYPELESS_KEY};

/// The node to write for `value`, spelled the way `source` spells it where they agree.
///
/// The identity check comes first: when the source node still reads back as `value`, the node
/// is kept as it is, keys and all. Two spellings of the same value then count as unchanged —
/// `fileID: 1` and `00000000000000000000000000000001` are the same reference — instead of
/// being rewritten from the field tree.
pub fn spell(source: &Node, value: &Val) -> Node {
    if identical(&node_to_val(source), value) {
        return source.clone();
    }
    match (source, value) {
        (Node::Map(fields) | Node::Flow(fields), Val::Obj(values)) => {
            let mut entries: Vec<(String, Node)> = Vec::with_capacity(values.len());
            for (name, item) in values {
                if let Val::Typeless(bytes) = item {
                    entries.extend(typeless(fields, name, bytes));
                    continue;
                }
                let node = fields
                    .iter()
                    .find(|(key, _)| key == name)
                    .map_or_else(|| val_to_node(item), |(_, typed)| spell(typed, item));
                entries.push((name.clone(), node));
            }
            match source {
                Node::Flow(_) => Node::flow_from(entries),
                _ => Node::map_from(entries),
            }
        }
        (Node::Seq(items) | Node::FlowSeq(items), Val::Arr(values)) => {
            let nodes: Vec<Node> = values
                .iter()
                .enumerate()
                .map(|(at, item)| match items.get(at) {
                    Some(source) => spell(source, item),
                    None => val_to_node(item),
                })
                .collect();
            match source {
                Node::FlowSeq(_) => Node::FlowSeq(nodes),
                _ => Node::Seq(nodes),
            }
        }
        _ => val_to_node(value),
    }
}

/// The two entries of a `TypelessData` field: `<name>: <byte count>` and `_typelessdata: <hex>`.
///
/// A blob is one field in the field tree and two keys in the text, so it is spelled here and
/// not by [`spell`]; the source pair is kept while it still says the same bytes.
fn typeless(fields: &[(String, Node)], name: &str, bytes: &[u8]) -> Vec<(String, Node)> {
    let source: Option<Vec<(String, Node)>> = (|| {
        let size = fields.iter().find(|(key, _)| key == name)?.1.clone();
        let payload = fields
            .iter()
            .find(|(key, _)| key == TYPELESS_KEY)?
            .1
            .clone();
        Some(vec![
            (name.to_owned(), size),
            (TYPELESS_KEY.to_owned(), payload),
        ])
    })();
    if let Some(pair) = source {
        let spelled = node_to_val(&Node::map_from(
            pair.iter().map(|(k, v)| (k.clone(), v.clone())),
        ));
        let value = Val::Obj(vec![(name.to_owned(), Val::Typeless(bytes.to_vec()))]);
        if identical(&spelled, &value) {
            return pair;
        }
    }
    let fresh = val_to_node(&Val::Obj(vec![(
        name.to_owned(),
        Val::Typeless(bytes.to_vec()),
    )]));
    fresh.as_map().cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::spell;
    use unity_asset_io::Val;
    use unity_asset_yaml::Node;

    fn dict(entries: &[(&str, Node)]) -> Node {
        Node::map_from(entries.iter().map(|(k, v)| (*k, v.clone())))
    }

    fn text(node: &Node) -> String {
        unity_asset_yaml::node_to_string(node, 0)
    }

    #[test]
    fn an_unchanged_value_keeps_its_lexeme() {
        // `000…0` is a string the text dialect would quote and an id it would shorten to `0`.
        let zeros = "0".repeat(32);
        let source = dict(&[
            ("Hash", Node::plain(&zeros)),
            ("m_Mask", Node::plain(&"0".repeat(96))),
            (
                "value",
                Node::Float(unity_asset_yaml::Number::from_text("-0")),
            ),
        ]);
        let value = super::node_to_val(&source);
        assert_eq!(text(&spell(&source, &value)), text(&source));
    }

    #[test]
    fn a_changed_field_keeps_the_collection_kind_of_its_siblings() {
        let source = dict(&[
            ("m_Materials", Node::FlowSeq(vec![Node::file_ref(1)])),
            ("m_Name", Node::str("Cube")),
        ]);
        let mut value = super::node_to_val(&source);
        let mut fields = value.obj().unwrap_or_default().to_vec();
        fields[1].1 = Val::Str("Sphere".into());
        value = Val::Obj(fields);
        let out = text(&spell(&source, &value));
        assert!(out.contains("m_Materials: [{fileID: 1}]"), "out: {out}");
        assert!(out.contains("m_Name: Sphere"), "out: {out}");
    }

    #[test]
    fn a_value_that_changed_kind_is_written_from_the_value() {
        let source = dict(&[("m_Children", Node::seq_from([Node::file_ref(7)]))]);
        let mut value = super::node_to_val(&source);
        if let Val::Obj(fields) = &mut value {
            fields[0].1 = Val::Arr(Vec::new());
        }
        assert!(text(&spell(&source, &value)).contains("m_Children: []"));
    }
}
