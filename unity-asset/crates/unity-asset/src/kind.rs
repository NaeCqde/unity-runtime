//! The kind of one field value, and which kinds a text edit can write.
//!
//! Unity's text form does not carry types: a field is a scalar, a flow collection or a block
//! collection, and everything else is convention. The two trees the crate keeps classify a
//! value differently on purpose:
//!
//! * [`Kind::of_val`] is what the *reader* inferred (a mapping with a `fileID` is a `ref`, an
//!   empty struct an `obj`), which is what `unity-asset get` reports;
//! * [`Kind::of_node`] is what the *text* says (an integer literal stays an int, a flow
//!   collection stays a map or a sequence), which is what an edit has to keep.
//!
//! Writing is limited to the kinds the dialect can spell without guessing: `bool`, `int`,
//! `float`, `string`, and a `ref` (written as the one-line `{fileID: …}` Unity spells). A byte
//! blob has no value the command line could give it, so an edit refuses that instead of
//! silently changing it.

use unity_asset_io::Val;
use unity_asset_yaml::Node;

/// The kind of one field value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `true` / `false` (Unity itself writes booleans as `0` / `1`).
    Bool,
    /// A signed integer literal.
    Int,
    /// An unsigned integer literal above `i64::MAX`.
    UInt,
    /// A float literal (`0.5`, `1`, `Infinity`).
    Float,
    /// A string scalar.
    String,
    /// A byte blob (a hexadecimal scalar in the text form).
    Bytes,
    /// A `{fileID: ...}` reference struct.
    Ref,
    /// Any other struct.
    Object,
    /// A sequence.
    Array,
    /// An empty value (`key:` with nothing after it).
    Empty,
}

impl Kind {
    /// The kind the reader inferred for a value.
    pub fn of_val(value: &Val) -> Kind {
        match value {
            Val::Bool(_) => Kind::Bool,
            Val::Int(_) => Kind::Int,
            Val::UInt(_) => Kind::UInt,
            Val::F32(_) | Val::F64(_) => Kind::Float,
            Val::Str(_) => Kind::String,
            Val::Bytes(_) | Val::Typeless(_) => Kind::Bytes,
            Val::Arr(_) => Kind::Array,
            Val::Obj(_) => {
                if value.get("fileID").is_some() {
                    Kind::Ref
                } else {
                    Kind::Object
                }
            }
        }
    }

    /// The kind a written node reads back as.
    pub fn of_node(node: &Node) -> Kind {
        match node {
            Node::Null => Kind::Empty,
            Node::Bool(_) => Kind::Bool,
            Node::Int(_) => Kind::Int,
            Node::Float(_) => Kind::Float,
            Node::Str(_) => Kind::String,
            Node::Seq(_) | Node::FlowSeq(_) => Kind::Array,
            Node::Map(map) | Node::Flow(map) => {
                if map.iter().any(|(key, _)| key == "fileID") {
                    Kind::Ref
                } else {
                    Kind::Object
                }
            }
        }
    }

    /// The name printed by `unity-asset get` and in `--json`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::Int => "int",
            Kind::UInt => "uint",
            Kind::Float => "float",
            Kind::String => "string",
            Kind::Bytes => "bytes",
            Kind::Ref => "ref",
            Kind::Object => "object",
            Kind::Array => "array",
            Kind::Empty => "empty",
        }
    }

    /// The kind a `--kind` argument names (`int`, `float`, `string`, `bool`).
    pub fn parse_target(text: &str) -> Option<Kind> {
        match text.to_ascii_lowercase().as_str() {
            "int" => Some(Kind::Int),
            "float" => Some(Kind::Float),
            "string" => Some(Kind::String),
            "bool" => Some(Kind::Bool),
            _ => None,
        }
    }

    /// True for the scalar kinds a `--kind` argument can write.
    pub fn is_scalar(self) -> bool {
        matches!(
            self,
            Kind::Bool | Kind::Int | Kind::UInt | Kind::Float | Kind::String | Kind::Empty
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Kind;
    use unity_asset_io::Val;
    use unity_asset_yaml::Node;

    #[test]
    fn reads_the_inferred_kind_of_values() {
        assert_eq!(Kind::of_val(&Val::Int(1)), Kind::Int);
        assert_eq!(Kind::of_val(&Val::F32(0.5)), Kind::Float);
        assert_eq!(Kind::of_val(&Val::Str(String::new())), Kind::String);
        assert_eq!(Kind::of_val(&Val::Arr(Vec::new())), Kind::Array);
        assert_eq!(
            Kind::of_val(&Val::Obj(vec![("fileID".into(), Val::Int(0))])),
            Kind::Ref
        );
        assert_eq!(
            Kind::of_val(&Val::Obj(vec![("x".into(), Val::Int(0))])),
            Kind::Object
        );
        assert_eq!(Kind::of_val(&Val::Bytes(vec![0, 1])), Kind::Bytes);
    }

    #[test]
    fn reads_the_written_kind_of_nodes() {
        assert_eq!(Kind::of_node(&Node::int(1)), Kind::Int);
        assert_eq!(Kind::of_node(&Node::bool(true)), Kind::Bool);
        assert_eq!(Kind::of_node(&Node::Null), Kind::Empty);
        assert_eq!(Kind::of_node(&Node::file_ref(3)), Kind::Ref);
        assert_eq!(
            Kind::of_node(&Node::flow_from([("x", Node::int(1))])),
            Kind::Object
        );
        assert_eq!(Kind::of_node(&Node::seq_from([])), Kind::Array);
        assert_eq!(Kind::of_node(&Node::str("a")), Kind::String);
    }

    #[test]
    fn names_and_targets_round_trip() {
        for kind in [Kind::Bool, Kind::Int, Kind::Float, Kind::String] {
            assert_eq!(Kind::parse_target(kind.name()), Some(kind));
            assert!(kind.is_scalar());
        }
        assert_eq!(Kind::parse_target("auto"), None);
        assert_eq!(Kind::parse_target("binary"), None);
        assert!(!Kind::Ref.is_scalar());
        assert!(!Kind::Array.is_scalar());
    }
}
