//! `unity-toolkit asset strip`: write a bundle without the objects of the given classes.
//!
//! The rows of the stripped objects leave the object table and their bodies leave the data
//! section; the objects that referenced them keep their bytes and their `PPtr`s as they were, so
//! those references are now dangling — the strip reports that they are lost instead of fixing
//! them. The header (and with it `unityRevision`) is written back as it was read.

use crate::asset::classes;
use crate::asset::cli;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::write;
use anyhow::{bail, Result};
use serde_json::json;
use unity_asset_io::{Bundle, Compression, WriteOptions};

/// One `--class` of a strip: the class it named and how many objects of it went.
#[derive(Debug)]
pub struct ClassStrip {
    /// The Unity class id the strip matched.
    pub class_id: i32,
    /// The class name as the bundle spells it.
    pub class: String,
    /// How many objects of this class were removed.
    pub removed: usize,
}

/// Strip every object of `class_ids` from `bundle` and report what went, one entry per class.
///
/// References to the stripped objects are left as they were: the holding objects keep their
/// bytes and their `PPtr`s, which now name objects that are gone. Fails when not one object of
/// any of the classes was found, so an empty write cannot pass as a success.
pub fn strip(bundle: &mut Bundle, class_ids: &[i32]) -> Result<Vec<ClassStrip>> {
    let mut out = Vec::with_capacity(class_ids.len());
    let mut total = 0;
    for &class_id in class_ids {
        let mut removed = 0;
        let mut class = String::new();
        for file in 0..bundle.files().len() {
            let ids: Vec<i64> = bundle.files()[file]
                .objects()
                .iter()
                .filter(|object| object.class_id == class_id)
                .map(|object| object.path_id)
                .collect();
            if ids.is_empty() {
                continue;
            }
            class = bundle.files()[file].class_name(class_id);
            if let Some(serialized) = bundle.file_mut(file) {
                removed += serialized.remove(&ids);
            }
        }
        total += removed;
        out.push(ClassStrip {
            class_id,
            class,
            removed,
        });
    }
    if total == 0 {
        let wanted: Vec<String> = class_ids.iter().map(|id| id.to_string()).collect();
        bail!(
            "no objects to strip: the bundle holds none of class {} ({} object(s) in total)",
            wanted.join(", "),
            bundle
                .files()
                .iter()
                .map(|f| f.objects().len())
                .sum::<usize>()
        );
    }
    Ok(out)
}

/// Keep only the first `keep` objects of every file and drop the rest; report how many went.
///
/// This is the halving tool: a cause that is not one class is found by cutting the bundle in
/// half and seeing which half still fails. References to the dropped objects are left as they
/// were and dangle, exactly as in `strip`.
pub fn keep_first(bundle: &mut Bundle, keep: usize) -> Result<usize> {
    let mut removed = 0;
    for file in 0..bundle.files().len() {
        let objects = bundle.files()[file].objects();
        if objects.len() <= keep {
            continue;
        }
        let ids: Vec<i64> = objects[keep..]
            .iter()
            .map(|object| object.path_id)
            .collect();
        if let Some(serialized) = bundle.file_mut(file) {
            removed += serialized.remove(&ids);
        }
    }
    if removed == 0 {
        bail!(
            "nothing to keep: every file holds {keep} object(s) or fewer",
            keep = keep
        );
    }
    Ok(removed)
}

/// Run `unity-toolkit asset strip`.
pub async fn run(args: &cli::StripArgs, json: bool) -> Result<()> {
    if args.class.is_empty() && args.keep_first.is_none() {
        bail!("nothing to do: give --class and/or --keep-first");
    }
    let input = Input::open_async(&args.input).await?;
    let class_ids: Vec<i32> = args
        .class
        .iter()
        .map(|spec| classes::resolve(&input, spec))
        .collect::<Result<_>>()?;
    let Input::Bundle { mut bundle, .. } = input else {
        bail!(
            "{} is not a bundle: strip works on UnityFS bundles only",
            args.input.display()
        );
    };
    let stripped = if class_ids.is_empty() {
        Vec::new()
    } else {
        strip(&mut bundle, &class_ids)?
    };
    let kept_removed = match args.keep_first {
        Some(keep) => keep_first(&mut bundle, keep)?,
        None => 0,
    };
    let removed: usize = stripped.iter().map(|entry| entry.removed).sum::<usize>() + kept_removed;
    let objects_after: usize = bundle.files().iter().map(|file| file.objects().len()).sum();
    let options = WriteOptions {
        compression: Compression::Lz4,
        reuse_blocks: false,
        ..WriteOptions::default()
    };
    let bytes = tokio::task::block_in_place(|| bundle.to_bytes(&options))?;
    let destination = write::destination(&args.output, json)?;
    let report = write::write_bytes(&destination, &bytes, None)?;
    if json {
        return print_json(&json!({
            "input": args.input.display().to_string(),
            "output": args.output.display().to_string(),
            "removed": removed,
            "keptFirst": args.keep_first,
            "classes": stripped.iter().map(|entry| json!({
                "classId": entry.class_id,
                "class": entry.class,
                "removed": entry.removed,
            })).collect::<Vec<_>>(),
            "objectsAfter": objects_after,
            "bytes": bytes.len(),
            "compression": "lz4",
            "references": "left as they were; references to the stripped objects now dangle",
            "write": report.to_json(),
        }));
    }
    let per_class: Vec<String> = stripped
        .iter()
        .map(|entry| format!("{} {}", entry.class, entry.removed))
        .collect();
    eprintln!("stripped {removed} object(s): {}", per_class.join(", "));
    if let Some(keep) = args.keep_first {
        eprintln!("kept the first {keep} object(s) of every file and dropped {kept_removed}");
    }
    eprintln!("references to the stripped objects are left as they were and now dangle");
    eprintln!(
        "wrote {}: {objects_after} object(s), {} bytes (lz4)",
        destination.describe(),
        bytes.len()
    );
    eprintln!("{}", report.human());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::strip;
    use std::collections::BTreeMap;
    use unity_asset_io::{Bundle, Compression, Val, WriteOptions};

    // -----------------------------------------------------------------------
    // Minimal synthetic UnityFS (v8) + SerializedFile (v22) builder
    // -----------------------------------------------------------------------

    #[derive(Default)]
    struct Le(Vec<u8>);

    impl Le {
        fn u8(&mut self, v: u8) {
            self.0.push(v);
        }
        fn i16(&mut self, v: i16) {
            self.0.extend_from_slice(&v.to_le_bytes());
        }
        fn i32(&mut self, v: i32) {
            self.0.extend_from_slice(&v.to_le_bytes());
        }
        fn u32(&mut self, v: u32) {
            self.0.extend_from_slice(&v.to_le_bytes());
        }
        fn i64(&mut self, v: i64) {
            self.0.extend_from_slice(&v.to_le_bytes());
        }
        fn cstr(&mut self, s: &str) {
            self.0.extend_from_slice(s.as_bytes());
            self.0.push(0);
        }
        fn unity_str(&mut self, s: &str) {
            self.i32(s.len() as i32);
            self.0.extend_from_slice(s.as_bytes());
            self.align(4);
        }
        fn pptr(&mut self, file_id: i32, path_id: i64) {
            self.i32(file_id);
            self.i64(path_id);
        }
        fn align(&mut self, n: usize) {
            while !self.0.len().is_multiple_of(n) {
                self.0.push(0);
            }
        }
        fn bytes(&mut self, b: &[u8]) {
            self.0.extend_from_slice(b);
        }
    }

    type TreeRow<'a> = (u8, &'a str, &'a str, i32);

    fn tree_blob(rows: &[TreeRow<'_>]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut offsets: BTreeMap<String, u32> = BTreeMap::new();
        let mut intern = |s: &str| -> u32 {
            if let Some(&off) = offsets.get(s) {
                return off;
            }
            let off = strings.len() as u32;
            strings.extend_from_slice(s.as_bytes());
            strings.push(0);
            offsets.insert(s.to_owned(), off);
            off
        };

        let mut nodes_bytes = Vec::new();
        for (idx, &(level, typ, name, meta_flag)) in rows.iter().enumerate() {
            let typ_off = intern(typ);
            let name_off = intern(name);
            nodes_bytes.extend_from_slice(&1u16.to_le_bytes()); // m_Version
            nodes_bytes.push(level);
            nodes_bytes.push(0); // m_TypeFlags
            nodes_bytes.extend_from_slice(&typ_off.to_le_bytes());
            nodes_bytes.extend_from_slice(&name_off.to_le_bytes());
            nodes_bytes.extend_from_slice(&(-1i32).to_le_bytes()); // byte_size
            nodes_bytes.extend_from_slice(&(idx as i32).to_le_bytes()); // index
            nodes_bytes.extend_from_slice(&meta_flag.to_le_bytes());
            nodes_bytes.extend_from_slice(&0u64.to_le_bytes()); // ref_type_hash
        }

        let mut out = Vec::new();
        out.extend_from_slice(&(rows.len() as i32).to_le_bytes());
        out.extend_from_slice(&(strings.len() as i32).to_le_bytes());
        out.extend_from_slice(&nodes_bytes);
        out.extend_from_slice(&strings);
        out
    }

    fn push_string(rows: &mut Vec<TreeRow<'static>>, level: u8, name: &'static str) {
        rows.extend_from_slice(&[
            (
                level,
                "string",
                name,
                unity_asset_io::typetree::META_FLAG_ALIGN,
            ),
            (
                level + 1,
                "Array",
                "Array",
                unity_asset_io::typetree::META_FLAG_ALIGN,
            ),
            (level + 2, "int", "size", 0),
            (level + 2, "char", "data", 0),
        ]);
    }

    fn push_pptr(
        rows: &mut Vec<TreeRow<'static>>,
        level: u8,
        typ: &'static str,
        name: &'static str,
    ) {
        rows.extend_from_slice(&[
            (level, typ, name, 0),
            (level + 1, "int", "m_FileID", 0),
            (level + 1, "SInt64", "m_PathID", 0),
        ]);
    }

    struct SynthType {
        class_id: i32,
        blob: Vec<u8>,
    }

    struct SynthObj {
        path_id: i64,
        type_index: i32,
        body: Vec<u8>,
    }

    fn build_bundle(types: &[SynthType], objects: &[SynthObj]) -> Bundle {
        // Assemble data section (each object 8-byte aligned).
        let mut data = Vec::new();
        let mut extents = Vec::with_capacity(objects.len());
        for obj in objects {
            while !data.len().is_multiple_of(8) {
                data.push(0);
            }
            let start = data.len() as i64;
            data.extend_from_slice(&obj.body);
            extents.push((start, obj.body.len() as u32));
        }

        let mut meta = Le::default();
        meta.cstr("2022.3.22f1");
        meta.i32(19); // StandaloneWindows64
        meta.u8(1); // enable_type_tree
        meta.i32(types.len() as i32);
        for t in types {
            meta.i32(t.class_id);
            meta.u8(0); // is_stripped
            meta.i16(-1); // script_type_index
            meta.bytes(&[0u8; 16]); // old_type_hash
            meta.bytes(&t.blob);
            meta.i32(0); // type_dependencies
        }
        meta.i32(objects.len() as i32);
        for (obj, &(byte_start, byte_size)) in objects.iter().zip(&extents) {
            meta.align(4);
            meta.i64(obj.path_id);
            meta.i64(byte_start);
            meta.u32(byte_size);
            meta.i32(obj.type_index);
        }
        meta.i32(0); // scripts
        meta.i32(0); // externals
        meta.i32(0); // ref_types
        meta.cstr(""); // user_information

        let metadata_size = meta.0.len() as u32;
        let mut sf = Vec::new();
        sf.extend_from_slice(&0u32.to_be_bytes());
        sf.extend_from_slice(&0u32.to_be_bytes());
        sf.extend_from_slice(&22i32.to_be_bytes());
        sf.extend_from_slice(&0u32.to_be_bytes());
        sf.push(0); // little-endian
        sf.extend_from_slice(&[0u8; 3]);
        sf.extend_from_slice(&metadata_size.to_be_bytes());
        let file_size_at = sf.len();
        sf.extend_from_slice(&0i64.to_be_bytes()); // file_size (patched)
        let data_offset_at = sf.len();
        sf.extend_from_slice(&0i64.to_be_bytes()); // data_offset (patched)
        sf.extend_from_slice(&[0u8; 8]);
        assert_eq!(sf.len(), 48);
        sf.extend_from_slice(&meta.0);
        while !sf.len().is_multiple_of(16) {
            sf.push(0);
        }
        let data_offset = sf.len() as i64;
        sf.extend_from_slice(&data);
        let file_size = sf.len() as i64;
        sf[file_size_at..file_size_at + 8].copy_from_slice(&file_size.to_be_bytes());
        sf[data_offset_at..data_offset_at + 8].copy_from_slice(&data_offset.to_be_bytes());

        // Wrap the SerializedFile in a UnityFS v8 bundle (node flags = 4).
        let mut info = Vec::new();
        info.extend_from_slice(&[0u8; 16]); // stream hash
        info.extend_from_slice(&1i32.to_be_bytes()); // 1 block
        info.extend_from_slice(&(sf.len() as u32).to_be_bytes());
        info.extend_from_slice(&(sf.len() as u32).to_be_bytes());
        info.extend_from_slice(&0u16.to_be_bytes()); // uncompressed
        info.extend_from_slice(&1i32.to_be_bytes()); // 1 node
        info.extend_from_slice(&0i64.to_be_bytes()); // offset
        info.extend_from_slice(&(sf.len() as i64).to_be_bytes());
        info.extend_from_slice(&4u32.to_be_bytes()); // NODE_FLAG_SERIALIZED
        info.extend_from_slice(b"CAB-synth\0");

        let mut out = Vec::new();
        out.extend_from_slice(b"UnityFS\0");
        out.extend_from_slice(&8u32.to_be_bytes());
        out.extend_from_slice(b"5.x.x\0");
        out.extend_from_slice(b"2022.3.22f1\0");
        let size_at = out.len();
        out.extend_from_slice(&0i64.to_be_bytes());
        out.extend_from_slice(&(info.len() as u32).to_be_bytes());
        out.extend_from_slice(&(info.len() as u32).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        while !out.len().is_multiple_of(16) {
            out.push(0);
        }
        out.extend_from_slice(&info);
        out.extend_from_slice(&sf);
        let total = out.len() as i64;
        out[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());

        Bundle::from_bytes(&out).expect("parse synthetic bundle")
    }

    // -----------------------------------------------------------------------
    // Type trees and bodies of the synthetic objects
    // -----------------------------------------------------------------------

    fn shader_tree() -> Vec<u8> {
        let mut r = vec![(0, "Shader", "Base", 0)];
        push_string(&mut r, 1, "m_Name");
        r.push((1, "SerializedShader", "m_ParsedForm", 0));
        push_string(&mut r, 2, "m_Name");
        tree_blob(&r)
    }

    fn material_tree() -> Vec<u8> {
        let mut r = vec![(0, "Material", "Base", 0)];
        push_string(&mut r, 1, "m_Name");
        push_pptr(&mut r, 1, "PPtr<Shader>", "m_Shader");
        tree_blob(&r)
    }

    fn texture2d_tree() -> Vec<u8> {
        let mut r = vec![(0, "Texture2D", "Base", 0)];
        push_string(&mut r, 1, "m_Name");
        r.extend_from_slice(&[
            (1, "int", "m_Width", 0),
            (1, "int", "m_Height", 0),
            (1, "int", "m_TextureFormat", 0),
            (
                1,
                "TypelessData",
                "image data",
                unity_asset_io::typetree::META_FLAG_ALIGN,
            ),
            (2, "int", "size", 0),
            (2, "UInt8", "data", 0),
        ]);
        tree_blob(&r)
    }

    /// A bundle of one Shader (path id 20), one Material (30) referencing it and one Texture2D
    /// (40): the Material is the holder whose reference must survive the strip.
    fn synthetic() -> Bundle {
        let mut shader = Le::default();
        shader.unity_str("");
        shader.unity_str("Custom/Stripped");

        let mut material = Le::default();
        material.unity_str("Mat");
        material.pptr(0, 20);

        let mut texture = Le::default();
        texture.unity_str("Tex");
        texture.i32(1);
        texture.i32(1);
        texture.i32(4); // RGBA32
        texture.i32(4);
        texture.bytes(&[255u8; 4]);

        build_bundle(
            &[
                SynthType {
                    class_id: 48,
                    blob: shader_tree(),
                },
                SynthType {
                    class_id: 21,
                    blob: material_tree(),
                },
                SynthType {
                    class_id: 28,
                    blob: texture2d_tree(),
                },
            ],
            &[
                SynthObj {
                    path_id: 20,
                    type_index: 0,
                    body: shader.0,
                },
                SynthObj {
                    path_id: 30,
                    type_index: 1,
                    body: material.0,
                },
                SynthObj {
                    path_id: 40,
                    type_index: 2,
                    body: texture.0,
                },
            ],
        )
    }

    fn write_options() -> WriteOptions {
        WriteOptions {
            compression: Compression::Lz4,
            reuse_blocks: false,
            ..WriteOptions::default()
        }
    }

    /// Strip the Shader class from a synthetic bundle, write it and read it back.
    fn stripped_bundle() -> Bundle {
        let mut bundle = synthetic();
        let stripped = strip(&mut bundle, &[48]).expect("strip the shader");
        assert_eq!(stripped.len(), 1);
        assert_eq!(stripped[0].class_id, 48);
        assert_eq!(stripped[0].class, "Shader");
        assert_eq!(stripped[0].removed, 1);
        let bytes = bundle.to_bytes(&write_options()).expect("write");
        Bundle::from_bytes(&bytes).expect("read back")
    }

    #[test]
    fn stripping_one_class_removes_it_and_leaves_the_rest_readable() {
        let bundle = stripped_bundle();
        let file = &bundle.files()[0];
        let classes: Vec<i32> = file.objects().iter().map(|o| o.class_id).collect();
        assert!(!classes.contains(&48), "the Shader is gone: {classes:?}");
        assert!(classes.contains(&21), "the Material stays: {classes:?}");
        assert!(classes.contains(&28), "the Texture2D stays: {classes:?}");
        // The header survives the strip unchanged.
        assert_eq!(bundle.header().unity_revision, "2022.3.22f1");
        // The remaining objects still read.
        let material = file
            .objects()
            .iter()
            .find(|o| o.class_id == 21)
            .expect("the Material object");
        let value = file.read_object(material).expect("the Material reads");
        assert_eq!(value.get("m_Name").and_then(Val::as_str), Some("Mat"));
    }

    #[test]
    fn the_reference_to_a_stripped_object_is_left_dangling() {
        let bundle = stripped_bundle();
        let file = &bundle.files()[0];
        let material = file
            .objects()
            .iter()
            .find(|o| o.class_id == 21)
            .expect("the Material object");
        let value = file.read_object(material).expect("the Material reads");
        // The m_Shader PPtr still names path id 20, the Shader that is gone.
        let shader = value.get("m_Shader").expect("m_Shader");
        assert_eq!(shader.get("m_FileID").and_then(Val::as_i64), Some(0));
        assert_eq!(shader.get("m_PathID").and_then(Val::as_i64), Some(20));
    }

    #[test]
    fn stripping_a_class_the_bundle_does_not_hold_fails() {
        let mut bundle = synthetic();
        let err = strip(&mut bundle, &[999_999]).unwrap_err();
        assert!(
            err.to_string().contains("no objects to strip"),
            "unexpected error: {err:#}"
        );
        // Nothing was touched: all three objects are still there.
        assert_eq!(bundle.files()[0].objects().len(), 3);
    }
}
