//! `unity-toolkit asset meshes`: per-mesh neutral JSON, optional OBJ/MTL, and the channel report.

use super::usage::{node_paths, Usage};
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::write::write_regular;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use unity_asset_model::classes::ids;
use unity_asset_model::classes::material::Material;
use unity_asset_model::classes::mesh::Mesh;
use unity_asset_model::export::material::diffuse_file;
use unity_asset_model::export::mesh::{channel_report, mesh_json};
use unity_asset_model::export::obj::{mesh_to_obj, ObjMaterial};
use unity_asset_model::export::{file_stem, safe_name};
use unity_asset_model::scene::Scene;
use unity_asset_model::{Object, Resolver};

/// The MTL materials for a mesh: those of the first renderer that uses it.
fn obj_materials(resolver: &Resolver<'_>, usage: &Usage, key: (usize, i64)) -> Vec<ObjMaterial> {
    usage
        .mesh_materials
        .get(&key)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, k)| {
            let mat = k
                .and_then(|k| resolver.find(k.0, k.1))
                .and_then(|o| o.typed::<Material>().ok().map(|m| (o.file_index, m)));
            match mat {
                Some((fi, m)) => ObjMaterial {
                    name: safe_name(&m.name),
                    diffuse_texture: diffuse_file(resolver, fi, &m),
                },
                None => ObjMaterial {
                    name: format!("material{i}"),
                    diffuse_texture: None,
                },
            }
        })
        .collect()
}

fn one(
    resolver: &Resolver<'_>,
    o: &Object<'_>,
    out: &Path,
    obj: bool,
    usage: &Usage,
    scene: &Scene,
) -> Value {
    let key = (o.file_index, o.path_id());
    let run = || -> Result<Value> {
        let mesh: Mesh = o.typed()?;
        let stem = file_stem(&mesh.name, o.path_id());
        let json_file = format!("{stem}.json");
        write_regular(
            &out.join(&json_file),
            &serde_json::to_vec(&mesh_json(&mesh)?)?,
        )?;
        let mut files = vec![json_file];
        if obj {
            let mats = obj_materials(resolver, usage, key);
            let (obj_text, mtl_text) = mesh_to_obj(&mesh, &mats, &format!("{stem}.mtl"))?;
            write_regular(&out.join(format!("{stem}.obj")), obj_text.as_bytes())?;
            write_regular(&out.join(format!("{stem}.mtl")), mtl_text.as_bytes())?;
            files.push(format!("{stem}.obj"));
            files.push(format!("{stem}.mtl"));
        }
        let indices: u32 = mesh.sub_meshes.iter().map(|s| s.index_count).sum();
        Ok(json!({
            "name": mesh.name,
            "pathId": o.path_id(),
            "vertexCount": mesh.vertex_data.vertex_count,
            "indexCount": indices,
            "subMeshCount": mesh.sub_meshes.len(),
            "blendShapeCount": mesh.shapes.shapes.len(),
            "boneCount": mesh.bind_pose.len(),
            "channelReport": channel_report(&mesh)?,
            "files": files,
            "usedBy": node_paths(scene, usage.meshes.get(&key)),
        }))
    };
    run().unwrap_or_else(|e| json!({ "pathId": o.path_id(), "error": format!("{e:#}") }))
}

/// Run `unity-toolkit asset meshes`.
pub async fn run(path: &Path, out: &Path, obj: bool, json: bool) -> Result<()> {
    crate::asset::output::directory_out(out)?;
    let input = Input::open_async(path).await?;
    let bundle = input.bundle()?;
    let resolver = Resolver::new(bundle);
    let scene = Scene::build(&resolver)?;
    let usage = Usage::build(&resolver, &scene)?;
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let objects = resolver.of_class(ids::MESH);
    let entries = super::par_map(&objects, |o| one(&resolver, o, out, obj, &usage, &scene)).await;
    let failed = entries.iter().filter(|e| e.get("error").is_some()).count();
    let doc = json!({
        "meshCount": entries.len(),
        "failed": failed,
        "meshes": entries,
    });
    write_regular(
        &out.join("manifest.json"),
        &serde_json::to_vec_pretty(&doc)?,
    )?;
    if json {
        return print_json(&doc);
    }
    for e in doc["meshes"].as_array().into_iter().flatten() {
        match e.get("error") {
            Some(err) => eprintln!("FAILED {} {err}", e["pathId"]),
            None => eprintln!(
                "{}  {} vertices, {} indices, {} sub-meshes, {} channels",
                e["name"].as_str().unwrap_or(""),
                e["vertexCount"],
                e["indexCount"],
                e["subMeshCount"],
                e["channelReport"]["channels"]
                    .as_array()
                    .map_or(0, Vec::len)
            ),
        }
    }
    eprintln!("# {} meshes written to {}", entries.len(), out.display());
    Ok(())
}
