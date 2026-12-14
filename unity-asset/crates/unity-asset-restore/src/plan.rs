//! Decides the asset set: which bundle objects become which package asset, with GUIDs,
//! pathnames and the table every `PPtr` is rewritten with.

use crate::names::{derive_guid, PathAllocator};
use crate::prefab::{self, GAME_OBJECT, RECT_TRANSFORM, TRANSFORM};
use crate::report::Rejected;
use crate::{audio, cubemap, texture};
use std::collections::{BTreeMap, BTreeSet};
use unity_asset_io::class_ids::class_name;
use unity_asset_io::Val;
use unity_asset_model::{Object, Resolver};
use unity_asset_package::{Guid, Meta, TextureImport};

/// `AudioClip`: written as the audio file it streams.
const AUDIO_CLIP: i32 = 83;
/// `Cubemap`: its six faces are written as PNGs.
const CUBEMAP: i32 = 89;

/// What an asset holds.
pub enum Kind {
    /// A `.prefab`: many documents, ids are the bundle path ids.
    Prefab,
    /// A single-object YAML asset whose main object has this local file id.
    Native {
        /// `mainObjectFileID` of the meta and `&id` of the document.
        main_id: i64,
    },
    /// A `.png` with its importer settings.
    Texture {
        /// The PNG file.
        png: Vec<u8>,
        /// The importer settings.
        import: Box<TextureImport>,
    },
    /// A file written as it is (an audio clip, a cubemap face, a note) with its own meta.
    Bytes {
        /// The file contents.
        bytes: Vec<u8>,
        /// Its `asset.meta`.
        meta: Box<Meta>,
    },
}

/// One planned asset.
pub struct Item {
    /// What it holds.
    pub kind: Kind,
    /// Display class (`Prefab`, `Material`, ...), also the pathname folder.
    pub class: String,
    /// Class id of the main object (`1` for prefabs).
    pub class_id: i32,
    /// File extension without the dot.
    pub ext: &'static str,
    /// GUID.
    pub guid: Guid,
    /// `Assets/...` pathname.
    pub pathname: String,
    /// Bundle objects stored in it, in document order.
    pub members: Vec<(usize, i64)>,
    /// Remark about reduced fidelity.
    pub note: Option<String>,
}

/// Where a bundle object ended up.
#[derive(Clone, Copy, Debug)]
pub struct Owner {
    /// Index into [`Plan::items`].
    pub item: usize,
    /// Local file id inside the asset.
    pub local_id: i64,
    /// `type:` of a reference from outside: 2 asset, 3 imported file.
    pub kind: i64,
}

/// The whole plan.
#[derive(Default)]
pub struct Plan {
    /// Assets in a stable order: prefabs first, then the rest in object-table order.
    pub items: Vec<Item>,
    /// `(file, path id)` → owner.
    pub owner: BTreeMap<(usize, i64), Owner>,
    /// Objects that are not exported.
    pub rejected: BTreeMap<(usize, i64), Rejected>,
    /// Folder pathnames to create, sorted.
    pub folders: BTreeSet<String>,
}

struct Native {
    ext: &'static str,
    main_id: i64,
    note: Option<&'static str>,
}

const RUNTIME: &str = "bundle (runtime) form: Unity's editor-only fields are absent";

/// Local file id of an `AudioClip` inside its `.ogg`/`.wav` file.
const AUDIO_FILE_ID: i64 = 8_300_000;
/// Local file id of a `RenderTexture` inside its `.renderTexture` file.
const RENDER_TEXTURE_FILE_ID: i64 = 8_400_000;
/// Note of a cubemap face: the asset Unity has to build by hand.
const CUBEMAP_FACE: &str = "one face of a Cubemap (Unity cannot import a Cubemap from PNGs)";

fn native(class_id: i32) -> Option<Native> {
    let (ext, main_id, note) = match class_id {
        21 => ("mat", 2_100_000, None),
        43 => ("asset", 4_300_000, None),
        74 => (
            "anim",
            7_400_000,
            Some(
                "clip data is in the streamed runtime form (m_Clip); editor curve lists are empty",
            ),
        ),
        84 => ("renderTexture", RENDER_TEXTURE_FILE_ID, None),
        90 => ("asset", 9_000_000, None),
        91 => ("controller", 9_100_000, Some(RUNTIME)),
        319 => ("mask", 31_900_000, None),
        _ => return None,
    };
    Some(Native { ext, main_id, note })
}

fn skip_reason(class_id: i32) -> Option<&'static str> {
    Some(match class_id {
        48 => "compiled shader: not representable as .shader; referenced through --shader-map",
        115 => "MonoScript: scripts are referenced through --script-map, not exported",
        142 => "AssetBundle manifest: no Unity asset counterpart",
        _ => return None,
    })
}

fn raw_main_id(class_id: i32, path_id: i64) -> i64 {
    if class_id > 0 {
        i64::from(class_id) * 100_000
    } else if path_id != 0 {
        path_id
    } else {
        100_000
    }
}

struct BuildCtx<'a> {
    base: &'a str,
    bundle_name: &'a str,
    keep_rejected: bool,
}

impl Plan {
    fn reject(&mut self, o: &Object<'_>, reason: impl Into<String>) {
        self.rejected.insert(
            (o.file_index, o.path_id()),
            Rejected {
                class_id: o.class_id(),
                class: o.class_name(),
                path_id: o.path_id(),
                name: o.name().unwrap_or_default(),
                reason: reason.into(),
            },
        );
    }

    fn add_raw(
        &mut self,
        o: &Object<'_>,
        names: &mut PathAllocator,
        base: &str,
        bundle_name: &str,
        why: String,
    ) {
        if let Err(e) = o.read() {
            self.reject(o, format!("{why} (and unreadable as raw YAML: {e:#})"));
            return;
        }
        let id = o.path_id();
        let class_id = o.class_id();
        let class = o.class_name();
        let name = o.name().unwrap_or_default();
        let main_id = raw_main_id(class_id, id);
        let guid = derive_guid(bundle_name, &class, &id.to_string());
        let folder = format!("{base}/{}", crate::names::sanitize(&class));
        let item = Item {
            kind: Kind::Native { main_id },
            class,
            class_id,
            ext: "asset",
            guid,
            pathname: names.alloc(&folder, &name, id, "asset"),
            members: vec![(o.file_index, id)],
            note: Some(format!("kept raw: {why}")),
        };
        self.push(item, &[(o.file_index, id, main_id)], 2);
    }

    /// Plan the export of every object of the bundle.
    pub fn build(resolver: &Resolver<'_>, bundle_name: &str) -> Plan {
        Self::build_with_options(resolver, bundle_name, false)
    }

    /// Plan the export of every object of the bundle, optionally exporting otherwise-rejected
    /// readable objects as raw Unity YAML `.asset` files.
    pub fn build_with_options(
        resolver: &Resolver<'_>,
        bundle_name: &str,
        keep_rejected: bool,
    ) -> Plan {
        let mut plan = Plan::default();
        let mut names = PathAllocator::default();
        let base = format!("Assets/{}", crate::names::sanitize(bundle_name));
        let ctx = BuildCtx {
            base: &base,
            bundle_name,
            keep_rejected,
        };
        let mut seen = BTreeSet::new();
        // 1. prefabs from the roots
        for (fi, file) in resolver.bundle().files().iter().enumerate() {
            for e in file.objects() {
                let Some(root) = resolver.find(fi, e.path_id) else {
                    continue;
                };
                if prefab::is_root(&root) {
                    plan.add_prefab(resolver, root, &mut seen, &mut names, &ctx);
                }
            }
        }
        // 2. everything else in table order
        for (fi, file) in resolver.bundle().files().iter().enumerate() {
            for e in file.objects() {
                let Some(o) = resolver.find(fi, e.path_id) else {
                    continue;
                };
                if plan.owner.contains_key(&(fi, e.path_id))
                    || plan.rejected.contains_key(&(fi, e.path_id))
                {
                    continue;
                }
                plan.add_other(resolver, &o, &mut names, &ctx);
            }
        }
        plan.folders.extend(
            plan.items
                .iter()
                .filter_map(|i| i.pathname.rsplit_once('/').map(|p| p.0.to_owned())),
        );
        plan.folders.insert(base);
        plan
    }

    fn push(&mut self, item: Item, ids: &[(usize, i64, i64)], kind: i64) {
        let n = self.items.len();
        for &(f, p, local_id) in ids {
            self.owner.insert(
                (f, p),
                Owner {
                    item: n,
                    local_id,
                    kind,
                },
            );
        }
        self.items.push(item);
    }

    fn add_prefab(
        &mut self,
        resolver: &Resolver<'_>,
        root: Object<'_>,
        seen: &mut BTreeSet<(usize, i64)>,
        names: &mut PathAllocator,
        ctx: &BuildCtx<'_>,
    ) {
        if seen.contains(&(root.file_index, root.path_id())) {
            return;
        }
        let m = match prefab::collect(resolver, root, seen) {
            Ok(m) => m,
            Err(e) => {
                let why = format!("prefab root unreadable: {e:#}");
                if ctx.keep_rejected {
                    self.add_raw(&root, names, ctx.base, ctx.bundle_name, why);
                } else {
                    self.reject(&root, why);
                }
                return;
            }
        };
        let (mut readable, broken): (Vec<_>, Vec<_>) =
            m.objects.iter().partition(|o| o.read().is_ok());
        for o in broken {
            self.reject(o, "object does not parse with its type tree");
        }
        for (o, why) in &m.skipped {
            if ctx.keep_rejected {
                match o.read() {
                    Ok(_) => readable.push(o),
                    Err(e) => {
                        self.reject(o, format!("{why} (and unreadable as raw YAML: {e:#})"));
                    }
                }
            } else {
                self.reject(o, why.clone());
            }
        }
        let members: Vec<(usize, i64)> = readable
            .iter()
            .map(|o| (o.file_index, o.path_id()))
            .collect();
        let ids: Vec<(usize, i64, i64)> = members.iter().map(|&(f, p)| (f, p, p)).collect();
        let item = Item {
            kind: Kind::Prefab,
            class: "Prefab".into(),
            class_id: GAME_OBJECT,
            ext: "prefab",
            guid: derive_guid(ctx.bundle_name, "Prefab", &root.path_id().to_string()),
            pathname: names.alloc(
                &format!("{}/Prefab", ctx.base),
                &m.name,
                root.path_id(),
                "prefab",
            ),
            members,
            note: None,
        };
        self.push(item, &ids, 2);
    }

    fn add_other(
        &mut self,
        resolver: &Resolver<'_>,
        o: &Object<'_>,
        names: &mut PathAllocator,
        ctx: &BuildCtx<'_>,
    ) {
        if o.class_id() == CUBEMAP {
            return self.add_cubemap(resolver, o, names, ctx);
        }
        let id = o.path_id();
        let class = o.class_name();
        let guid = derive_guid(ctx.bundle_name, &class, &id.to_string());
        let (kind, ext, class_id, note, local, ty) = if o.class_id() == 28 {
            match texture::build(resolver, o) {
                Ok(t) => (
                    Kind::Texture {
                        png: t.png,
                        import: Box::new(t.import),
                    },
                    "png",
                    28,
                    None,
                    2_800_000,
                    3,
                ),
                Err(e) => {
                    let why = format!("texture not exported: {e:#}");
                    if ctx.keep_rejected {
                        return self.add_raw(o, names, ctx.base, ctx.bundle_name, why);
                    }
                    return self.reject(o, why);
                }
            }
        } else if o.class_id() == AUDIO_CLIP {
            match audio::build(resolver, o) {
                Ok(c) => (
                    Kind::Bytes {
                        bytes: c.bytes,
                        meta: Box::new(audio::meta(&guid, &c.info)),
                    },
                    c.ext,
                    AUDIO_CLIP,
                    c.note.map(str::to_owned),
                    AUDIO_FILE_ID,
                    3,
                ),
                Err(e) => {
                    let why = format!("audio not extracted: {e:#}");
                    if ctx.keep_rejected {
                        return self.add_raw(o, names, ctx.base, ctx.bundle_name, why);
                    }
                    return self.reject(o, why);
                }
            }
        } else if let Some(n) = native(o.class_id()) {
            (
                Kind::Native { main_id: n.main_id },
                n.ext,
                o.class_id(),
                n.note.map(str::to_owned),
                n.main_id,
                2,
            )
        } else if o.class_id() == 114 && self.is_standalone_script(o) {
            (
                Kind::Native {
                    main_id: 11_400_000,
                },
                "asset",
                114,
                None,
                11_400_000,
                2,
            )
        } else {
            let why = match skip_reason(o.class_id()) {
                Some(w) => w.to_owned(),
                None if class_name(o.class_id()).is_none() => {
                    format!("unknown class id {}", o.class_id())
                }
                None if matches!(o.class_id(), GAME_OBJECT | TRANSFORM | RECT_TRANSFORM) => {
                    "not reachable from a root Transform".to_owned()
                }
                None => "component outside any exported prefab".to_owned(),
            };
            if ctx.keep_rejected {
                return self.add_raw(o, names, ctx.base, ctx.bundle_name, why);
            }
            return self.reject(o, why);
        };
        let name = o.name().unwrap_or_default();
        // `class` comes from the bundle's type tree, so it is attacker-controlled: keep it
        // out of the pathname except as a single sanitised segment.
        let folder = format!("{}/{}", ctx.base, crate::names::sanitize(&class));
        let item = Item {
            kind,
            class: class.clone(),
            class_id,
            ext,
            guid,
            pathname: names.alloc(&folder, &name, id, ext),
            members: vec![(o.file_index, id)],
            note,
        };
        self.push(item, &[(o.file_index, id, local)], ty);
    }

    /// A `Cubemap` cannot be written as one asset: its six faces become PNGs (with a
    /// `TextureImporter` meta) and a `.json` beside them, and the cubemap itself is
    /// reported as rejected (or kept as a raw `.asset` when `keep_rejected` is enabled).
    fn add_cubemap(
        &mut self,
        resolver: &Resolver<'_>,
        o: &Object<'_>,
        names: &mut PathAllocator,
        ctx: &BuildCtx<'_>,
    ) {
        let id = o.path_id();
        let name = o.name().unwrap_or_default();
        let dir = format!("{}/Cubemap", ctx.base);
        let faces = match cubemap::build(resolver, o) {
            Ok(f) => f,
            Err(e) => {
                let why = format!("cubemap faces not written: {e:#}");
                if ctx.keep_rejected {
                    return self.add_raw(o, names, ctx.base, ctx.bundle_name, why);
                }
                return self.reject(o, why);
            }
        };
        let import = TextureImport {
            srgb: faces.srgb,
            mip_maps: false,
            ..TextureImport::default()
        };
        let mut files = Vec::with_capacity(faces.pngs.len());
        for (i, png) in faces.pngs.iter().enumerate() {
            let face = cubemap::FACES[i];
            let guid = derive_guid(ctx.bundle_name, "Cubemap", &format!("{id}/{face}"));
            let pathname = names.alloc(&dir, &format!("{name}_{face}"), id, "png");
            self.push(
                Item {
                    kind: Kind::Bytes {
                        bytes: png.clone(),
                        meta: Box::new(Meta::texture(&guid, &import)),
                    },
                    class: "Cubemap".into(),
                    class_id: CUBEMAP,
                    ext: "png",
                    guid,
                    pathname: pathname.clone(),
                    members: Vec::new(),
                    note: Some(CUBEMAP_FACE.to_owned()),
                },
                &[],
                3,
            );
            files.push(pathname);
        }
        let json = cubemap::describe(o, &faces, &files);
        let guid = derive_guid(ctx.bundle_name, "Cubemap", &format!("{id}/faces.json"));
        let pathname = names.alloc(&dir, &name, id, "json");
        self.push(
            Item {
                kind: Kind::Bytes {
                    bytes: json.into_bytes(),
                    meta: Box::new(cubemap::json_meta(&guid)),
                },
                class: "Cubemap".into(),
                class_id: CUBEMAP,
                ext: "json",
                guid,
                pathname: pathname.clone(),
                members: Vec::new(),
                note: Some("face order and size of a Cubemap".to_owned()),
            },
            &[],
            3,
        );
        let reason = format!(
            "Cubemap: 6 faces written as PNG in {dir}/, described by {pathname}; Unity cannot import a Cubemap from images, so the Cubemap asset has to be created again in Unity"
        );
        if ctx.keep_rejected {
            self.add_raw(o, names, ctx.base, ctx.bundle_name, reason);
        } else {
            self.reject(o, reason);
        }
    }

    /// A MonoBehaviour without a GameObject is a ScriptableObject asset.
    fn is_standalone_script(&self, o: &Object<'_>) -> bool {
        o.read()
            .ok()
            .and_then(|v| v.get("m_GameObject").and_then(Val::pptr))
            .is_some_and(|(_, p)| p == 0)
    }
}
