//! `unity-toolkit asset materials`: every Material with its shader, typed properties and textures.
//!
//! A bundle answers with resolved shader and texture names (`unity_asset_model`'s typed readers);
//! a text asset carries the same properties but only `PPtr` references to other files, so
//! the names stay unresolved there and only the property values are reported.

use super::usage::{node_paths, Usage};
use crate::asset::input::Input;
use crate::asset::output::print_json;
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use unity_asset::TextDocument;
use unity_asset_io::Val;
use unity_asset_model::classes::ids;
use unity_asset_model::classes::material::Material;
use unity_asset_model::export::material::material_json;
use unity_asset_model::scene::Scene;
use unity_asset_model::Resolver;

/// Unity class id of `Material`.
const MATERIAL: i32 = 21;

/// Run `unity-toolkit asset materials`.
pub async fn run(path: &Path, json: bool) -> Result<()> {
    let input = Input::open_async(path).await?;
    let entries = match &input {
        Input::Bundle { .. } => bundle_entries(&input)?,
        Input::Text { asset, .. } => asset
            .documents()
            .iter()
            .filter(|d| d.class_id() == MATERIAL)
            .map(text_entry)
            .collect(),
    };
    let mut by_shader: BTreeMap<String, usize> = BTreeMap::new();
    for e in &entries {
        let shader = e["shader"].as_str().unwrap_or("<unresolved>").to_owned();
        *by_shader.entry(shader).or_default() += 1;
    }
    if json {
        return print_json(&json!({
            "materialCount": entries.len(),
            "shaders": by_shader,
            "materials": entries,
        }));
    }
    for e in &entries {
        let textures = e["textures"]
            .as_array()
            .map_or(0, |t| t.iter().filter(|x| x["file"].is_string()).count());
        eprintln!(
            "{}  shader={}  textures={textures}  used by {} node(s)",
            e["name"].as_str().unwrap_or(""),
            e["shader"].as_str().unwrap_or("?"),
            e["usedBy"].as_array().map_or(0, Vec::len)
        );
    }
    eprintln!("# {} materials, {} shaders", entries.len(), by_shader.len());
    Ok(())
}

/// The materials of a bundle, with resolved shader names and the scene nodes that use them.
fn bundle_entries(input: &Input) -> Result<Vec<Value>> {
    let bundle = input.bundle()?;
    let resolver = Resolver::new(bundle);
    let scene = Scene::build(&resolver)?;
    let usage = Usage::build(&resolver, &scene)?;
    let mut entries = Vec::new();
    for o in resolver.of_class(ids::MATERIAL) {
        let m: Material = o.typed()?;
        let mut doc = material_json(&resolver, o.file_index, &m)?;
        if let Value::Object(map) = &mut doc {
            map.insert("pathId".into(), json!(o.path_id()));
            map.insert(
                "usedBy".into(),
                node_paths(&scene, usage.materials.get(&(o.file_index, o.path_id()))),
            );
        }
        entries.push(doc);
    }
    Ok(entries)
}

/// One text material in the shape [`material_json`] produces, without resolved names.
fn text_entry(doc: &TextDocument) -> Value {
    let v = doc.val();
    let field = |name: &str| v.get("m_SavedProperties").and_then(|s| s.get(name));
    let textures: Vec<Value> = pairs(field("m_TexEnvs"))
        .into_iter()
        .map(|(prop, env)| {
            let ptr = env.get("m_Texture").and_then(Val::pptr);
            let file_id = ptr.map(|p| p.1).filter(|id| *id != 0);
            json!({
                "property": prop,
                "texture": Value::Null,
                "pathId": file_id,
                "file": Value::Null,
                "scale": pair_floats(env.get("m_Scale"), 2),
                "offset": pair_floats(env.get("m_Offset"), 2),
            })
        })
        .collect();
    let colors: Vec<Value> = pairs(field("m_Colors"))
        .into_iter()
        .map(|(prop, c)| json!({ "property": prop, "rgba": rgba(&c) }))
        .collect();
    json!({
        "name": v.get("m_Name").and_then(Val::as_str).unwrap_or(""),
        "shader": Value::Null,
        "keywords": strings(v.get("m_ValidKeywords")),
        "renderQueue": v.get("m_CustomRenderQueue").and_then(Val::as_i64),
        "textures": textures,
        "floats": numbers(field("m_Floats")),
        "ints": numbers(field("m_Ints")),
        "colors": colors,
        "pathId": doc.file_id(),
        "usedBy": [],
    })
}

/// `m_Floats` / `m_Ints`: `{property, value}` per entry.
fn numbers(pairs_val: Option<&Val>) -> Vec<Value> {
    pairs(pairs_val)
        .into_iter()
        .filter_map(|(prop, value)| {
            let value = value
                .as_f32()
                .map_or_else(|| value.as_i64().map(|i| json!(i)), |f| Some(json!(f)))?;
            Some(json!({ "property": prop, "value": value }))
        })
        .collect()
}

/// The `(key, value)` entries of a property list.
///
/// A text asset writes a `map` as `- <key>: <value>` (Unity's YAML spelling of a map entry),
/// while the field tree of the same data has `{first: {name: <key>}, second: <value>}`.
fn pairs(list: Option<&Val>) -> Vec<(String, Val)> {
    list.and_then(Val::as_arr)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            if let Some(name) = entry.dig(&["first", "name"]).and_then(Val::as_str) {
                return Some((name.to_owned(), entry.get("second")?.clone()));
            }
            let (key, value) = entry.obj()?.first()?;
            Some((key.clone(), value.clone()))
        })
        .collect()
}

/// Two floats of a vector field, `[0, 0]` when the field is missing.
fn pair_floats(val: Option<&Val>, n: usize) -> Vec<f32> {
    let mut out: Vec<f32> = val.and_then(Val::floats).unwrap_or_default();
    out.resize(n, 0.0);
    out
}

/// `{r, g, b, a}` as `[f32; 4]`.
fn rgba(val: &Val) -> [f32; 4] {
    let f = |name: &str| val.get(name).and_then(Val::as_f32).unwrap_or(0.0);
    [f("r"), f("g"), f("b"), f("a")]
}

/// The strings of a keyword list.
fn strings(val: Option<&Val>) -> Vec<String> {
    val.and_then(|v| v.as_arr())
        .unwrap_or_default()
        .iter()
        .filter_map(Val::as_str)
        .map(str::to_owned)
        .collect()
}
