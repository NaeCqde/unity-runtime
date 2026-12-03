//! Which objects belong to one prefab: everything reachable from a root Transform through
//! `m_GameObject`, `m_Component` and `m_Children`, in depth-first document order.

use anyhow::{anyhow, Result};
use std::collections::BTreeSet;
use unity_asset_io::class_ids::class_name;
use unity_asset_io::Val;
use unity_asset_model::{Object, PPtr, Resolver};

/// Class ids of the scene-graph spine.
pub const GAME_OBJECT: i32 = 1;
/// `Transform`.
pub const TRANSFORM: i32 = 4;
/// `RectTransform`.
pub const RECT_TRANSFORM: i32 = 224;

/// One prefab's contents.
pub struct Members<'a> {
    /// The root GameObject's `m_Name`.
    pub name: String,
    /// Documents in write order: GameObject, then its components, then the children.
    pub objects: Vec<Object<'a>>,
    /// Objects found but not exportable, with the reason.
    pub skipped: Vec<(Object<'a>, String)>,
}

/// Follow a `PPtr` value seen from `file`; `None` for null or dangling pointers.
pub fn target<'a>(resolver: &Resolver<'a>, file: usize, v: &Val) -> Option<Object<'a>> {
    let (f, p) = v.pptr()?;
    if f == 0 && p == 0 {
        return None;
    }
    let file_id = i32::try_from(f).ok()?;
    resolver
        .resolve(
            file,
            PPtr {
                file_id,
                path_id: p,
            },
        )
        .ok()
}

fn key(o: &Object<'_>) -> (usize, i64) {
    (o.file_index, o.path_id())
}

/// Whether `t` is a Transform without a parent.
pub fn is_root(t: &Object<'_>) -> bool {
    matches!(t.class_id(), TRANSFORM | RECT_TRANSFORM)
        && t.read()
            .ok()
            .and_then(|v| v.get("m_Father").and_then(Val::pptr))
            .is_some_and(|(_, p)| p == 0)
}

/// Collect the prefab under the root Transform `root`. `seen` is shared between roots so
/// no object is claimed twice.
pub fn collect<'a>(
    resolver: &Resolver<'a>,
    root: Object<'a>,
    seen: &mut BTreeSet<(usize, i64)>,
) -> Result<Members<'a>> {
    let mut out = Members {
        name: String::new(),
        objects: Vec::new(),
        skipped: Vec::new(),
    };
    let mut stack = vec![root];
    while let Some(t) = stack.pop() {
        if seen.contains(&key(&t)) {
            continue;
        }
        let tv = t.read()?;
        let go = tv
            .get("m_GameObject")
            .and_then(|v| target(resolver, t.file_index, v))
            .filter(|g| g.class_id() == GAME_OBJECT)
            .ok_or_else(|| anyhow!("Transform {} has no GameObject", t.path_id()))?;
        if out.objects.is_empty() {
            out.name = go.name().unwrap_or_default();
        }
        let gv = go.read()?;
        seen.insert(key(&go));
        out.objects.push(go);
        let mut has_self = false;
        for entry in gv.get("m_Component").and_then(Val::as_arr).unwrap_or(&[]) {
            let Some(c) = entry
                .get("component")
                .and_then(|v| target(resolver, go.file_index, v))
            else {
                continue;
            };
            if !seen.insert(key(&c)) {
                continue;
            }
            has_self |= key(&c) == key(&t);
            if class_name(c.class_id()).is_none() {
                let why = format!("unknown class id {}", c.class_id());
                out.skipped.push((c, why));
            } else {
                out.objects.push(c);
            }
        }
        if !has_self {
            seen.insert(key(&t));
            out.objects.push(t);
        }
        let children = tv.get("m_Children").and_then(Val::as_arr).unwrap_or(&[]);
        for child in children.iter().rev() {
            if let Some(c) = target(resolver, t.file_index, child) {
                stack.push(c);
            }
        }
    }
    Ok(out)
}
