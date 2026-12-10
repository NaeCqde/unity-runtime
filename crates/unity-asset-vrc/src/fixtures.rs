//! Synthetic bundles for the tests: a `VRCExpressionsMenu`/`VRCAvatarDescriptor` scene assembled
//! as object bodies, wrapped in a UnityFS container and read back with
//! [`Bundle::from_bytes`] — the readers only ever see a bundle that `unity-asset-io` parsed.

use unity_asset_io::Bundle;

/// The `VRCExpressionsMenu` `MonoScript` of the fixture bundles.
pub const MENU_SCRIPT: i64 = 8268836203660554979;
/// The `VRCAvatarDescriptor` `MonoScript` of the fixture bundles.
pub const AVATAR_SCRIPT: i64 = -1553566539822497163;

const CLASS_MONO_BEHAVIOUR: i32 = 114;
const CLASS_MONO_SCRIPT: i32 = 115;
const NODE_FLAG_SERIALIZED: u32 = 4;

/// One control of a fixture menu, with a label that can be built at run time.
#[derive(Clone, Debug)]
pub struct Ctl {
    pub name: String,
    pub kind: i32,
    pub parameter: String,
    pub sub_menu: i64,
}

/// A `SubMenu` control (the type that links to another menu).
pub fn sub(name: &str, sub_menu: i64) -> Ctl {
    Ctl {
        name: name.to_string(),
        kind: 103,
        parameter: String::new(),
        sub_menu,
    }
}

/// A toggle control on a `bool`/`int` parameter.
pub fn toggle(name: &str, parameter: &str) -> Ctl {
    Ctl {
        name: name.to_string(),
        kind: 102,
        parameter: parameter.to_string(),
        sub_menu: 0,
    }
}

/// A button control.
pub fn button(name: &str, parameter: &str) -> Ctl {
    Ctl {
        name: name.to_string(),
        kind: 101,
        parameter: parameter.to_string(),
        sub_menu: 0,
    }
}

fn astr(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn pptr(out: &mut Vec<u8>, path_id: i64) {
    out.extend_from_slice(&0i32.to_le_bytes()); // m_FileID
    out.extend_from_slice(&path_id.to_le_bytes()); // m_PathID
}

/// A `VRCExpressionsMenu` body: the fields the menu reader walks, nothing after them.
pub fn menu_body_of(script: i64, name: &str, controls: &[Ctl]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0u8; 12]); // m_GameObject
    body.push(1); // m_Enabled
    body.extend_from_slice(&[0u8; 3]); // alignment before the pointer
    pptr(&mut body, script);
    astr(&mut body, name);
    pptr(&mut body, 0); // Parameters
    body.extend_from_slice(&(controls.len() as i32).to_le_bytes());
    for control in controls {
        astr(&mut body, &control.name);
        pptr(&mut body, 0); // icon
        body.extend_from_slice(&control.kind.to_le_bytes());
        astr(&mut body, &control.parameter);
        body.extend_from_slice(&1.0f32.to_le_bytes()); // value
        body.extend_from_slice(&1i32.to_le_bytes()); // style
        pptr(&mut body, control.sub_menu);
        body.extend_from_slice(&0i32.to_le_bytes()); // subParameters
        body.extend_from_slice(&0i32.to_le_bytes()); // labels
    }
    body
}

/// A menu body from `(name, type, parameter, sub menu)` tuples.
pub fn menu_body(script: i64, name: &str, controls: &[(&str, i32, &str, i64)]) -> Vec<u8> {
    let controls: Vec<Ctl> = controls
        .iter()
        .map(|&(name, kind, parameter, sub_menu)| Ctl {
            name: name.to_string(),
            kind,
            parameter: parameter.to_string(),
            sub_menu,
        })
        .collect();
    menu_body_of(script, name, &controls)
}

/// A `VRCAvatarDescriptor` body: `expressionsMenu` and whatever follows it, which nothing reads.
pub fn descriptor_body(script: i64, root: i64) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&[0u8; 12]); // m_GameObject
    body.push(1); // m_Enabled
    body.extend_from_slice(&[0u8; 3]); // alignment before the pointer
    pptr(&mut body, script);
    astr(&mut body, "Avatar");
    pptr(&mut body, root); // expressionsMenu
    body.extend_from_slice(&[0u8; 16]); // the rest of the descriptor
    body
}

/// A `MonoScript` body: the class name is the last string the reader needs.
pub fn mono_script(name: &str, class: &str) -> Vec<u8> {
    let mut body = Vec::new();
    astr(&mut body, name);
    body.extend_from_slice(&0i32.to_le_bytes()); // m_ExecutionOrder
    body.extend_from_slice(&[0u8; 16]); // m_PropertiesHash
    astr(&mut body, class);
    astr(&mut body, "VRC.SDK3.Avatars.Components");
    astr(&mut body, "VRCSDK3A");
    body
}

/// A little-endian writer for the SerializedFile metadata.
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

    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }

    fn align(&mut self, n: usize) {
        while !self.0.len().is_multiple_of(n) {
            self.0.push(0);
        }
    }
}

/// A one-node type tree: the readers here only ever look at object bodies, not at the tree.
fn tree_blob(typ: &str, name: &str) -> Vec<u8> {
    let mut strings = Vec::new();
    let typ_off = strings.len() as u32;
    strings.extend_from_slice(typ.as_bytes());
    strings.push(0);
    let name_off = strings.len() as u32;
    strings.extend_from_slice(name.as_bytes());
    strings.push(0);

    let mut node = Vec::new();
    node.extend_from_slice(&1u16.to_le_bytes()); // m_Version
    node.push(0); // m_Level
    node.push(0); // m_TypeFlags
    node.extend_from_slice(&typ_off.to_le_bytes());
    node.extend_from_slice(&name_off.to_le_bytes());
    node.extend_from_slice(&(-1i32).to_le_bytes()); // m_ByteSize
    node.extend_from_slice(&0i32.to_le_bytes()); // m_Index
    node.extend_from_slice(&0i32.to_le_bytes()); // m_MetaFlag
    node.extend_from_slice(&0u64.to_le_bytes()); // m_RefTypeHash

    let mut out = Vec::new();
    out.extend_from_slice(&1i32.to_le_bytes()); // node count
    out.extend_from_slice(&(strings.len() as i32).to_le_bytes());
    out.extend_from_slice(&node);
    out.extend_from_slice(&strings);
    out
}

/// The container bytes: a SerializedFile (version 22) holding `objects`, wrapped in a UnityFS v8
/// bundle with one uncompressed block and one node.
fn container(objects: &[(i64, i32, Vec<u8>)]) -> Vec<u8> {
    let types = [
        (CLASS_MONO_SCRIPT, tree_blob("MonoScript", "Base")),
        (CLASS_MONO_BEHAVIOUR, tree_blob("MonoBehaviour", "Base")),
    ];

    // The data section: each object's body, 8-byte aligned.
    let mut data = Vec::new();
    let mut extents = Vec::with_capacity(objects.len());
    for (_, _, body) in objects {
        while !data.len().is_multiple_of(8) {
            data.push(0);
        }
        extents.push((data.len() as i64, body.len() as u32));
        data.extend_from_slice(body);
    }

    let mut meta = Le::default();
    meta.cstr("2022.3.22f1");
    meta.i32(19); // StandaloneWindows64
    meta.u8(1); // enable_type_tree
    meta.i32(types.len() as i32);
    for (class_id, blob) in &types {
        meta.i32(*class_id);
        meta.u8(0); // is_stripped
        meta.i16(-1); // script_type_index
        if *class_id == CLASS_MONO_BEHAVIOUR {
            meta.bytes(&[0u8; 16]); // script_id
        }
        meta.bytes(&[0u8; 16]); // old_type_hash
        meta.bytes(blob);
        meta.i32(0); // type_dependencies
    }
    meta.i32(objects.len() as i32);
    for ((path_id, class_id, _), (byte_start, byte_size)) in objects.iter().zip(&extents) {
        let type_id = types
            .iter()
            .position(|(id, _)| id == class_id)
            .unwrap_or_else(|| panic!("no type for class {class_id}")) as i32;
        meta.align(4);
        meta.i64(*path_id);
        meta.i64(*byte_start);
        meta.u32(*byte_size);
        meta.i32(type_id);
    }
    meta.i32(0); // scripts
    meta.i32(0); // externals
    meta.i32(0); // ref_types
    meta.cstr(""); // user_information

    let metadata_size = meta.0.len() as u32;
    let mut sf = Vec::new();
    sf.extend_from_slice(&0u32.to_be_bytes()); // metadata size (32-bit copy)
    sf.extend_from_slice(&0u32.to_be_bytes()); // file size (32-bit copy)
    sf.extend_from_slice(&22i32.to_be_bytes()); // version
    sf.extend_from_slice(&0u32.to_be_bytes()); // data offset (32-bit copy)
    sf.push(0); // little endian
    sf.extend_from_slice(&[0u8; 3]);
    sf.extend_from_slice(&metadata_size.to_be_bytes());
    let file_size_at = sf.len();
    sf.extend_from_slice(&0i64.to_be_bytes()); // file_size (patched)
    let data_offset_at = sf.len();
    sf.extend_from_slice(&0i64.to_be_bytes()); // data_offset (patched)
    sf.extend_from_slice(&[0u8; 8]);
    assert_eq!(sf.len(), 48, "the version 22 header is 48 bytes");
    sf.extend_from_slice(&meta.0);
    while !sf.len().is_multiple_of(16) {
        sf.push(0);
    }
    let data_offset = sf.len() as i64;
    sf.extend_from_slice(&data);
    let file_size = sf.len() as i64;
    sf[file_size_at..file_size_at + 8].copy_from_slice(&file_size.to_be_bytes());
    sf[data_offset_at..data_offset_at + 8].copy_from_slice(&data_offset.to_be_bytes());

    // The UnityFS v8 wrapper: one uncompressed block, one SerializedFile node.
    let mut info = Vec::new();
    info.extend_from_slice(&[0u8; 16]); // stream hash
    info.extend_from_slice(&1i32.to_be_bytes()); // block count
    info.extend_from_slice(&(sf.len() as u32).to_be_bytes()); // uncompressed size
    info.extend_from_slice(&(sf.len() as u32).to_be_bytes()); // compressed size
    info.extend_from_slice(&0u16.to_be_bytes()); // uncompressed
    info.extend_from_slice(&1i32.to_be_bytes()); // node count
    info.extend_from_slice(&0i64.to_be_bytes()); // offset
    info.extend_from_slice(&(sf.len() as i64).to_be_bytes()); // size
    info.extend_from_slice(&NODE_FLAG_SERIALIZED.to_be_bytes());
    info.extend_from_slice(b"CAB-synth\0");

    let mut out = Vec::new();
    out.extend_from_slice(b"UnityFS\0");
    out.extend_from_slice(&8u32.to_be_bytes());
    out.extend_from_slice(b"5.x.x\0");
    out.extend_from_slice(b"2022.3.22f1\0");
    let size_at = out.len();
    out.extend_from_slice(&0i64.to_be_bytes()); // total size (patched)
    out.extend_from_slice(&(info.len() as u32).to_be_bytes());
    out.extend_from_slice(&(info.len() as u32).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // flags
    while !out.len().is_multiple_of(16) {
        out.push(0);
    }
    out.extend_from_slice(&info);
    out.extend_from_slice(&sf);
    let total = out.len() as i64;
    out[size_at..size_at + 8].copy_from_slice(&total.to_be_bytes());
    out
}

/// A bundle holding `objects`, given as `(path id, class id, body)`.
pub fn bundle(objects: &[(i64, i32, Vec<u8>)]) -> Bundle {
    Bundle::from_bytes(&container(objects)).expect("parse the synthetic bundle")
}
