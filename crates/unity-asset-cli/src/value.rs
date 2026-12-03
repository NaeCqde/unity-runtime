//! One field value as JSON (for `--json`) or as a line of text.
//!
//! The JSON form is the field tree as it stands: scalars as JSON scalars, structs and arrays
//! nested, and a byte blob summarised (its length plus the head of its hex spelling) rather
//! than expanded into thousands of numbers. The text form prints a scalar the way the Unity
//! dialect spells it (`0.5`, `1`, `"quoted when needed"`) and a collection as compact JSON.

use serde_json::{json, Map, Value};
use unity_asset_io::Val;

/// How many bytes of a blob the head holds.
const HEAD: usize = 32;

/// `v` as a JSON value.
pub fn to_json(v: &Val) -> Value {
    match v {
        Val::Bool(b) => json!(b),
        Val::Int(i) => json!(i),
        Val::UInt(u) => json!(u),
        Val::F32(f) => json!(f),
        Val::F64(f) => json!(f),
        Val::Str(s) => json!(s),
        Val::Bytes(b) | Val::Typeless(b) => json!({ "bytes": b.len(), "head": hex(b) }),
        Val::Arr(items) => Value::Array(items.iter().map(to_json).collect()),
        Val::Obj(fields) => {
            let mut out = Map::new();
            for (name, item) in fields {
                out.insert(name.clone(), to_json(item));
            }
            Value::Object(out)
        }
    }
}

/// `v` on one line.
pub fn show(v: &Val) -> String {
    match v {
        Val::Bool(b) => b.to_string(),
        Val::Int(i) => i.to_string(),
        Val::UInt(u) => u.to_string(),
        Val::F32(f) => unity_asset_yaml::format_f32(*f),
        Val::F64(f) => unity_asset_yaml::format_f64(*f),
        Val::Str(s) => serde_json::to_string(s).unwrap_or_else(|_| format!("{s:?}")),
        Val::Bytes(b) | Val::Typeless(b) => format!("<{} bytes>", b.len()),
        nested => to_json(nested).to_string(),
    }
}

/// The first [`HEAD`] bytes as lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    let mut out = String::new();
    for b in bytes.iter().take(HEAD) {
        out.push_str(&format!("{b:02x}"));
    }
    out
}
