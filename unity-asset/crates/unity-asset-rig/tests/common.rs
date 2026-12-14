//! Shared helpers for the sample bundles in `/tmp/sm4task`.
#![allow(dead_code)]

use std::path::PathBuf;
use unity_asset_io::{Bundle, Val};

/// Open a sample bundle from `/tmp/sm4task`; `None` (with a note) when it is not installed.
pub fn open(name: &str) -> Option<Bundle> {
    let p = PathBuf::from("/tmp/sm4task").join(name);
    if !p.exists() {
        eprintln!("skipping: {} is missing", p.display());
        return None;
    }
    Some(Bundle::open(&p).expect("open sample bundle"))
}

/// Structural equality that ignores the integer/bool/float width a `Val` was read as.
pub fn same(a: &Val, b: &Val) -> bool {
    match (a, b) {
        (Val::Obj(x), Val::Obj(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|((n, p), (m, q))| n == m && same(p, q))
        }
        (Val::Arr(x), Val::Arr(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q))
        }
        (Val::Bytes(x), Val::Bytes(y)) | (Val::Typeless(x), Val::Typeless(y)) => x == y,
        (Val::Bytes(x), Val::Arr(y)) | (Val::Arr(y), Val::Bytes(x)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|(p, q)| q.as_i64() == Some(i64::from(*p)))
        }
        (Val::Str(x), Val::Str(y)) => x == y,
        (Val::F32(x), Val::F32(y)) => x.to_bits() == y.to_bits(),
        (x, y) => match (x.as_f64(), y.as_f64()) {
            (Some(p), Some(q)) => p == q,
            _ => false,
        },
    }
}

trait AsF64 {
    fn as_f64(&self) -> Option<f64>;
}

impl AsF64 for Val {
    fn as_f64(&self) -> Option<f64> {
        match self {
            Val::Bool(b) => Some(f64::from(u8::from(*b))),
            Val::F32(f) => Some(f64::from(*f)),
            Val::F64(f) => Some(*f),
            Val::Int(i) => Some(*i as f64),
            Val::UInt(u) => Some(*u as f64),
            _ => None,
        }
    }
}
