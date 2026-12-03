//! Typed access helpers over [`Val`] and the [`Model`] trait every typed class implements.
//!
//! Round-tripping is faithful by construction: each class keeps the fields it does not
//! model in a [`Residual`] together with the original field order, so `to_val` re-emits
//! exactly what `from_val` read.

use anyhow::{anyhow, Context, Result};
use unity_asset_io::Val;

/// A typed view of a [`Val`] that can be read and written back.
pub trait Model: Sized {
    /// Build the typed value from a parsed field tree.
    fn from_val(v: &Val) -> Result<Self>;
    /// Write the typed value back to a field tree (the inverse of [`Model::from_val`]).
    fn to_val(&self) -> Val;
}

/// Fields a class does not model plus the original field order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Residual {
    order: Vec<String>,
    extra: Vec<(String, Val)>,
}

impl Residual {
    /// Split `v` (a struct value) into the `modelled` fields and the rest.
    pub fn split(v: &Val, modelled: &[&str]) -> Result<Residual> {
        let fields = v.obj().ok_or_else(|| anyhow!("expected a struct value"))?;
        let mut r = Residual::default();
        for (name, val) in fields {
            r.order.push(name.clone());
            if !modelled.contains(&name.as_str()) {
                r.extra.push((name.clone(), val.clone()));
            }
        }
        Ok(r)
    }

    /// Rebuild the struct: fields in the original order, `modelled` values taking
    /// precedence, unknown new fields appended.
    pub fn assemble(&self, mut modelled: Vec<(&str, Val)>) -> Val {
        let mut out = Vec::with_capacity(self.order.len() + modelled.len());
        for name in &self.order {
            if let Some(pos) = modelled.iter().position(|(n, _)| n == name) {
                out.push((name.clone(), modelled.remove(pos).1));
            } else if let Some((_, v)) = self.extra.iter().find(|(n, _)| n == name) {
                out.push((name.clone(), v.clone()));
            }
        }
        out.extend(modelled.into_iter().map(|(n, v)| (n.to_owned(), v)));
        Val::Obj(out)
    }

    /// The unmodelled fields in their original order.
    pub fn extra(&self) -> &[(String, Val)] {
        &self.extra
    }

    /// One unmodelled field by name.
    pub fn get(&self, name: &str) -> Option<&Val> {
        self.extra.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

/// A required field.
pub fn field<'a>(v: &'a Val, name: &str) -> Result<&'a Val> {
    v.get(name).ok_or_else(|| anyhow!("missing field `{name}`"))
}

/// A required `float` field.
pub fn get_f32(v: &Val, name: &str) -> Result<f32> {
    field(v, name)?
        .as_f32()
        .ok_or_else(|| anyhow!("field `{name}` is not a number"))
}

/// A required signed integer field.
pub fn get_i64(v: &Val, name: &str) -> Result<i64> {
    field(v, name)?
        .as_i64()
        .ok_or_else(|| anyhow!("field `{name}` is not an integer"))
}

/// A required integer field as `i32`.
pub fn get_i32(v: &Val, name: &str) -> Result<i32> {
    Ok(get_i64(v, name)? as i32)
}

/// A required integer field as `u32`.
pub fn get_u32(v: &Val, name: &str) -> Result<u32> {
    Ok(get_i64(v, name)? as u32)
}

/// A required integer field as `u64`.
pub fn get_u64(v: &Val, name: &str) -> Result<u64> {
    Ok(get_i64(v, name)? as u64)
}

/// A required `bool` field.
pub fn get_bool(v: &Val, name: &str) -> Result<bool> {
    field(v, name)?
        .as_bool()
        .ok_or_else(|| anyhow!("field `{name}` is not a bool"))
}

/// A required string field.
pub fn get_string(v: &Val, name: &str) -> Result<String> {
    field(v, name)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("field `{name}` is not a string"))
}

/// A required byte-vector field.
pub fn get_bytes(v: &Val, name: &str) -> Result<Vec<u8>> {
    match field(v, name)? {
        Val::Bytes(b) | Val::Typeless(b) => Ok(b.clone()),
        Val::Arr(_) => Ok(field(v, name)?.byte_vec()),
        _ => Err(anyhow!("field `{name}` is not a byte vector")),
    }
}

/// A required nested struct, via its [`Model`] impl.
pub fn get_model<T: Model>(v: &Val, name: &str) -> Result<T> {
    T::from_val(field(v, name)?).with_context(|| format!("in field `{name}`"))
}

fn items<'a>(v: &'a Val, name: &str) -> Result<&'a [Val]> {
    match field(v, name)? {
        Val::Arr(a) => Ok(a),
        Val::Bytes(b) if b.is_empty() => Ok(&[]),
        _ => Err(anyhow!("field `{name}` is not an array")),
    }
}

/// A required array of structs.
pub fn get_models<T: Model>(v: &Val, name: &str) -> Result<Vec<T>> {
    items(v, name)?
        .iter()
        .enumerate()
        .map(|(i, e)| T::from_val(e).with_context(|| format!("in `{name}[{i}]`")))
        .collect()
}

/// A required array of integers as `u32`.
pub fn get_u32s(v: &Val, name: &str) -> Result<Vec<u32>> {
    items(v, name)?
        .iter()
        .map(|e| {
            e.as_u32()
                .ok_or_else(|| anyhow!("`{name}` holds a non-integer"))
        })
        .collect()
}

/// A required array of integers as `i32`.
pub fn get_i32s(v: &Val, name: &str) -> Result<Vec<i32>> {
    Ok(get_u32s(v, name)?.into_iter().map(|u| u as i32).collect())
}

/// A required array of floats.
pub fn get_f32s(v: &Val, name: &str) -> Result<Vec<f32>> {
    items(v, name)?
        .iter()
        .map(|e| {
            e.as_f32()
                .ok_or_else(|| anyhow!("`{name}` holds a non-number"))
        })
        .collect()
}

/// A required array of strings.
pub fn get_strings(v: &Val, name: &str) -> Result<Vec<String>> {
    items(v, name)?
        .iter()
        .map(|e| {
            e.as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("`{name}` holds a non-string"))
        })
        .collect()
}

/// A required `map<string, T>` / `map<uint, string>` as raw `(first, second)` pairs.
pub fn get_pairs<'a>(v: &'a Val, name: &str) -> Result<Vec<(&'a Val, &'a Val)>> {
    items(v, name)?
        .iter()
        .map(|e| Ok((field(e, "first")?, field(e, "second")?)))
        .collect()
}

/// `map` of `(u32, string)` pairs (`m_TOS`).
pub fn get_hash_names(v: &Val, name: &str) -> Result<Vec<(u32, String)>> {
    get_pairs(v, name)?
        .into_iter()
        .map(|(k, s)| {
            Ok((
                k.as_u32()
                    .ok_or_else(|| anyhow!("map key is not an integer"))?,
                s.as_str()
                    .ok_or_else(|| anyhow!("map value is not a string"))?
                    .to_owned(),
            ))
        })
        .collect()
}

/// A struct value from `(name, value)` pairs.
pub fn obj(fields: Vec<(&str, Val)>) -> Val {
    Val::Obj(fields.into_iter().map(|(n, v)| (n.to_owned(), v)).collect())
}

/// `Val::UInt`.
pub fn u(x: impl Into<u64>) -> Val {
    Val::UInt(x.into())
}

/// `Val::Int`.
pub fn i(x: impl Into<i64>) -> Val {
    Val::Int(x.into())
}

/// An array of structs.
pub fn models_val<T: Model>(items: &[T]) -> Val {
    Val::Arr(items.iter().map(Model::to_val).collect())
}

/// An array of unsigned integers.
pub fn u32s_val(items: &[u32]) -> Val {
    Val::Arr(items.iter().map(|&x| Val::UInt(u64::from(x))).collect())
}

/// An array of signed integers.
pub fn i32s_val(items: &[i32]) -> Val {
    Val::Arr(items.iter().map(|&x| Val::Int(i64::from(x))).collect())
}

/// An array of floats.
pub fn f32s_val(items: &[f32]) -> Val {
    Val::Arr(items.iter().map(|&x| Val::F32(x)).collect())
}

/// An array of strings.
pub fn strings_val(items: &[String]) -> Val {
    Val::Arr(items.iter().map(|s| Val::Str(s.clone())).collect())
}

/// A `map<uint, string>` (`m_TOS`).
pub fn hash_names_val(items: &[(u32, String)]) -> Val {
    Val::Arr(
        items
            .iter()
            .map(|(k, s)| obj(vec![("first", u(*k)), ("second", Val::Str(s.clone()))]))
            .collect(),
    )
}
