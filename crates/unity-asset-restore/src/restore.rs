//! The restore itself: plan the asset set, then write each asset.

use anyhow::{Context, Result};
use unity_asset_io::Bundle;
use unity_asset_model::Resolver;
use unity_asset_package::{AssetEntry, Meta, Package};

use crate::maps::RefMap;
use crate::plan::{Item, Kind, Plan};
use crate::report::{self, Report};
use crate::{convert, link, names};

/// Settings of one export.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Compiled shader name → the `.shader` asset to reference.
    pub shaders: RefMap,
    /// Script identity (`Assembly:Namespace.Class`, `Namespace.Class` or `Class`) → `.cs` asset.
    pub scripts: RefMap,
    /// Export objects that would otherwise be rejected as raw Unity YAML `.asset` files
    /// (and keep unknown-class components inside prefabs) instead of dropping them.
    pub keep_rejected: bool,
}

/// The package and the manifest.
pub struct Exported {
    /// The assets, ready to [`Package::write`].
    pub package: Package,
    /// What was written, rejected and left unwired.
    pub report: Report,
}

/// Export `bundle`; `bundle_name` names the `Assets/<bundle name>` folder and seeds the GUIDs.
pub fn export(bundle: &Bundle, bundle_name: &str, opts: &Options) -> Result<Exported> {
    let resolver = Resolver::new(bundle);
    let plan = Plan::build_with_options(&resolver, bundle_name, opts.keep_rejected);
    let mut linker = link::Linker::new(&resolver, &plan, &opts.shaders, &opts.scripts);
    let mut package = Package::new();
    let mut report = Report {
        bundle_name: bundle_name.to_owned(),
        ..Report::default()
    };

    for folder in &plan.folders {
        let guid = names::derive_guid(bundle_name, "Folder", folder);
        package.add_folder(guid, folder)?;
        report.assets.push(report::AssetInfo {
            guid,
            pathname: folder.clone(),
            class: "Folder".into(),
            bytes: 0,
            objects: 0,
            note: None,
        });
    }
    for (index, item) in plan.items.iter().enumerate() {
        let (bytes, meta) = asset_bytes(&resolver, &mut linker, index, item)
            .with_context(|| item.pathname.clone())?;
        report.assets.push(report::AssetInfo {
            guid: item.guid,
            pathname: item.pathname.clone(),
            class: item.class.clone(),
            bytes: bytes.len(),
            objects: item.members.len(),
            note: item.note.clone(),
        });
        package.add_asset(
            item.guid,
            AssetEntry {
                asset_bytes: Some(bytes),
                meta,
                pathname: item.pathname.clone(),
                preview: None,
            },
        )?;
    }
    count_classes(&resolver, &plan, &mut report);
    linker.finish(&mut report);
    report.rejected = plan.rejected.values().cloned().collect();
    Ok(Exported { package, report })
}

fn asset_bytes(
    resolver: &Resolver<'_>,
    linker: &mut link::Linker<'_, '_>,
    index: usize,
    item: &Item,
) -> Result<(Vec<u8>, Meta)> {
    match &item.kind {
        Kind::Texture { png, import } => Ok((png.clone(), Meta::texture(&item.guid, import))),
        Kind::Bytes { bytes, meta } => Ok((bytes.clone(), meta.as_ref().clone())),
        Kind::Prefab | Kind::Native { .. } => {
            let mut docs = Vec::new();
            for &(file, path) in &item.members {
                let obj = resolver
                    .find(file, path)
                    .with_context(|| format!("object {path} vanished"))?;
                let local = match item.kind {
                    Kind::Native { main_id } => main_id,
                    _ => path,
                };
                docs.push(convert::document(linker, index, &obj, local)?);
            }
            let meta = match item.kind {
                Kind::Native { main_id } => Meta::native(&item.guid, main_id),
                _ => Meta::prefab(&item.guid),
            };
            Ok((unity_asset_yaml::to_string(&docs).into_bytes(), meta))
        }
    }
}

fn count_classes(resolver: &Resolver<'_>, plan: &Plan, report: &mut Report) {
    for (fi, file) in resolver.bundle().files().iter().enumerate() {
        for e in file.objects() {
            let c = report
                .classes
                .entry(file.class_name(e.class_id))
                .or_default();
            c.class_id = e.class_id;
            c.total += 1;
            match plan.owner.get(&(fi, e.path_id)) {
                Some(ow) if matches!(plan.items[ow.item].kind, Kind::Prefab) => c.in_prefab += 1,
                Some(_) => c.as_asset += 1,
                None => c.rejected += 1,
            }
        }
    }
}
