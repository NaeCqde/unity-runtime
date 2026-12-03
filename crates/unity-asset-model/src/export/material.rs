//! Material → JSON with the shader name and the texture files the textures export writes.

use super::file_stem;
use crate::classes::material::Material;
use crate::classes::shader::Shader;
use crate::object::Resolver;
use anyhow::Result;
use serde_json::{json, Value};

/// The relative PNG file name the textures export uses for a texture object.
pub fn texture_file_name(name: &str, path_id: i64) -> String {
    format!("{}.png", file_stem(name, path_id))
}

/// Resolve a texture `PPtr` of `file_index` to `(name, path id, png file name)`.
pub fn resolve_texture(
    resolver: &Resolver<'_>,
    file_index: usize,
    ptr: crate::types::PPtr,
) -> Option<(String, i64, String)> {
    let obj = resolver.resolve(file_index, ptr).ok()?;
    let name = obj.name().unwrap_or_default();
    Some((
        name.clone(),
        obj.path_id(),
        texture_file_name(&name, obj.path_id()),
    ))
}

/// The material as JSON: `name`, `shader`, typed properties and texture slots with resolved
/// texture names and PNG paths (`null` when the slot is empty or unresolved).
pub fn material_json(resolver: &Resolver<'_>, file_index: usize, m: &Material) -> Result<Value> {
    let shader = resolver
        .typed::<Shader>(file_index, m.shader)
        .map(|s| s.parsed_form.name)
        .ok();
    let textures: Vec<Value> = m
        .saved
        .tex_envs
        .iter()
        .map(|(prop, env)| {
            let t = resolve_texture(resolver, file_index, env.texture);
            json!({
                "property": prop,
                "texture": t.as_ref().map(|t| t.0.clone()),
                "pathId": t.as_ref().map(|t| t.1),
                "file": t.as_ref().map(|t| t.2.clone()),
                "scale": [env.scale.x, env.scale.y],
                "offset": [env.offset.x, env.offset.y],
            })
        })
        .collect();
    let colors: Vec<Value> = m
        .saved
        .colors
        .iter()
        .map(|(n, c)| json!({ "property": n, "rgba": [c.r, c.g, c.b, c.a] }))
        .collect();
    Ok(json!({
        "name": m.name,
        "shader": shader,
        "keywords": m.valid_keywords,
        "renderQueue": m.custom_render_queue,
        "textures": textures,
        "floats": m.saved.floats.iter().map(|(n, v)| json!({ "property": n, "value": v })).collect::<Vec<_>>(),
        "ints": m.saved.ints.iter().map(|(n, v)| json!({ "property": n, "value": v })).collect::<Vec<_>>(),
        "colors": colors,
    }))
}

/// The main (`_MainTex`, else the first non-empty) texture file of a material, for MTL
/// output.
pub fn diffuse_file(resolver: &Resolver<'_>, file_index: usize, m: &Material) -> Option<String> {
    let pick = m
        .saved
        .tex_env("_MainTex")
        .filter(|e| !e.texture.is_null())
        .or_else(|| {
            m.saved
                .tex_envs
                .iter()
                .map(|(_, e)| e)
                .find(|e| !e.texture.is_null())
        })?;
    resolve_texture(resolver, file_index, pick.texture).map(|t| t.2)
}
