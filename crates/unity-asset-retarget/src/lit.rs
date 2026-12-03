//! Literal default values that rules insert into a [`Val`] tree.

use unity_asset_io::Val;

/// A constant value, written so rule tables can be `const` data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lit {
    /// A signed integer (`int`, `SInt64`, ...).
    Int(i64),
    /// An unsigned integer (`UInt8`, `unsigned int`, ...).
    UInt(u64),
    /// A boolean.
    Bool(bool),
    /// A string.
    Str(&'static str),
    /// An empty array of structs or strings.
    EmptyArr,
    /// An empty byte vector (`vector<UInt8>`).
    EmptyBytes,
    /// A struct with the given fields in order.
    Obj(&'static [(&'static str, Lit)]),
}

impl Lit {
    /// A null `PPtr`: `{m_FileID: 0, m_PathID: 0}`.
    pub const NULL_PPTR: Lit = Lit::Obj(&[("m_FileID", Lit::Int(0)), ("m_PathID", Lit::Int(0))]);

    /// The value as a [`Val`].
    pub fn to_val(self) -> Val {
        match self {
            Lit::Int(i) => Val::Int(i),
            Lit::UInt(u) => Val::UInt(u),
            Lit::Bool(b) => Val::Bool(b),
            Lit::Str(s) => Val::Str(s.to_owned()),
            Lit::EmptyArr => Val::Arr(Vec::new()),
            Lit::EmptyBytes => Val::Bytes(Vec::new()),
            Lit::Obj(fields) => Val::Obj(
                fields
                    .iter()
                    .map(|(n, l)| ((*n).to_owned(), l.to_val()))
                    .collect(),
            ),
        }
    }

    /// Whether `v` equals this default (integers compare by value, not signedness).
    pub fn matches(self, v: &Val) -> bool {
        match (self, v) {
            (Lit::Int(a), Val::Int(b)) => a == *b,
            (Lit::Int(a), Val::UInt(b)) => u64::try_from(a).is_ok_and(|a| a == *b),
            (Lit::UInt(a), Val::UInt(b)) => a == *b,
            (Lit::UInt(a), Val::Int(b)) => u64::try_from(*b).is_ok_and(|b| a == b),
            (Lit::Bool(a), Val::Bool(b)) => a == *b,
            (Lit::Str(a), Val::Str(b)) => a == b,
            (Lit::EmptyArr, Val::Arr(a)) => a.is_empty(),
            (Lit::EmptyBytes, Val::Bytes(b)) => b.is_empty(),
            (Lit::EmptyBytes, Val::Arr(a)) => a.is_empty(),
            (Lit::Obj(fields), Val::Obj(have)) => {
                fields.len() == have.len()
                    && fields
                        .iter()
                        .zip(have)
                        .all(|((n, l), (m, v))| *n == m && l.matches(v))
            }
            _ => false,
        }
    }
}
