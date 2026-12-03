//! What the exporter wrote, rejected and could not wire: the manifest of one run.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use unity_asset_package::Guid;

/// One asset of the package (folders included).
#[derive(Clone, Debug)]
pub struct AssetInfo {
    /// The asset GUID.
    pub guid: Guid,
    /// `Assets/...` pathname.
    pub pathname: String,
    /// `Prefab`, `Material`, `Texture2D`, `Folder`, ...
    pub class: String,
    /// Size of the `asset` file (0 for folders).
    pub bytes: usize,
    /// Bundle objects stored in it (YAML documents, or 1).
    pub objects: usize,
    /// A fidelity remark specific to this asset.
    pub note: Option<String>,
}

/// An object that was not exported, and why.
#[derive(Clone, Debug)]
pub struct Rejected {
    /// Class id.
    pub class_id: i32,
    /// Class name.
    pub class: String,
    /// Path id in the bundle.
    pub path_id: i64,
    /// `m_Name` when cheap to read.
    pub name: String,
    /// Reason, in English.
    pub reason: String,
}

/// Per-class object accounting: `total = in_prefab + as_asset + rejected`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClassCount {
    /// Class id.
    pub class_id: i32,
    /// Objects of this class in the bundle.
    pub total: usize,
    /// Written as a document of a prefab.
    pub in_prefab: usize,
    /// Written as (the main object of) a standalone asset.
    pub as_asset: usize,
    /// Rejected, see [`Report::rejected`].
    pub rejected: usize,
}

/// How many `PPtr`s were rewritten, by kind.
#[derive(Clone, Debug, Default)]
pub struct RefStats {
    /// Null pointers, written `{fileID: 0}`.
    pub null: u64,
    /// Inside one asset, written `{fileID: n}`.
    pub local: u64,
    /// To another exported asset, written `{fileID, guid, type}`.
    pub cross_asset: u64,
    /// To a script resolved through the script map.
    pub script: u64,
    /// To a shader resolved through the shader map.
    pub shader: u64,
    /// Target not exported or not resolvable: written `{fileID: 0}`.
    pub dropped: u64,
    /// `(from guid, to guid)` → count, for the cross-asset pointers.
    pub edges: BTreeMap<(Guid, Guid), u64>,
}

/// A compiled shader nobody mapped.
#[derive(Clone, Debug)]
pub struct MissingShader {
    /// Shader name (`m_ParsedForm.m_Name`).
    pub shader: String,
    /// Path id of the Shader object.
    pub path_id: i64,
    /// Material pointers that were written as `{fileID: 0}`.
    pub count: u64,
}

/// A script a `MonoBehaviour` asked for that has no GUID.
#[derive(Clone, Debug)]
pub struct UnresolvedScript {
    /// `m_AssemblyName`.
    pub assembly: String,
    /// `m_Namespace`.
    pub namespace: String,
    /// `m_ClassName`.
    pub class: String,
    /// `m_Script` pointers that were written `{fileID: 0}`.
    pub count: u64,
}

/// Pointers to objects that are not part of the package, by class pair.
#[derive(Clone, Debug)]
pub struct DroppedRef {
    /// Class of the object holding the pointer.
    pub from_class: String,
    /// Class of the target (or `unresolvable`).
    pub to_class: String,
    /// Number of pointers.
    pub count: u64,
}

/// The manifest of one export.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// The bundle name used in the pathnames.
    pub bundle_name: String,
    /// Every asset of the package.
    pub assets: Vec<AssetInfo>,
    /// Per class accounting.
    pub classes: BTreeMap<String, ClassCount>,
    /// Rejected objects.
    pub rejected: Vec<Rejected>,
    /// Pointer rewrites.
    pub refs: RefStats,
    /// Unmapped shaders.
    pub missing_shaders: Vec<MissingShader>,
    /// Unmapped scripts.
    pub unresolved_scripts: Vec<UnresolvedScript>,
    /// Pointers dropped because the target is not exported.
    pub dropped_refs: Vec<DroppedRef>,
}

impl Report {
    /// Total objects, written in prefabs, written as assets, rejected.
    pub fn totals(&self) -> (usize, usize, usize, usize) {
        self.classes.values().fold((0, 0, 0, 0), |a, c| {
            (
                a.0 + c.total,
                a.1 + c.in_prefab,
                a.2 + c.as_asset,
                a.3 + c.rejected,
            )
        })
    }

    /// The manifest as one JSON document.
    pub fn to_json(&self) -> Value {
        let (total, in_prefab, as_asset, rejected) = self.totals();
        let classes: Vec<Value> = self
            .classes
            .iter()
            .map(|(n, c)| {
                json!({"class": n, "classId": c.class_id, "total": c.total,
                       "inPrefab": c.in_prefab, "asAsset": c.as_asset, "rejected": c.rejected})
            })
            .collect();
        let assets: Vec<Value> = self
            .assets
            .iter()
            .map(|a| {
                json!({"guid": a.guid.as_str(), "pathname": a.pathname, "class": a.class,
                       "bytes": a.bytes, "objects": a.objects, "note": a.note})
            })
            .collect();
        let rejected_list: Vec<Value> = self
            .rejected
            .iter()
            .map(|r| {
                json!({"class": r.class, "classId": r.class_id, "pathId": r.path_id,
                       "name": r.name, "reason": r.reason})
            })
            .collect();
        let edges: Vec<Value> = self
            .refs
            .edges
            .iter()
            .map(|((f, t), n)| json!({"from": f.as_str(), "to": t.as_str(), "count": n}))
            .collect();
        json!({
            "bundleName": self.bundle_name,
            "pathnameScheme": "Assets/<bundle name>/<Class>/<name or path id>.<ext>",
            "totals": {"objects": total, "inPrefab": in_prefab, "asAsset": as_asset,
                       "rejected": rejected, "assets": self.assets.len()},
            "classes": classes,
            "assets": assets,
            "references": {
                "null": self.refs.null, "local": self.refs.local,
                "crossAsset": self.refs.cross_asset, "script": self.refs.script,
                "shader": self.refs.shader, "dropped": self.refs.dropped, "edges": edges,
            },
            "rejected": rejected_list,
            "unresolved": {
                "missingShader": self.missing_shaders.iter().map(|m| json!({
                    "shader": m.shader, "pathId": m.path_id, "count": m.count})).collect::<Vec<_>>(),
                "unresolvedScript": self.unresolved_scripts.iter().map(|s| json!({
                    "assembly": s.assembly, "namespace": s.namespace,
                    "class": s.class, "count": s.count})).collect::<Vec<_>>(),
                "droppedReference": self.dropped_refs.iter().map(|d| json!({
                    "fromClass": d.from_class, "toClass": d.to_class, "count": d.count})).collect::<Vec<_>>(),
            },
        })
    }
}
