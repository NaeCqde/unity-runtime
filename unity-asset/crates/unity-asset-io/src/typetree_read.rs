//! Reading values from raw bytes by walking a [`TypeTree`].
//!
//! The walk uses only Unity's on-disk primitives, the `Array` marker and the `kAlignBytes`
//! meta flag; there are no hardcoded struct layouts.

use crate::reader::Reader;
use crate::typetree::TypeTree;
use crate::value::Val;
use anyhow::{anyhow, bail, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prim {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    I64,
    U64,
    F32,
    F64,
    Bool,
    Str,
}

pub(crate) fn primitive(typ: &str) -> Option<Prim> {
    Some(match typ {
        "SInt8" => Prim::I8,
        "char" | "UInt8" => Prim::U8,
        "short" | "SInt16" => Prim::I16,
        "unsigned short" | "UInt16" => Prim::U16,
        "int" | "SInt32" => Prim::I32,
        "unsigned int" | "UInt32" | "Type*" => Prim::U32,
        "long long" | "SInt64" => Prim::I64,
        "unsigned long long" | "UInt64" | "FileSize" => Prim::U64,
        "float" => Prim::F32,
        "double" => Prim::F64,
        "bool" => Prim::Bool,
        "string" => Prim::Str,
        _ => return None,
    })
}

fn read_primitive(r: &mut Reader, p: Prim) -> Result<Val> {
    Ok(match p {
        Prim::I8 => Val::Int(i64::from(r.i8()?)),
        Prim::U8 => Val::UInt(u64::from(r.u8()?)),
        Prim::I16 => Val::Int(i64::from(r.i16()?)),
        Prim::U16 => Val::UInt(u64::from(r.u16()?)),
        Prim::I32 => Val::Int(i64::from(r.i32()?)),
        Prim::U32 => Val::UInt(u64::from(r.u32()?)),
        Prim::I64 => Val::Int(r.i64()?),
        Prim::U64 => Val::UInt(r.u64()?),
        Prim::F32 => Val::F32(r.f32()?),
        Prim::F64 => Val::F64(r.f64()?),
        Prim::Bool => Val::Bool(r.bool()?),
        Prim::Str => Val::Str(r.aligned_string()?),
    })
}

impl TypeTree {
    /// Read one value of the whole tree (its root node) from `r`.
    pub fn read_root(&self, r: &mut Reader) -> Result<Val> {
        self.read(r, 0)
    }

    /// Read the root struct's fields in order, stopping after the field called `stop`.
    ///
    /// Objects carry `m_Name` near the front, so this is much cheaper than a full read
    /// when only the name is wanted. Roots that are not structs are read whole.
    pub fn read_until(&self, r: &mut Reader, stop: &str) -> Result<Val> {
        let root = self
            .nodes
            .first()
            .ok_or_else(|| anyhow!("empty type tree"))?;
        if root.children.is_empty() || primitive(&root.typ).is_some() || root.typ == "TypelessData"
        {
            return self.read(r, 0);
        }
        let mut fields = Vec::new();
        for &c in &root.children {
            let v = self.read(r, c)?;
            let name = self.nodes[c].name.clone();
            let done = name == stop;
            fields.push((name, v));
            if done {
                break;
            }
        }
        Ok(Val::Obj(fields))
    }

    /// Read one value of the node `i` from `r`.
    pub fn read(&self, r: &mut Reader, i: usize) -> Result<Val> {
        let node = self
            .nodes
            .get(i)
            .ok_or_else(|| anyhow!("type-tree node {i} out of range"))?;
        let mut align = node.aligns();
        let v = if let Some(prim) = primitive(&node.typ) {
            read_primitive(r, prim)?
        } else if node.typ == "TypelessData" {
            let n = r.count()?;
            Val::Typeless(r.take(n)?.to_vec())
        } else if let Some(array) = node
            .children
            .first()
            .map(|&c| &self.nodes[c])
            .filter(|c| c.typ == "Array")
        {
            if array.aligns() {
                align = true;
            }
            let size = r.count()?;
            let elem = *array
                .children
                .get(1)
                .ok_or_else(|| anyhow!("array node without an element type"))?;
            self.read_array(r, elem, size)?
        } else if node.children.is_empty() {
            bail!(
                "cannot read leaf node `{}` of type `{}`",
                node.name,
                node.typ
            );
        } else {
            let mut fields = Vec::with_capacity(node.children.len());
            for &c in &node.children {
                let v = self.read(r, c)?;
                fields.push((self.nodes[c].name.clone(), v));
            }
            Val::Obj(fields)
        };
        if align {
            r.align(4);
        }
        Ok(v)
    }

    fn read_array(&self, r: &mut Reader, elem: usize, size: usize) -> Result<Val> {
        let e = self
            .nodes
            .get(elem)
            .ok_or_else(|| anyhow!("array element node {elem} out of range"))?;
        // Byte vectors are stored as one blob: orders of magnitude cheaper than a Val each.
        if e.children.is_empty() && primitive(&e.typ) == Some(Prim::U8) {
            return Ok(Val::Bytes(r.take(size)?.to_vec()));
        }
        let mut out = Vec::with_capacity(size.min(1 << 16));
        for _ in 0..size {
            out.push(self.read(r, elem)?);
        }
        Ok(Val::Arr(out))
    }
}
