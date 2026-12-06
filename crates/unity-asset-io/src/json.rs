//! Rendering a [`Val`] as JSON, with policies for eliding bulky data.

use crate::value::Val;
use anyhow::{bail, Result};
use serde_json::{json, Map, Number, Value};

/// How to render a value tree as JSON.
#[derive(Clone, Debug)]
pub struct JsonOpts {
    /// Generic arrays longer than this become `{"elided":true,"len":N}`.
    /// `usize::MAX` keeps everything.
    pub max_array: usize,
    /// Byte blobs (`TypelessData`, `vector<UInt8>`) longer than this are elided the same way.
    pub max_bytes: usize,
    /// Field names whose value is always kept in full, however long.
    pub keep_fields: Vec<String>,
    /// How many leading elements an elided array/blob still reports as `"head"`
    /// (0 = no head).
    pub head: usize,
}

impl Default for JsonOpts {
    fn default() -> Self {
        JsonOpts {
            max_array: 256,
            max_bytes: 256,
            keep_fields: Vec::new(),
            head: 0,
        }
    }
}

impl JsonOpts {
    /// Render everything, no elision.
    pub fn full() -> JsonOpts {
        JsonOpts {
            max_array: usize::MAX,
            max_bytes: usize::MAX,
            keep_fields: Vec::new(),
            head: 0,
        }
    }
}

fn num(f: f64) -> Value {
    Number::from_f64(f).map_or(Value::Null, Value::Number)
}

/// Convert `v` to JSON under `opts`. Non-finite floats become `null`.
pub fn to_json(v: &Val, opts: &JsonOpts) -> Value {
    match v {
        Val::F32(f) => num(f64::from(*f)),
        Val::F64(f) => num(*f),
        Val::Int(i) => json!(i),
        Val::UInt(u) => json!(u),
        Val::Bool(b) => json!(b),
        Val::Str(s) => json!(s),
        Val::Bytes(b) | Val::Typeless(b) if b.len() > opts.max_bytes => {
            elided(b.len(), json!(&b[..opts.head.min(b.len())]), opts.head)
        }
        Val::Bytes(b) | Val::Typeless(b) => json!(b),
        Val::Arr(a) if a.len() > opts.max_array => elided(
            a.len(),
            Value::Array(a.iter().take(opts.head).map(|x| to_json(x, opts)).collect()),
            opts.head,
        ),
        Val::Arr(a) => Value::Array(a.iter().map(|x| to_json(x, opts)).collect()),
        Val::Obj(fields) => {
            let mut m = Map::with_capacity(fields.len());
            for (k, x) in fields {
                let kept = opts.keep_fields.iter().any(|f| f == k);
                let rendered = if kept {
                    to_json(x, &JsonOpts::full())
                } else {
                    to_json(x, opts)
                };
                m.insert(k.clone(), rendered);
            }
            Value::Object(m)
        }
    }
}

fn elided(len: usize, head: Value, head_len: usize) -> Value {
    let mut m = Map::new();
    m.insert("elided".into(), json!(true));
    m.insert("len".into(), json!(len));
    if head_len > 0 {
        m.insert("head".into(), head);
    }
    Value::Object(m)
}

/// Like [`to_json`] but stops descending below `depth` levels, replacing deeper
/// containers by a short `"{N fields}"` / `"[N items]"` summary string.
pub fn to_json_depth(v: &Val, opts: &JsonOpts, depth: usize) -> Value {
    match v {
        Val::Obj(fields) if depth == 0 => json!(format!("{{{} fields}}", fields.len())),
        Val::Arr(a) if depth == 0 => json!(format!("[{} items]", a.len())),
        Val::Obj(fields) => {
            let mut m = Map::with_capacity(fields.len());
            for (k, x) in fields {
                m.insert(k.clone(), to_json_depth(x, opts, depth - 1));
            }
            Value::Object(m)
        }
        Val::Arr(a) if a.len() <= opts.max_array => Value::Array(
            a.iter()
                .map(|x| to_json_depth(x, opts, depth - 1))
                .collect(),
        ),
        other => to_json(other, opts),
    }
}

/// Parse JSON back into a [`Val`], the inverse of [`to_json`].
///
/// Numbers become `Int` when the JSON holds an integer and `F64` otherwise; the encoder looks at
/// the type tree, not at the variant, so writing the value back into a float field works. Object
/// keys keep the order `serde_json` gives them, which is sorted unless the `preserve_order`
/// feature is on — again harmless, because the encoder follows the type tree.
///
/// A JSON null has no `Val` equivalent and is an error.
pub fn from_json(value: &Value) -> Result<Val> {
    Ok(match value {
        Value::Null => bail!("JSON null has no value"),
        Value::Bool(flag) => Val::Bool(*flag),
        Value::Number(number) => match (number.as_i64(), number.as_u64(), number.as_f64()) {
            (Some(int), _, _) => Val::Int(int),
            (_, Some(uint), _) => Val::UInt(uint),
            (_, _, Some(float)) => Val::F64(float),
            _ => bail!("{number} is not a finite number"),
        },
        Value::String(text) => Val::Str(text.clone()),
        Value::Array(items) => Val::Arr(items.iter().map(from_json).collect::<Result<_>>()?),
        Value::Object(fields) => Val::Obj(
            fields
                .iter()
                .map(|(key, value)| Ok((key.clone(), from_json(value)?)))
                .collect::<Result<_>>()?,
        ),
    })
}

#[test]
fn json_round_trip_keeps_the_values_and_sorts_the_field_names() {
    let value = Val::Obj(vec![
        ("m_Name".to_string(), Val::Str("Body".to_string())),
        ("m_Count".to_string(), Val::Int(7)),
        ("m_Weight".to_string(), Val::F64(0.5)),
        ("m_Flags".to_string(), Val::Arr(vec![Val::Bool(true)])),
    ]);
    let parsed = from_json(&to_json(&value, &JsonOpts::full())).expect("round trip");

    assert_eq!(parsed.get("m_Name"), Some(&Val::Str("Body".to_string())));
    assert_eq!(parsed.get("m_Count"), Some(&Val::Int(7)));
    assert_eq!(parsed.get("m_Weight"), Some(&Val::F64(0.5)));
    assert_eq!(
        parsed.get("m_Flags"),
        Some(&Val::Arr(vec![Val::Bool(true)]))
    );
    // Field order is not kept: `serde_json`'s map sorts the names unless `preserve_order` is on.
    let names: Vec<&str> = parsed
        .obj()
        .expect("an object")
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, vec!["m_Count", "m_Flags", "m_Name", "m_Weight"]);
    assert!(from_json(&Value::Null).is_err());
}

#[cfg(test)]
mod tests {
    use super::{to_json, JsonOpts};
    use crate::Val;
    use serde_json::json;

    #[test]
    fn elides_long_arrays_and_bytes() {
        let opts = JsonOpts {
            max_array: 2,
            max_bytes: 2,
            ..JsonOpts::default()
        };
        let v = Val::Obj(vec![
            ("b".into(), Val::Bytes(vec![1, 2, 3])),
            ("a".into(), Val::Arr(vec![Val::Int(1); 3])),
            ("s".into(), Val::Bytes(vec![1, 2])),
        ]);
        let j = to_json(&v, &opts);
        assert_eq!(j["b"], json!({"elided": true, "len": 3}));
        assert_eq!(j["a"], json!({"elided": true, "len": 3}));
        assert_eq!(j["s"], json!([1, 2]));
    }

    #[test]
    fn keep_fields_override_elision() {
        let opts = JsonOpts {
            max_array: 1,
            max_bytes: 1,
            keep_fields: vec!["m_Name".into()],
            head: 0,
        };
        let v = Val::Obj(vec![("m_Name".into(), Val::Bytes(vec![1, 2, 3]))]);
        assert_eq!(to_json(&v, &opts)["m_Name"], json!([1, 2, 3]));
    }
}
