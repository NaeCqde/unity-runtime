//! Unity type trees: the self-describing field layout stored in every SerializedFile.
//!
//! Unity writes one type tree per `SerializedType` in the *blob* form: a table of
//! fixed-size node records plus a string buffer, where a string reference is either an
//! offset into that buffer or (with the high bit set) an offset into Unity's built-in
//! common-string table. Reading values from a tree lives in [`crate::typetree_read`].

use crate::common_strings::common_string;
use crate::reader::Reader;
use anyhow::{anyhow, bail, Result};

/// `kAlignBytes`: the value is followed by padding to a 4-byte boundary.
pub const META_FLAG_ALIGN: i32 = 0x4000;

/// One field of a type tree.
#[derive(Clone, Debug)]
pub struct Node {
    /// Node format version.
    pub version: u16,
    /// Nesting depth (the root is 0).
    pub level: u8,
    /// `kIsArray` / `kIsManagedReference` style flags.
    pub type_flags: u8,
    /// Type name, e.g. `int`, `string`, `vector`, `PPtr<Mesh>`.
    pub typ: String,
    /// Field name, e.g. `m_Name`.
    pub name: String,
    /// Serialized size in bytes, or -1 for variable-size types.
    pub byte_size: i32,
    /// Index of the node inside the tree.
    pub index: i32,
    /// Meta flags; see [`META_FLAG_ALIGN`].
    pub meta_flag: i32,
    /// Indices of the direct children in [`TypeTree::nodes`].
    pub children: Vec<usize>,
}

impl Node {
    /// A node with no children and neutral flags; handy for building trees by hand.
    pub fn new(level: u8, typ: &str, name: &str, meta_flag: i32) -> Node {
        Node {
            version: 1,
            level,
            type_flags: 0,
            typ: typ.to_owned(),
            name: name.to_owned(),
            byte_size: -1,
            index: 0,
            meta_flag,
            children: Vec::new(),
        }
    }

    /// `true` when the value is followed by padding to a 4-byte boundary.
    pub fn aligns(&self) -> bool {
        self.meta_flag & META_FLAG_ALIGN != 0
    }
}

/// A type tree: a flattened pre-order node list with child links.
#[derive(Clone, Debug)]
pub struct TypeTree {
    pub(crate) nodes: Vec<Node>,
}

fn read_ref_string(value: u32, buf: &[u8]) -> Result<String> {
    if value & 0x8000_0000 != 0 {
        let idx = value & 0x7FFF_FFFF;
        common_string(idx)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("common-string offset {idx} not in the table"))
    } else {
        let start = value as usize;
        let rest = buf
            .get(start..)
            .ok_or_else(|| anyhow!("string offset {start} outside the buffer"))?;
        let n = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| anyhow!("unterminated type-tree string at {start}"))?;
        Ok(String::from_utf8_lossy(&rest[..n]).into_owned())
    }
}

impl TypeTree {
    /// Build a tree from a pre-order node list; children are linked from each node's `level`.
    pub fn from_nodes(mut nodes: Vec<Node>) -> TypeTree {
        let mut stack: Vec<usize> = Vec::new();
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for (i, node) in nodes.iter().enumerate() {
            stack.truncate(usize::from(node.level));
            if let Some(&parent) = stack.last() {
                children[parent].push(i);
            }
            stack.push(i);
        }
        for (n, c) in nodes.iter_mut().zip(children) {
            n.children = c;
        }
        TypeTree { nodes }
    }

    /// Parse the blob form used by SerializedFile version 12 and later.
    pub fn parse_blob(r: &mut Reader, sf_version: i32) -> Result<TypeTree> {
        if sf_version >= 23 {
            let magic = r.take(4)?;
            if magic != b"mhtt" {
                bail!("invalid type-tree blob magic {magic:?}");
            }
            let format_version = r.i32()?;
            if format_version != sf_version {
                bail!("type-tree blob version {format_version} != {sf_version}");
            }
        }
        let node_count = r.count()?;
        let string_size = r.count()?;
        let node_size = if sf_version >= 19 { 32 } else { 24 };
        if node_count == 0 || node_count > 1 << 20 {
            bail!("implausible type-tree node count {node_count}");
        }
        let table = r.take(node_count * node_size)?;
        let strings = r.take(string_size)?;
        let mut nodes = Vec::with_capacity(node_count);
        for rec in table.chunks_exact(node_size) {
            let mut b = Reader::new(rec);
            let version = b.u16()?;
            let level = b.u8()?;
            let type_flags = b.u8()?;
            let typ = read_ref_string(b.u32()?, strings)?;
            let name = read_ref_string(b.u32()?, strings)?;
            nodes.push(Node {
                version,
                level,
                type_flags,
                typ,
                name,
                byte_size: b.i32()?,
                index: b.i32()?,
                meta_flag: b.i32()?,
                children: Vec::new(),
            });
        }
        Ok(TypeTree::from_nodes(nodes))
    }

    /// All nodes in pre-order; index 0 is the root.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// The root node (always present for a parsed tree).
    pub fn root(&self) -> Option<&Node> {
        self.nodes.first()
    }

    /// The node at index `i`.
    pub fn node(&self, i: usize) -> Option<&Node> {
        self.nodes.get(i)
    }

    /// Root node type name, e.g. `Mesh`; empty for an empty tree.
    pub fn type_name(&self) -> &str {
        self.nodes.first().map_or("", |n| n.typ.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::{Node, TypeTree};

    #[test]
    fn links_children_by_level() {
        let t = TypeTree::from_nodes(vec![
            Node::new(0, "Root", "Base", 0),
            Node::new(1, "int", "a", 0),
            Node::new(1, "Inner", "b", 0),
            Node::new(2, "float", "c", 0),
            Node::new(1, "bool", "d", 0),
        ]);
        assert_eq!(t.nodes()[0].children, [1, 2, 4]);
        assert_eq!(t.nodes()[2].children, [3]);
        assert_eq!(t.type_name(), "Root");
    }

    #[test]
    fn common_strings_are_sorted() {
        let t = crate::common_strings::COMMON_STRINGS;
        assert!(t.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
