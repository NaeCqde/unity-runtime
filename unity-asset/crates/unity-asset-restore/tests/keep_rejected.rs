#![cfg(feature = "export")]

//! Tests for `Options::keep_rejected`: exporting otherwise-rejected objects as raw Unity YAML
//! `.asset` files (and keeping unknown-class components inside prefabs) while preserving default
//! (`keep_rejected = false`) behavior.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use unity_asset_io::typetree::META_FLAG_ALIGN;
use unity_asset_io::Bundle;
use unity_asset_package::{Guid, Importer, Package};
use unity_asset_restore::{export, AssetRef, Options, RefMap};
use unity_asset_yaml::Node;

const ALIGN: i32 = META_FLAG_ALIGN;

// ---------------------------------------------------------------------------
// Minimal synthetic UnityFS (v8) + SerializedFile (v22) builder
// ---------------------------------------------------------------------------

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
        (level, "string", name, ALIGN),
        (level + 1, "Array", "Array", ALIGN),
        (level + 2, "int", "size", 0),
        (level + 2, "char", "data", 0),
    ]);
}

fn push_pptr(rows: &mut Vec<TreeRow<'static>>, level: u8, typ: &'static str, name: &'static str) {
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
        if t.class_id == 114 {
            meta.bytes(&[0u8; 16]); // script_id
        }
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

// ---------------------------------------------------------------------------
// Type trees for synthetic objects
// ---------------------------------------------------------------------------

fn game_object_tree() -> Vec<u8> {
    let mut r = vec![
        (0, "GameObject", "Base", 0),
        (1, "vector", "m_Component", 0),
        (2, "Array", "Array", ALIGN),
        (3, "int", "size", 0),
        (3, "ComponentPair", "data", 0),
    ];
    push_pptr(&mut r, 4, "PPtr<Component>", "component");
    push_string(&mut r, 1, "m_Name");
    tree_blob(&r)
}

fn transform_tree() -> Vec<u8> {
    let mut r = vec![(0, "Transform", "Base", 0)];
    push_pptr(&mut r, 1, "PPtr<GameObject>", "m_GameObject");
    r.extend_from_slice(&[
        (1, "vector", "m_Children", 0),
        (2, "Array", "Array", ALIGN),
        (3, "int", "size", 0),
    ]);
    push_pptr(&mut r, 3, "PPtr<Transform>", "data");
    push_pptr(&mut r, 1, "PPtr<Transform>", "m_Father");
    tree_blob(&r)
}

fn simple_component_tree(class_name: &'static str) -> Vec<u8> {
    let mut r = vec![(0, class_name, "Base", 0)];
    push_pptr(&mut r, 1, "PPtr<GameObject>", "m_GameObject");
    r.push((1, "int", "m_Value", 0));
    tree_blob(&r)
}

fn shader_tree() -> Vec<u8> {
    let mut r = vec![(0, "Shader", "Base", 0)];
    push_string(&mut r, 1, "m_Name");
    r.push((1, "SerializedShader", "m_ParsedForm", 0));
    push_string(&mut r, 2, "m_Name");
    tree_blob(&r)
}

fn mono_script_tree() -> Vec<u8> {
    let mut r = vec![(0, "MonoScript", "Base", 0)];
    push_string(&mut r, 1, "m_Name");
    push_string(&mut r, 1, "m_ClassName");
    push_string(&mut r, 1, "m_Namespace");
    push_string(&mut r, 1, "m_AssemblyName");
    tree_blob(&r)
}

fn material_tree() -> Vec<u8> {
    let mut r = vec![(0, "Material", "Base", 0)];
    push_string(&mut r, 1, "m_Name");
    push_pptr(&mut r, 1, "PPtr<Shader>", "m_Shader");
    tree_blob(&r)
}

fn mono_behaviour_tree() -> Vec<u8> {
    let mut r = vec![(0, "MonoBehaviour", "Base", 0)];
    push_pptr(&mut r, 1, "PPtr<GameObject>", "m_GameObject");
    push_pptr(&mut r, 1, "PPtr<MonoScript>", "m_Script");
    push_string(&mut r, 1, "m_Name");
    tree_blob(&r)
}

fn asset_bundle_tree() -> Vec<u8> {
    let mut r = vec![(0, "AssetBundle", "Base", 0)];
    push_string(&mut r, 1, "m_Name");
    r.extend_from_slice(&[
        (1, "vector", "m_PreloadTable", 0),
        (2, "Array", "Array", ALIGN),
        (3, "int", "size", 0),
    ]);
    push_pptr(&mut r, 3, "PPtr<Object>", "data");
    tree_blob(&r)
}

fn texture2d_tree() -> Vec<u8> {
    let mut r = vec![(0, "Texture2D", "Base", 0)];
    push_string(&mut r, 1, "m_Name");
    r.extend_from_slice(&[
        (1, "int", "m_Width", 0),
        (1, "int", "m_Height", 0),
        (1, "int", "m_TextureFormat", 0),
        (1, "TypelessData", "image data", ALIGN),
        (2, "int", "size", 0),
        (2, "UInt8", "data", 0),
    ]);
    tree_blob(&r)
}

fn audio_clip_tree() -> Vec<u8> {
    let mut r = vec![(0, "AudioClip", "Base", 0)];
    push_string(&mut r, 1, "m_Name");
    r.push((1, "StreamedResource", "m_Resource", 0));
    push_string(&mut r, 2, "m_Source");
    r.extend_from_slice(&[(2, "UInt64", "m_Offset", 0), (2, "UInt64", "m_Size", 0)]);
    tree_blob(&r)
}

fn cubemap_tree() -> Vec<u8> {
    let mut r = vec![(0, "Cubemap", "Base", 0)];
    push_string(&mut r, 1, "m_Name");
    r.extend_from_slice(&[
        (1, "int", "m_Width", 0),
        (1, "int", "m_Height", 0),
        (1, "int", "m_TextureFormat", 0),
        (1, "int", "m_MipCount", 0),
        (1, "int", "m_ImageCount", 0),
        (1, "int", "m_ColorSpace", 0),
        (1, "TypelessData", "image data", ALIGN),
        (2, "int", "size", 0),
        (2, "UInt8", "data", 0),
    ]);
    tree_blob(&r)
}

// ---------------------------------------------------------------------------
// YAML reference inspection helpers
// ---------------------------------------------------------------------------

fn is_yaml(pathname: &str) -> bool {
    !matches!(
        pathname.rsplit('.').next().unwrap_or(""),
        "png" | "json" | "ogg" | "wav" | "mp3" | "aac" | "fsb" | "bin"
    )
}

fn collect_refs(n: &Node, out: &mut Vec<(i64, Option<String>, Option<i64>)>) {
    match n {
        Node::Map(m) | Node::Flow(m) => {
            let find = |k: &str| m.iter().find(|(key, _)| key == k).map(|(_, v)| v);
            if let Some(Node::Int(id)) = find("fileID") {
                let guid = find("guid").and_then(|g| match g {
                    Node::Str(t) => Some(t.value().to_owned()),
                    _ => None,
                });
                let ty = find("type").and_then(|t| match t {
                    Node::Int(v) => v.as_i64(),
                    _ => None,
                });
                out.push((id.as_i64().unwrap_or(i64::MAX), guid, ty));
            }
            for (_, v) in m {
                collect_refs(v, out);
            }
        }
        Node::Seq(s) | Node::FlowSeq(s) => s.iter().for_each(|v| collect_refs(v, out)),
        _ => {}
    }
}

fn assert_totals_invariants(report: &unity_asset_restore::report::Report) {
    let (total, in_prefab, as_asset, rejected) = report.totals();
    assert_eq!(total, in_prefab + as_asset + rejected);
    assert_eq!(rejected, report.rejected.len());
    let written: usize = report
        .assets
        .iter()
        .filter(|a| a.class != "Folder")
        .map(|a| a.objects)
        .sum();
    assert_eq!(written, in_prefab + as_asset);
}

fn assert_all_refs_resolve(pkg: &Package, external_guids: &BTreeSet<String>) {
    let mut targets: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    for (g, e) in pkg.entries() {
        if let Some(b) = e.asset_bytes.as_ref().filter(|_| is_yaml(&e.pathname)) {
            let text = std::str::from_utf8(b).expect("utf-8 yaml");
            let doc_ids: BTreeSet<i64> = unity_asset_yaml::parse(text)
                .expect("valid yaml")
                .iter()
                .map(|d| d.file_id)
                .collect();
            targets.insert(g.as_str().to_owned(), doc_ids);
        }
    }
    for (g, e) in pkg.entries() {
        let Some(b) = e.asset_bytes.as_ref().filter(|_| is_yaml(&e.pathname)) else {
            continue;
        };
        let text = std::str::from_utf8(b).expect("utf-8 yaml");
        for doc in unity_asset_yaml::parse(text).expect("valid yaml") {
            let mut found = Vec::new();
            collect_refs(&doc.body, &mut found);
            for (id, guid, ty) in found {
                match guid {
                    None if id == 0 => {}
                    None => {
                        assert!(
                            targets[g.as_str()].contains(&id),
                            "{}: dangling local fileID {id}",
                            e.pathname
                        );
                    }
                    Some(t) => {
                        if external_guids.contains(&t) {
                            assert_eq!(
                                ty,
                                Some(3),
                                "{}: external ref {t} should have type 3",
                                e.pathname
                            );
                            continue;
                        }
                        assert!(
                            pkg.get(&Guid::parse(&t).unwrap()).is_some(),
                            "{}: unknown guid {t}",
                            e.pathname
                        );
                        if let Some(ids) = targets.get(&t) {
                            assert!(
                                ids.contains(&id),
                                "{}: target {t} has no fileID {id}",
                                e.pathname
                            );
                        } else {
                            assert!(
                                matches!(id, 2_800_000 | 8_300_000),
                                "{}: binary target {t} has unexpected fileID {id}",
                                e.pathname
                            );
                        }
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn default_rejects_and_keep_rejected_exports_raw_assets_and_links() {
    let types = vec![
        SynthType {
            class_id: 142,
            blob: asset_bundle_tree(),
        }, // 0
        SynthType {
            class_id: 48,
            blob: shader_tree(),
        }, // 1
        SynthType {
            class_id: 115,
            blob: mono_script_tree(),
        }, // 2
        SynthType {
            class_id: 21,
            blob: material_tree(),
        }, // 3
        SynthType {
            class_id: 114,
            blob: mono_behaviour_tree(),
        }, // 4
        SynthType {
            class_id: 1,
            blob: game_object_tree(),
        }, // 5
        SynthType {
            class_id: 65,
            blob: simple_component_tree("BoxCollider"),
        }, // 6
        SynthType {
            class_id: 28,
            blob: texture2d_tree(),
        }, // 7
        SynthType {
            class_id: 83,
            blob: audio_clip_tree(),
        }, // 8
        SynthType {
            class_id: 89,
            blob: cubemap_tree(),
        }, // 9
    ];

    // 10: AssetBundle referencing unmapped shader (20) and material (40)
    let mut ab = Le::default();
    ab.unity_str("BundleManifest");
    ab.i32(2);
    ab.pptr(0, 20);
    ab.pptr(0, 40);

    // 20: Unmapped Shader
    let mut sh_unmapped = Le::default();
    sh_unmapped.unity_str("");
    sh_unmapped.unity_str("Custom/Unmapped");

    // 21: Mapped Shader
    let mut sh_mapped = Le::default();
    sh_mapped.unity_str("");
    sh_mapped.unity_str("Standard");

    // 30: Unmapped MonoScript
    let mut sc_unmapped = Le::default();
    sc_unmapped.unity_str("UnmappedScript");
    sc_unmapped.unity_str("UnmappedScript");
    sc_unmapped.unity_str("MyNs");
    sc_unmapped.unity_str("Assembly-CSharp.dll");

    // 31: Mapped MonoScript
    let mut sc_mapped = Le::default();
    sc_mapped.unity_str("MappedScript");
    sc_mapped.unity_str("MappedScript");
    sc_mapped.unity_str("MyNs");
    sc_mapped.unity_str("Assembly-CSharp.dll");

    // 40: Material -> unmapped shader (20)
    let mut mat_unmapped = Le::default();
    mat_unmapped.unity_str("MatUnmapped");
    mat_unmapped.pptr(0, 20);

    // 41: Material -> mapped shader (21)
    let mut mat_mapped = Le::default();
    mat_mapped.unity_str("MatMapped");
    mat_mapped.pptr(0, 21);

    // 50: Standalone ScriptableObject (MonoBehaviour with m_GameObject = 0) -> unmapped script (30)
    let mut mb_unmapped = Le::default();
    mb_unmapped.pptr(0, 0);
    mb_unmapped.pptr(0, 30);
    mb_unmapped.unity_str("SOUnmapped");

    // 51: Standalone ScriptableObject -> mapped script (31)
    let mut mb_mapped = Le::default();
    mb_mapped.pptr(0, 0);
    mb_mapped.pptr(0, 31);
    mb_mapped.unity_str("SOMapped");

    // 60: Orphan GameObject (no root Transform) with component BoxCollider (61)
    let mut orphan_go = Le::default();
    orphan_go.i32(1);
    orphan_go.pptr(0, 61);
    orphan_go.unity_str("OrphanGO");

    // 61: Orphan BoxCollider pointing back to orphan GameObject (60)
    let mut orphan_col = Le::default();
    orphan_col.pptr(0, 60);
    orphan_col.i32(7);

    // 70: Failed Texture2D (invalid format 9999)
    let mut bad_tex = Le::default();
    bad_tex.unity_str("BrokenTex");
    bad_tex.i32(4);
    bad_tex.i32(4);
    bad_tex.i32(9999);
    bad_tex.i32(0);

    // 80: Failed AudioClip (m_Resource.m_Size = 0)
    let mut bad_audio = Le::default();
    bad_audio.unity_str("BrokenClip");
    bad_audio.unity_str("CAB-synth.resS");
    bad_audio.i64(0);
    bad_audio.i64(0);

    // 90: Valid 1x1 RGBA32 Cubemap (6 faces = 24 bytes inline)
    let mut valid_cube = Le::default();
    valid_cube.unity_str("SkyCube");
    valid_cube.i32(1); // width
    valid_cube.i32(1); // height
    valid_cube.i32(4); // RGBA32
    valid_cube.i32(1); // mip_count
    valid_cube.i32(6); // image_count
    valid_cube.i32(1); // sRGB
    valid_cube.i32(24);
    valid_cube.bytes(&[255u8; 24]);

    // 91: Failed Cubemap (0x0, no pixel data)
    let mut bad_cube = Le::default();
    bad_cube.unity_str("BrokenCube");
    bad_cube.i32(0);
    bad_cube.i32(0);
    bad_cube.i32(4);
    bad_cube.i32(1);
    bad_cube.i32(6);
    bad_cube.i32(1);
    bad_cube.i32(0);

    let bundle = build_bundle(
        &types,
        &[
            SynthObj {
                path_id: 10,
                type_index: 0,
                body: ab.0,
            },
            SynthObj {
                path_id: 20,
                type_index: 1,
                body: sh_unmapped.0,
            },
            SynthObj {
                path_id: 21,
                type_index: 1,
                body: sh_mapped.0,
            },
            SynthObj {
                path_id: 30,
                type_index: 2,
                body: sc_unmapped.0,
            },
            SynthObj {
                path_id: 31,
                type_index: 2,
                body: sc_mapped.0,
            },
            SynthObj {
                path_id: 40,
                type_index: 3,
                body: mat_unmapped.0,
            },
            SynthObj {
                path_id: 41,
                type_index: 3,
                body: mat_mapped.0,
            },
            SynthObj {
                path_id: 50,
                type_index: 4,
                body: mb_unmapped.0,
            },
            SynthObj {
                path_id: 51,
                type_index: 4,
                body: mb_mapped.0,
            },
            SynthObj {
                path_id: 60,
                type_index: 5,
                body: orphan_go.0,
            },
            SynthObj {
                path_id: 61,
                type_index: 6,
                body: orphan_col.0,
            },
            SynthObj {
                path_id: 70,
                type_index: 7,
                body: bad_tex.0,
            },
            SynthObj {
                path_id: 80,
                type_index: 8,
                body: bad_audio.0,
            },
            SynthObj {
                path_id: 90,
                type_index: 9,
                body: valid_cube.0,
            },
            SynthObj {
                path_id: 91,
                type_index: 9,
                body: bad_cube.0,
            },
        ],
    );

    let mapped_shader_guid = Guid::parse("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    let mapped_script_guid = Guid::parse("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap();

    let mut shaders = RefMap::default();
    shaders.insert_if_absent(
        "Standard",
        AssetRef {
            guid: mapped_shader_guid,
            file_id: 4_800_000,
        },
    );
    let mut scripts = RefMap::default();
    scripts.insert_if_absent(
        "MyNs.MappedScript",
        AssetRef {
            guid: mapped_script_guid,
            file_id: 11_500_000,
        },
    );

    // 1. Default behavior (keep_rejected = false)
    let default_out = export(
        &bundle,
        "synth",
        &Options {
            shaders: shaders.clone(),
            scripts: scripts.clone(),
            keep_rejected: false,
        },
    )
    .expect("default export");

    assert_totals_invariants(&default_out.report);
    let rejected_ids: BTreeSet<i64> = default_out
        .report
        .rejected
        .iter()
        .map(|r| r.path_id)
        .collect();
    assert_eq!(
        rejected_ids,
        BTreeSet::from([10, 20, 21, 30, 31, 60, 61, 70, 80, 90, 91]),
        "default mode should reject unsupported, orphan, cubemap, and failed objects"
    );
    assert_eq!(default_out.report.refs.shader, 1);
    assert_eq!(default_out.report.refs.script, 1);
    assert_eq!(default_out.report.missing_shaders.len(), 1);
    assert_eq!(default_out.report.unresolved_scripts.len(), 1);
    assert_eq!(default_out.report.refs.dropped, 2);

    // 2. keep_rejected = true
    let kept_out = export(
        &bundle,
        "synth",
        &Options {
            shaders,
            scripts,
            keep_rejected: true,
        },
    )
    .expect("keep_rejected export");

    assert_totals_invariants(&kept_out.report);
    assert!(
        kept_out.report.rejected.is_empty(),
        "all readable objects should be kept: {:?}",
        kept_out.report.rejected
    );
    assert!(kept_out.report.missing_shaders.is_empty());
    assert!(kept_out.report.unresolved_scripts.is_empty());
    assert_eq!(kept_out.report.refs.dropped, 0);
    assert_eq!(
        kept_out.report.refs.shader, 1,
        "mapped shader still uses shader map"
    );
    assert_eq!(
        kept_out.report.refs.script, 1,
        "mapped script still uses script map"
    );

    // Roundtrip the package bytes and verify well-formedness.
    let pkg = Package::from_bytes(&kept_out.package.to_bytes().unwrap()).unwrap();
    assert!(pkg.problems().is_empty(), "{:?}", pkg.problems());
    assert!(pkg.skipped().is_empty(), "{:?}", pkg.skipped());

    // Every kept raw asset must be .asset, NativeFormatImporter, note starting with "kept raw:",
    // and valid Unity YAML.
    let kept_raw_assets: Vec<_> = kept_out
        .report
        .assets
        .iter()
        .filter(|a| {
            a.note
                .as_deref()
                .is_some_and(|n| n.starts_with("kept raw:"))
        })
        .collect();
    assert_eq!(kept_raw_assets.len(), 11);
    for info in &kept_raw_assets {
        assert!(info.pathname.ends_with(".asset"), "{}", info.pathname);
        let entry = pkg.get(&info.guid).expect("entry in package");
        assert_eq!(
            entry.meta.importer(),
            Some(Importer::NativeFormat),
            "{}",
            info.pathname
        );
        let bytes = entry.asset_bytes.as_ref().expect("bytes");
        let docs = unity_asset_yaml::parse(std::str::from_utf8(bytes).unwrap())
            .expect("raw asset is valid Unity YAML");
        assert_eq!(docs.len(), 1);
    }

    // Valid Cubemap (90) should have 6 PNG faces + 1 JSON + 1 raw .asset.
    let cube_pngs = kept_out
        .report
        .assets
        .iter()
        .filter(|a| a.class == "Cubemap" && a.pathname.ends_with(".png"))
        .count();
    let cube_jsons = kept_out
        .report
        .assets
        .iter()
        .filter(|a| a.class == "Cubemap" && a.pathname.ends_with(".json"))
        .count();
    let cube_raws = kept_out
        .report
        .assets
        .iter()
        .filter(|a| a.class == "Cubemap" && a.pathname.ends_with(".asset"))
        .count();
    assert_eq!(cube_pngs, 6);
    assert_eq!(cube_jsons, 1);
    assert_eq!(
        cube_raws, 2,
        "both valid (90) and failed (91) cubemaps exported raw"
    );

    // Helper to look up exported entry by pathname suffix.
    let find_entry = |suffix: &str| {
        pkg.entries()
            .find(|(_, e)| e.pathname.ends_with(suffix))
            .unwrap_or_else(|| panic!("missing asset ending with {suffix}"))
    };

    // Mapped shader Material still references mapped_shader_guid with type 3.
    let (_, mat_mapped_e) = find_entry("MatMapped.mat");
    let mat_mapped_docs = unity_asset_yaml::parse(
        std::str::from_utf8(mat_mapped_e.asset_bytes.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    let mut mat_mapped_refs = Vec::new();
    collect_refs(&mat_mapped_docs[0].body, &mut mat_mapped_refs);
    assert_eq!(
        mat_mapped_refs,
        vec![(
            4_800_000,
            Some(mapped_shader_guid.as_str().to_owned()),
            Some(3)
        )]
    );

    // Unmapped shader Material references the kept raw Shader .asset with type 2.
    let (raw_shader_guid, _) = find_entry("/Shader/20.asset");
    let (_, mat_unmapped_e) = find_entry("MatUnmapped.mat");
    let mat_unmapped_docs = unity_asset_yaml::parse(
        std::str::from_utf8(mat_unmapped_e.asset_bytes.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    let mut mat_unmapped_refs = Vec::new();
    collect_refs(&mat_unmapped_docs[0].body, &mut mat_unmapped_refs);
    assert_eq!(
        mat_unmapped_refs,
        vec![(
            4_800_000,
            Some(raw_shader_guid.as_str().to_owned()),
            Some(2)
        )]
    );

    // Mapped script MonoBehaviour still references mapped_script_guid with type 3.
    let (_, mb_mapped_e) = find_entry("SOMapped.asset");
    let mb_mapped_docs = unity_asset_yaml::parse(
        std::str::from_utf8(mb_mapped_e.asset_bytes.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    let mut mb_mapped_refs = Vec::new();
    collect_refs(&mb_mapped_docs[0].body, &mut mb_mapped_refs);
    assert!(mb_mapped_refs.contains(&(
        11_500_000,
        Some(mapped_script_guid.as_str().to_owned()),
        Some(3)
    )));

    // Unmapped script MonoBehaviour references the kept raw MonoScript .asset with type 2.
    let (raw_script_guid, _) = find_entry("/MonoScript/UnmappedScript.asset");
    let (_, mb_unmapped_e) = find_entry("SOUnmapped.asset");
    let mb_unmapped_docs = unity_asset_yaml::parse(
        std::str::from_utf8(mb_unmapped_e.asset_bytes.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    let mut mb_unmapped_refs = Vec::new();
    collect_refs(&mb_unmapped_docs[0].body, &mut mb_unmapped_refs);
    assert!(mb_unmapped_refs.contains(&(
        11_500_000,
        Some(raw_script_guid.as_str().to_owned()),
        Some(2)
    )));

    // Standalone orphan GameObject must NOT prune its m_Component entry, and must link to the
    // orphan BoxCollider's raw .asset.
    let (raw_col_guid, _) = find_entry("/BoxCollider/61.asset");
    let (_, orphan_go_e) = find_entry("/GameObject/OrphanGO.asset");
    let orphan_go_docs = unity_asset_yaml::parse(
        std::str::from_utf8(orphan_go_e.asset_bytes.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    let components = orphan_go_docs[0]
        .body
        .get("m_Component")
        .expect("m_Component");
    let mut comp_refs = Vec::new();
    collect_refs(components, &mut comp_refs);
    assert_eq!(
        comp_refs,
        vec![(6_500_000, Some(raw_col_guid.as_str().to_owned()), Some(2))],
        "orphan GameObject should keep and link m_Component instead of pruning it"
    );

    // Every reference in the entire package must resolve cleanly.
    let externals = BTreeSet::from([
        mapped_shader_guid.as_str().to_owned(),
        mapped_script_guid.as_str().to_owned(),
    ]);
    assert_all_refs_resolve(&pkg, &externals);
}

#[test]
fn prefab_unknown_class_component_kept_when_enabled() {
    let types = vec![
        SynthType {
            class_id: 1,
            blob: game_object_tree(),
        }, // 0
        SynthType {
            class_id: 4,
            blob: transform_tree(),
        }, // 1
        SynthType {
            class_id: 999_999,
            blob: simple_component_tree("MysteryComponent"),
        }, // 2
    ];

    let mut go = Le::default();
    go.i32(2); // 2 components: Transform (100) + Mystery (102)
    go.pptr(0, 100);
    go.pptr(0, 102);
    go.unity_str("Root");

    let mut tr = Le::default();
    tr.pptr(0, 101); // m_GameObject
    tr.i32(0); // m_Children
    tr.pptr(0, 0); // m_Father = null (root)

    let mut mystery = Le::default();
    mystery.pptr(0, 101);
    mystery.i32(42);

    let bundle = build_bundle(
        &types,
        &[
            SynthObj {
                path_id: 100,
                type_index: 1,
                body: tr.0,
            },
            SynthObj {
                path_id: 101,
                type_index: 0,
                body: go.0,
            },
            SynthObj {
                path_id: 102,
                type_index: 2,
                body: mystery.0,
            },
        ],
    );

    // Default: unknown component rejected & pruned from GameObject.m_Component.
    let off = export(&bundle, "prefab_test", &Options::default()).expect("default");
    assert_totals_invariants(&off.report);
    assert_eq!(off.report.rejected.len(), 1);
    assert_eq!(off.report.rejected[0].class_id, 999_999);
    assert_eq!(off.report.refs.dropped, 1);

    let (_, prefab_off) = off
        .package
        .entries()
        .find(|(_, e)| e.pathname.ends_with(".prefab"))
        .unwrap();
    let docs_off = unity_asset_yaml::parse(
        std::str::from_utf8(prefab_off.asset_bytes.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(docs_off.len(), 2);

    // keep_rejected: unknown component stays inside the prefab & m_Component is not pruned.
    let on = export(
        &bundle,
        "prefab_test",
        &Options {
            keep_rejected: true,
            ..Options::default()
        },
    )
    .expect("keep_rejected");
    assert_totals_invariants(&on.report);
    assert!(on.report.rejected.is_empty());
    assert_eq!(on.report.refs.dropped, 0);

    let (_, prefab_on) = on
        .package
        .entries()
        .find(|(_, e)| e.pathname.ends_with(".prefab"))
        .unwrap();
    let docs_on = unity_asset_yaml::parse(
        std::str::from_utf8(prefab_on.asset_bytes.as_ref().unwrap()).unwrap(),
    )
    .unwrap();
    assert_eq!(docs_on.len(), 3);
    assert!(docs_on
        .iter()
        .any(|d| d.class_id == 999_999 && d.file_id == 102));

    let go_doc = docs_on.iter().find(|d| d.class_id == 1).unwrap();
    let mut comp_refs = Vec::new();
    collect_refs(go_doc.body.get("m_Component").unwrap(), &mut comp_refs);
    assert_eq!(
        comp_refs,
        vec![(100, None, None), (102, None, None)],
        "both Transform and unknown-class component should remain in m_Component"
    );
    assert_all_refs_resolve(&on.package, &BTreeSet::new());
}

#[test]
fn unreadable_objects_stay_rejected_even_with_keep_rejected() {
    let types = vec![
        SynthType {
            class_id: 142,
            blob: asset_bundle_tree(),
        }, // 0
        SynthType {
            class_id: 1,
            blob: game_object_tree(),
        }, // 1
        SynthType {
            class_id: 4,
            blob: transform_tree(),
        }, // 2
        SynthType {
            class_id: 999_998,
            blob: simple_component_tree("BrokenMystery"),
        }, // 3
    ];

    let mut go = Le::default();
    go.i32(2);
    go.pptr(0, 200);
    go.pptr(0, 202);
    go.unity_str("Root");

    let mut tr = Le::default();
    tr.pptr(0, 201);
    tr.i32(0);
    tr.pptr(0, 0);

    let bundle = build_bundle(
        &types,
        &[
            // Truncated AssetBundle (declares string length 100, only 4 bytes present).
            SynthObj {
                path_id: 10,
                type_index: 0,
                body: 100i32.to_le_bytes().to_vec(),
            },
            SynthObj {
                path_id: 200,
                type_index: 2,
                body: tr.0,
            },
            SynthObj {
                path_id: 201,
                type_index: 1,
                body: go.0,
            },
            // Truncated unknown-class component (only 2 bytes, cannot read PPtr + int).
            SynthObj {
                path_id: 202,
                type_index: 3,
                body: vec![1, 2],
            },
        ],
    );

    let out = export(
        &bundle,
        "broken",
        &Options {
            keep_rejected: true,
            ..Options::default()
        },
    )
    .expect("export");
    assert_totals_invariants(&out.report);
    assert_eq!(out.report.rejected.len(), 2);
    for r in &out.report.rejected {
        assert!(
            r.reason.contains("unreadable as raw YAML"),
            "unexpected reason: {}",
            r.reason
        );
    }
    assert_all_refs_resolve(&out.package, &BTreeSet::new());
}

#[test]
fn real_fixture_bundle_keep_rejected_exports_all_readable_objects() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../unity-asset-retarget/tests/data/lz4/2022.bundle");
    if !path.is_file() {
        eprintln!("skipping: {} is missing", path.display());
        return;
    }
    let bundle = Bundle::open(&path).expect("open 2022 fixture");
    let default_out = export(&bundle, "fixture2022", &Options::default()).expect("default");
    let kept_out = export(
        &bundle,
        "fixture2022",
        &Options {
            keep_rejected: true,
            ..Options::default()
        },
    )
    .expect("keep_rejected");

    assert_totals_invariants(&default_out.report);
    assert_totals_invariants(&kept_out.report);
    assert!(
        !default_out.report.rejected.is_empty(),
        "fixture should have at least one rejected object by default (e.g. AssetBundle)"
    );
    assert!(
        kept_out.report.rejected.is_empty(),
        "keep_rejected should keep all readable objects in 2022.bundle: {:?}",
        kept_out.report.rejected
    );

    let pkg = Package::from_bytes(&kept_out.package.to_bytes().unwrap()).unwrap();
    assert!(pkg.problems().is_empty(), "{:?}", pkg.problems());
    assert!(pkg.skipped().is_empty(), "{:?}", pkg.skipped());
    assert_all_refs_resolve(&pkg, &BTreeSet::new());
}
