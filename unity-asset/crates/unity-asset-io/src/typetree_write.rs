//! Writing values to raw bytes by walking a [`TypeTree`]: the exact inverse of
//! [`crate::typetree_read`], including `kAlignBytes` padding and byte-vector blobs.

use crate::typetree::TypeTree;
use crate::typetree_read::{primitive, Prim};
use crate::value::Val;
use crate::writer::Writer;
use anyhow::{anyhow, bail, Context, Result};

fn int<T: TryFrom<i64>>(v: &Val, what: &str) -> Result<T> {
    let wide = match v {
        Val::Int(i) => *i,
        Val::UInt(u) => i64::try_from(*u).map_err(|_| anyhow!("{what}: {u} out of range"))?,
        other => bail!("{what}: expected an integer, found {}", kind(other)),
    };
    T::try_from(wide).map_err(|_| anyhow!("{what}: {wide} out of range"))
}

fn unsigned(v: &Val, what: &str) -> Result<u64> {
    match v {
        Val::UInt(u) => Ok(*u),
        Val::Int(i) => u64::try_from(*i).map_err(|_| anyhow!("{what}: {i} is negative")),
        other => bail!("{what}: expected an integer, found {}", kind(other)),
    }
}

fn kind(v: &Val) -> &'static str {
    match v {
        Val::F32(_) => "f32",
        Val::F64(_) => "f64",
        Val::Int(_) => "int",
        Val::UInt(_) => "uint",
        Val::Bool(_) => "bool",
        Val::Str(_) => "string",
        Val::Bytes(_) => "bytes",
        Val::Typeless(_) => "typeless",
        Val::Arr(_) => "array",
        Val::Obj(_) => "struct",
    }
}

fn write_primitive(w: &mut Writer, p: Prim, v: &Val, what: &str) -> Result<()> {
    match p {
        Prim::I8 => w.u8(int::<i8>(v, what)? as u8),
        Prim::U8 => w.u8(int::<u8>(v, what)?),
        Prim::I16 => w.i16(int(v, what)?),
        Prim::U16 => w.u16(int(v, what)?),
        Prim::I32 => w.i32(int(v, what)?),
        Prim::U32 => w.u32(int(v, what)?),
        Prim::I64 => w.i64(int(v, what)?),
        Prim::U64 => w.u64(unsigned(v, what)?),
        Prim::F32 => w.f32(
            v.as_f32()
                .with_context(|| format!("{what}: expected a float"))?,
        ),
        Prim::F64 => w.f64(match v {
            Val::F64(f) => *f,
            Val::F32(f) => f64::from(*f),
            other => bail!("{what}: expected a float, found {}", kind(other)),
        }),
        Prim::Bool => w.bool(
            v.as_bool()
                .with_context(|| format!("{what}: expected a bool"))?,
        ),
        Prim::Str => w.aligned_string(
            v.as_str()
                .with_context(|| format!("{what}: expected a string, found {}", kind(v)))?,
        )?,
    }
    Ok(())
}

impl TypeTree {
    /// Serialize `value` as the whole tree (its root node) into `w`.
    pub fn write_root(&self, w: &mut Writer, value: &Val) -> Result<()> {
        self.write(w, 0, value)
    }

    /// Serialize `value` as node `i`.
    pub fn write(&self, w: &mut Writer, i: usize, value: &Val) -> Result<()> {
        let node = self
            .nodes
            .get(i)
            .ok_or_else(|| anyhow!("type-tree node {i} out of range"))?;
        let mut align = node.aligns();
        if let Some(prim) = primitive(&node.typ) {
            write_primitive(w, prim, value, &node.name)?;
        } else if node.typ == "TypelessData" {
            let b = value
                .as_bytes()
                .with_context(|| format!("{}: expected bytes, found {}", node.name, kind(value)))?;
            w.count(b.len())?;
            w.bytes(b);
        } else if let Some(array) = node
            .children
            .first()
            .map(|&c| &self.nodes[c])
            .filter(|c| c.typ == "Array")
        {
            if array.aligns() {
                align = true;
            }
            let elem = *array
                .children
                .get(1)
                .ok_or_else(|| anyhow!("array node without an element type"))?;
            self.write_array(w, elem, value, &node.name)?;
        } else if node.children.is_empty() {
            bail!(
                "cannot write leaf node `{}` of type `{}`",
                node.name,
                node.typ
            );
        } else {
            let fields = value.obj().with_context(|| {
                format!("{}: expected a struct, found {}", node.name, kind(value))
            })?;
            if fields.len() != node.children.len() {
                bail!(
                    "{}: the value has {} fields, the type `{}` has {}",
                    node.name,
                    fields.len(),
                    node.typ,
                    node.children.len()
                );
            }
            for (k, &c) in node.children.iter().enumerate() {
                let name = &self.nodes[c].name;
                let field = match fields.get(k) {
                    Some((n, v)) if n == name => v,
                    _ => value
                        .get(name)
                        .with_context(|| format!("{}: missing field `{name}`", node.name))?,
                };
                self.write(w, c, field)
                    .with_context(|| format!("field `{name}` of `{}`", node.name))?;
            }
        }
        if align {
            w.align(4);
        }
        Ok(())
    }

    fn write_array(&self, w: &mut Writer, elem: usize, value: &Val, what: &str) -> Result<()> {
        let e = self
            .nodes
            .get(elem)
            .ok_or_else(|| anyhow!("array element node {elem} out of range"))?;
        let is_byte = e.children.is_empty() && primitive(&e.typ) == Some(Prim::U8);
        match value {
            Val::Bytes(b) if is_byte => {
                w.count(b.len())?;
                w.bytes(b);
            }
            Val::Arr(items) => {
                w.count(items.len())?;
                for (k, item) in items.iter().enumerate() {
                    self.write(w, elem, item)
                        .with_context(|| format!("element {k} of `{what}`"))?;
                }
            }
            other => bail!("{what}: expected an array, found {}", kind(other)),
        }
        Ok(())
    }
}
