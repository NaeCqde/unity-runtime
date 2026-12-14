//! Integer vectors that Unity's YAML writer spells as one hex string.
//!
//! `vector<UInt8>` is already a byte blob in the value tree. Unity also writes the
//! unsigned 16- and 32-bit vectors that way (`m_BoneNameHashes`, `m_VariableBoneCountWeights.m_Data`,
//! `AvatarMask.m_Mask`, ...: empty ones are `key: `, not `[]`), but the value tree keeps them
//! as arrays of integers. [`pack_arrays`] walks a value together with its type tree and
//! turns those arrays into little-endian byte blobs.

use unity_asset_io::{TypeTree, Val};

/// Byte width of an unsigned integer element type that Unity writes as hex.
fn hex_width(typ: &str) -> Option<usize> {
    match typ {
        "unsigned short" | "UInt16" => Some(2),
        "unsigned int" | "UInt32" => Some(4),
        _ => None,
    }
}

/// Replace every unsigned 16/32-bit integer array of `val` by its little-endian bytes.
pub fn pack_arrays(tree: &TypeTree, val: Val) -> Val {
    pack(tree, 0, val)
}

fn pack(tree: &TypeTree, idx: usize, val: Val) -> Val {
    let Some(node) = tree.node(idx) else {
        return val;
    };
    match val {
        Val::Obj(fields) => Val::Obj(
            fields
                .into_iter()
                .enumerate()
                .map(|(i, (name, v))| {
                    let child = node
                        .children
                        .get(i)
                        .copied()
                        .filter(|&c| tree.node(c).is_some_and(|n| n.name == name));
                    match child {
                        Some(c) => (name, pack(tree, c, v)),
                        None => (name, v),
                    }
                })
                .collect(),
        ),
        Val::Arr(items) => {
            let elem = node
                .children
                .first()
                .and_then(|&a| tree.node(a))
                .filter(|a| a.typ == "Array")
                .and_then(|a| a.children.get(1).copied());
            let Some(elem) = elem else {
                return Val::Arr(items);
            };
            let node = tree.node(elem);
            if let Some(width) = node.and_then(|n| hex_width(&n.typ)) {
                return match to_bytes(&items, width) {
                    Some(bytes) => Val::Bytes(bytes),
                    None => Val::Arr(items),
                };
            }
            if node.is_some_and(|n| n.children.is_empty()) {
                return Val::Arr(items);
            }
            Val::Arr(items.into_iter().map(|v| pack(tree, elem, v)).collect())
        }
        other => other,
    }
}

fn to_bytes(items: &[Val], width: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(items.len() * width);
    for v in items {
        let Val::UInt(u) = v else {
            return None;
        };
        out.extend_from_slice(&u.to_le_bytes()[..width]);
    }
    Some(out)
}
