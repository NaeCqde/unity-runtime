//! Bundle objects → Unity YAML documents with rewritten references.

use crate::link::Linker;
use crate::shape;
use unity_asset_io::Val;
use unity_asset_model::Object;
use unity_asset_yaml::UnityDocument;
use unity_asset_yaml_bridge::val_to_node_with;

/// `MonoBehaviour`: managed arrays are not hex strings in Unity's YAML, so they stay lists.
const MONO_BEHAVIOUR: i32 = 114;

/// Unity writes a map with string keys as `- key: value`; the bundle's type tree has the
/// `first`/`second` pair form. Rewrite arrays made only of such pairs.
pub fn fold_pairs(v: Val) -> Val {
    match v {
        Val::Arr(items) => {
            let is_pair = |x: &Val| match x {
                Val::Obj(f) => {
                    matches!(f.as_slice(), [(a, Val::Str(k)), (b, _)] if a == "first" && b == "second" && !k.is_empty())
                }
                _ => false,
            };
            let all = !items.is_empty() && items.iter().all(is_pair);
            Val::Arr(
                items
                    .into_iter()
                    .map(|x| match (all, x) {
                        (true, Val::Obj(mut f)) => {
                            let (_, second) = f.remove(1);
                            let (_, first) = f.remove(0);
                            let key = first.as_str().unwrap_or_default().to_owned();
                            Val::Obj(vec![(key, fold_pairs(second))])
                        }
                        (_, x) => fold_pairs(x),
                    })
                    .collect(),
            )
        }
        Val::Obj(fields) => Val::Obj(
            fields
                .into_iter()
                .map(|(k, x)| (k, fold_pairs(x)))
                .collect(),
        ),
        other => other,
    }
}

/// Drop the `m_Component` entries of a GameObject whose component is not stored in asset
/// `item`; returns the pointers removed as `(file id, path id)` pairs.
fn prune_components(
    v: &mut Val,
    linker: &Linker<'_, '_>,
    item: usize,
    file: usize,
) -> Vec<(i64, i64)> {
    let Val::Obj(fields) = v else {
        return Vec::new();
    };
    let mut gone = Vec::new();
    for (name, val) in fields.iter_mut() {
        let (true, Val::Arr(list)) = (name == "m_Component", val) else {
            continue;
        };
        list.retain(|e| {
            let Some(ptr) = e.get("component") else {
                return true;
            };
            let keep = linker.owned_by(item, file, ptr);
            if !keep {
                gone.extend(ptr.pptr());
            }
            keep
        });
    }
    gone
}

/// Build the document of `o`, stored in asset `item` under local id `local_id`.
pub fn document(
    linker: &mut Linker<'_, '_>,
    item: usize,
    o: &Object<'_>,
    local_id: i64,
) -> anyhow::Result<UnityDocument> {
    let mut val = o.read()?;
    if o.class_id() != MONO_BEHAVIOUR {
        if let Some(tree) = o.file.type_tree_of(o.entry) {
            val = shape::pack_arrays(tree, val);
        }
    }
    let mut val = fold_pairs(val);
    if let Some(layout) = shape::layout(o.class_id()) {
        val = shape::reshape(&val, layout, &mut Vec::new());
    }
    let class = o.class_name();
    if o.class_id() == 1 && linker.is_prefab(item) {
        for (f, p) in prune_components(&mut val, linker, item, o.file_index) {
            // Record the loss through the normal path so it is counted and reported.
            let _ = linker.node(item, &class, o.file_index, f, p);
        }
    }
    let file = o.file_index;
    let body = val_to_node_with(&val, &mut |f, p| linker.node(item, &class, file, f, p));
    Ok(UnityDocument::new(o.class_id(), local_id, class, body))
}
