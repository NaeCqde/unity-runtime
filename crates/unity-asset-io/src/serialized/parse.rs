//! Parsing the header and metadata of a SerializedFile.

use super::{External, ObjectEntry, SerializedFile};
use crate::reader::Reader;
use crate::stype::{parse_type, read_tree_blob, SharedSubtree};
use crate::version;
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) fn parse_header(node_name: &str, bytes: &[u8]) -> Result<SerializedFile> {
    let mut r = Reader::new(bytes);
    let mut metadata_size = u64::from(r.be_u32()?);
    let mut declared_size = u64::from(r.be_u32()?);
    let version = r.be_i32()?;
    let mut data_offset = u64::from(r.be_u32()?);
    if version < 17 {
        bail!("SerializedFile version {version} is older than 17 and not supported");
    }
    let endian = r.u8()?;
    let mut reserved = [0u8; 3];
    reserved.copy_from_slice(r.take(3)?);
    let mut header_unknown = [0u8; 8];
    if version >= 22 {
        metadata_size = u64::from(r.be_u32()?);
        declared_size = r.be_i64()? as u64;
        data_offset = r.be_i64()? as u64;
        header_unknown.copy_from_slice(r.take(8)?);
    }
    let big_endian = endian != 0;
    r.set_little_endian(!big_endian);
    let unity_version = r.cstr()?;
    let target_platform = r.i32()?;
    let enable_type_tree = r.bool()?;
    let type_count = r.count()?;
    let mut types = Vec::with_capacity(type_count.min(4096));
    for _ in 0..type_count {
        types.push(parse_type(&mut r, version, enable_type_tree, false)?);
    }
    let object_count = r.count()?;
    let mut objects = Vec::with_capacity(object_count.min(1 << 20));
    for _ in 0..object_count {
        r.align(4);
        let path_id = r.i64()?;
        let byte_start = if version >= 22 {
            r.i64()? as u64
        } else {
            u64::from(r.u32()?)
        };
        let byte_size = r.u32()?;
        let type_id = r.i32()?;
        let class_id = usize::try_from(type_id)
            .ok()
            .and_then(|i| types.get(i))
            .context("object with an out-of-range type id")?
            .class_id;
        objects.push(ObjectEntry {
            path_id,
            byte_start,
            byte_size,
            type_id,
            class_id,
        });
    }
    let scripts = read_scripts(&mut r)?;
    let mut externals = Vec::new();
    let n = r.count()?;
    for _ in 0..n {
        let temp_path = r.cstr()?;
        let mut guid = [0u8; 16];
        guid.copy_from_slice(r.take(16)?);
        let kind = r.i32()?;
        externals.push(External {
            path: r.cstr()?,
            temp_path,
            guid,
            kind,
        });
    }
    let mut ref_types = Vec::new();
    if version >= 20 {
        let n = r.count()?;
        for _ in 0..n {
            ref_types.push(parse_type(&mut r, version, enable_type_tree, true)?);
        }
    }
    let mut shared_subtrees = Vec::new();
    if version >= version::SHARED_SUBTREES {
        // Unity 6: the shared-subtree table sits between the reference types and
        // `userInformation`; each entry is `Hash128` + `u32` size + payload.
        // Source: UnityPy `SerializedFile.__init__` (see `crate::version`).
        let n = r.count()?;
        for _ in 0..n {
            let (hash, bytes) = read_tree_blob(&mut r)?;
            shared_subtrees.push(SharedSubtree { hash, bytes });
        }
    }
    let user_information = r.cstr().unwrap_or_default();
    let extents = objects
        .iter()
        .map(|o| (o.byte_start, o.byte_size))
        .collect();
    let header_len: i64 = if version >= 22 { 48 } else { 20 };
    let metadata_skew = data_offset as i64 - header_len - metadata_size as i64;
    Ok(SerializedFile {
        node_name: node_name.to_owned(),
        version,
        unity_version,
        target_platform,
        enable_type_tree,
        big_endian,
        reserved,
        header_unknown,
        metadata_size,
        metadata_skew,
        data_offset,
        declared_size,
        metadata_end: r.pos(),
        types,
        objects,
        externals,
        ref_types,
        shared_subtrees,
        scripts,
        user_information,
        data: Arc::new(Vec::new()),
        range: 0..0,
        extents,
        removed_extents: Vec::new(),
        replaced: HashMap::new(),
    })
}

fn read_scripts(r: &mut Reader) -> Result<Vec<(i32, i64)>> {
    let n = r.count()?;
    let mut scripts = Vec::with_capacity(n.min(1 << 16));
    for _ in 0..n {
        let file = r.i32()?;
        r.align(4);
        scripts.push((file, r.i64()?));
    }
    Ok(scripts)
}
