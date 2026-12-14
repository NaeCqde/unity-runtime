//! `unity-toolkit asset textures`: one PNG per Texture2D plus a manifest.

use super::usage::{node_paths, Usage};
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::texture_formats;
use crate::asset::write::write_regular;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use unity_asset_model::classes::ids;
use unity_asset_model::classes::texture::Texture2D;
use unity_asset_model::export::file_stem;
use unity_asset_model::export::texture::{is_decodable, texture_png};
use unity_asset_model::scene::Scene;
use unity_asset_model::{Object, Resolver};

/// Whether `TextureFormat` is one of the Crunch formats.
fn is_crunch(format: i32) -> bool {
    matches!(format, 28 | 29 | 64 | 65)
}

/// Decode one texture and write its PNG; returns the manifest entry.
fn one(resolver: &Resolver<'_>, o: &Object<'_>, out: &Path, usage: &Usage, scene: &Scene) -> Value {
    let key = (o.file_index, o.path_id());
    let tex = match o.typed::<Texture2D>() {
        Ok(t) => t,
        Err(e) => return json!({ "pathId": o.path_id(), "error": format!("{e:#}") }),
    };
    let file = format!("{}.png", file_stem(&tex.name, o.path_id()));
    let result = if is_decodable(&tex) {
        texture_png(resolver, &tex)
            .and_then(|png| write_regular(&out.join(&file), &png).map(|_| ()))
    } else {
        Err(anyhow::anyhow!(
            "unsupported TextureFormat {}",
            tex.texture_format
        ))
    };
    json!({
        "name": tex.name,
        "pathId": o.path_id(),
        "width": tex.width,
        "height": tex.height,
        "format": tex.texture_format,
        "formatName": texture_formats::name(i64::from(tex.texture_format)),
        "mipCount": tex.mip_count,
        "streamed": tex.stream_data.size > 0,
        "crunch": is_crunch(tex.texture_format),
        "file": result.as_ref().ok().map(|()| file.clone()),
        "error": result.err().map(|e| format!("{e:#}")),
        "sourceNodes": node_paths(scene, usage.textures.get(&key)),
    })
}

/// Run `unity-toolkit asset textures`.
pub async fn run(path: &Path, out: &Path, json: bool) -> Result<()> {
    crate::asset::output::directory_out(out)?;
    let input = Input::open_async(path).await?;
    let bundle = input.bundle()?;
    let resolver = Resolver::new(bundle);
    let scene = Scene::build(&resolver)?;
    let usage = Usage::build(&resolver, &scene)?;
    std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    let objects = resolver.of_class(ids::TEXTURE_2D);
    let entries = super::par_map(&objects, |o| one(&resolver, o, out, &usage, &scene)).await;
    let written = entries.iter().filter(|e| e["file"].is_string()).count();
    let doc = json!({
        "textureCount": entries.len(),
        "written": written,
        "failed": entries.len() - written,
        "textures": entries,
    });
    write_regular(
        &out.join("manifest.json"),
        &serde_json::to_vec_pretty(&doc)?,
    )?;
    if json {
        return print_json(&doc);
    }
    for e in doc["textures"].as_array().into_iter().flatten() {
        match e["file"].as_str() {
            Some(f) => eprintln!(
                "{f}  {}x{} {}",
                e["width"],
                e["height"],
                e["formatName"].as_str().unwrap_or("")
            ),
            None => eprintln!("FAILED {} {}", e["name"], e["error"]),
        }
    }
    eprintln!(
        "# {written} of {} textures written to {}",
        entries.len(),
        out.display()
    );
    Ok(())
}
