//! Reader and writer for Unity's text YAML (`.asset`, `.prefab`, `.anim`, `.mat`,
//! `.controller`, `.unity` files).
//!
//! Unity's YAML is a restricted dialect with strict layout rules, so this crate does not
//! use a general YAML library. Two layers:
//!
//! * **Documents** ([`parse`], [`to_string`], [`UnityDocument`]): the
//!   `%YAML 1.1` / `%TAG !u! ...` header and `--- !u!<class> &<fileId>` framing.
//! * **Nodes** ([`Node`]): an order-preserving value tree. Scalars keep their source
//!   spelling ([`Text`] remembers quoting and wrapping, [`Number`] its literal), so
//!   writing back an untouched file reproduces it byte for byte.
//!
//! # Layout rules the writer follows
//!
//! * Block mappings are indented by two spaces; a sequence under a key sits at the *same*
//!   indent as the key (`m_Component:` then `- component: ...`), the first entry of a
//!   mapping inside a sequence follows the dash on the same line.
//! * Empty values are written `key: ` (with the trailing space); empty sequences `[]`.
//! * Flow collections (`{fileID: 0}`) are written on one line, broken after a comma once
//!   the line is wider than 80 columns (libyaml's rule, which Unity follows; the
//!   continuation is indented two more spaces).
//! * Only LF is emitted. The parser also accepts CRLF input.
//! * New strings are plain when that reads back the same, otherwise single-quoted,
//!   otherwise double-quoted with escapes; no line wrapping is invented (parsed strings
//!   that Unity wrapped keep their spelling).
//!
//! Not supported (a clear error is returned): anchors/aliases, tags other than the
//! document `!u!` tag, complex keys, tabs as indentation. Comments are accepted and dropped.
//!
//! ```
//! let text = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Cube\n  m_Layer: 0\n";
//! let docs = unity_asset_yaml::parse(text).unwrap();
//! assert_eq!(docs[0].body.get("m_Name").and_then(|n| n.as_str()), Some("Cube"));
//! assert_eq!(unity_asset_yaml::to_string(&docs), text);
//! ```

mod document;
mod emit;
mod error;
mod flow;
mod lines;
mod node;
mod parser;
mod quoted;
mod scalar;
mod span;
mod syntax;

pub use document::{parse, UnityDocument, HEADER};
pub use emit::{node_to_string, to_string};
pub use error::ParseError;
pub use node::{Map, Node, Number, QuoteStyle, Text};
pub use scalar::{format_f32, format_f64};
pub use span::{MapEntry, PathStep, SeqEntry, Span};
