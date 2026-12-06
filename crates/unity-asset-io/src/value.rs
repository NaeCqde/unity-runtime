//! The neutral value tree a type-tree walk produces for one object.

/// A parsed value. Field order of objects is preserved (Unity field names are unique).
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// `float`.
    F32(f32),
    /// `double`.
    F64(f64),
    /// Signed integer types, widened to 64 bits.
    Int(i64),
    /// Unsigned integer types, widened to 64 bits.
    UInt(u64),
    /// `bool`.
    Bool(bool),
    /// `string`.
    Str(String),
    /// Every `vector<UInt8>`/`vector<char>`.
    Bytes(Vec<u8>),
    /// `TypelessData`: a byte count followed by raw bytes. Unity's text YAML writes it as a
    /// size key plus a sibling `_typelessdata` key, unlike a plain byte vector.
    Typeless(Vec<u8>),
    /// Any other counted array (`vector`, `staticvector`, `map`, ...).
    Arr(Vec<Val>),
    /// A struct: its fields in declaration order.
    Obj(Vec<(String, Val)>),
}

impl Val {
    /// Strict equality: like `==`, but floats compare by bit pattern, so NaN equals the
    /// same NaN and `0.0` differs from `-0.0`. Variants must match too.
    pub fn identical(&self, other: &Val) -> bool {
        match (self, other) {
            (Val::F32(a), Val::F32(b)) => a.to_bits() == b.to_bits(),
            (Val::F64(a), Val::F64(b)) => a.to_bits() == b.to_bits(),
            (Val::Arr(a), Val::Arr(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.identical(y))
            }
            (Val::Obj(a), Val::Obj(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b)
                        .all(|((n, x), (m, y))| n == m && x.identical(y))
            }
            _ => self == other,
        }
    }

    /// The fields of a struct value.
    pub fn obj(&self) -> Option<&[(String, Val)]> {
        match self {
            Val::Obj(f) => Some(f),
            _ => None,
        }
    }

    /// A field of a struct value by name.
    pub fn get(&self, name: &str) -> Option<&Val> {
        self.obj()?.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }

    /// Follow a chain of field names.
    pub fn dig(&self, path: &[&str]) -> Option<&Val> {
        let mut cur = self;
        for name in path {
            cur = cur.get(name)?;
        }
        Some(cur)
    }

    /// A field of a struct value, for editing.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Val> {
        match self {
            Val::Obj(fields) => fields
                .iter_mut()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// Replace a field of a struct value, or add it at the end when it has none.
    ///
    /// Returns whether an existing field was replaced. A non-struct value is left alone and
    /// returns `false`.
    pub fn set(&mut self, name: &str, value: Val) -> bool {
        match self {
            Val::Obj(fields) => match fields.iter_mut().find(|(key, _)| key == name) {
                Some((_, slot)) => {
                    *slot = value;
                    true
                }
                None => {
                    fields.push((name.to_string(), value));
                    false
                }
            },
            _ => false,
        }
    }

    /// Follow a chain of field names, for editing.
    pub fn dig_mut(&mut self, path: &[&str]) -> Option<&mut Val> {
        let mut cur = self;
        for name in path {
            cur = cur.get_mut(name)?;
        }
        Some(cur)
    }

    /// The elements of a generic array.
    pub fn as_arr(&self) -> Option<&[Val]> {
        match self {
            Val::Arr(a) => Some(a),
            _ => None,
        }
    }

    /// The text of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The bytes of a [`Val::Bytes`] or [`Val::Typeless`] value.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Val::Bytes(b) | Val::Typeless(b) => Some(b),
            _ => None,
        }
    }

    /// Bytes whether the value is [`Val::Bytes`], [`Val::Typeless`] or an array of small integers.
    pub fn byte_vec(&self) -> Vec<u8> {
        match self {
            Val::Bytes(b) | Val::Typeless(b) => b.clone(),
            Val::Arr(a) => a
                .iter()
                .filter_map(|x| x.as_u32())
                .map(|u| u as u8)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Any numeric value as `i64` (floats truncate, `u64` wraps).
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Val::Int(i) => Some(*i),
            Val::UInt(u) => Some(*u as i64),
            Val::F32(f) => Some(*f as i64),
            Val::F64(f) => Some(*f as i64),
            _ => None,
        }
    }

    /// Any numeric value as `u32` (truncating).
    pub fn as_u32(&self) -> Option<u32> {
        self.as_i64().map(|i| i as u32)
    }

    /// Any numeric value as `f32`.
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Val::F32(f) => Some(*f),
            Val::F64(f) => Some(*f as f32),
            Val::Int(i) => Some(*i as f32),
            Val::UInt(u) => Some(*u as f32),
            _ => None,
        }
    }

    /// A boolean, or a non-zero integer.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Val::Bool(b) => Some(*b),
            Val::Int(i) => Some(*i != 0),
            Val::UInt(u) => Some(*u != 0),
            _ => None,
        }
    }

    /// A `PPtr<T>` as `(m_FileID, m_PathID)`, whatever spelling the tree came from.
    ///
    /// A bundle spells a pointer as the struct `{m_FileID, m_PathID}`; Unity's text form
    /// spells the same pointer as the reference `{fileID: N}` (and adds `m_FileID: F` when it
    /// names another file), which points inside its own file by default (file index 0).
    /// Reading both here keeps every pointer reader working on either tree. A reference that
    /// names a `guid` points into another file, whose index only a bundle's externals list
    /// gives, so it is not a pointer.
    pub fn pptr(&self) -> Option<(i64, i64)> {
        if let (Some(f), Some(p)) = (self.get("m_FileID"), self.get("m_PathID")) {
            return Some((f.as_i64()?, p.as_i64()?));
        }
        if self.get("guid").is_some() {
            return None;
        }
        let file = self.get("m_FileID").and_then(Val::as_i64).unwrap_or(0);
        Some((file, self.get("fileID")?.as_i64()?))
    }

    /// A `Vector3f`/`Vector4f`/`Quaternionf`/`ColorRGBA` (or a float array) as floats.
    pub fn floats(&self) -> Option<Vec<f32>> {
        match self {
            Val::Arr(a) => a.iter().map(|v| v.as_f32()).collect(),
            Val::Obj(f) if !f.is_empty() => f.iter().map(|(_, v)| v.as_f32()).collect(),
            _ => None,
        }
    }
}
