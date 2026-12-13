//! Count bundle objects by class and dump a few materials' texture slots.
//!
//! `cargo run --release --example probe_tex -- <input>`

use std::collections::HashMap;
use unity_asset_io::Bundle;
use unity_asset_model::classes::ids;
use unity_asset_model::classes::material::Material;
use unity_asset_model::object::Resolver;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(&path)?;
    let bundle = Bundle::from_bytes(&bytes)?;
    let resolver = Resolver::new(&bundle);

    // Count objects by class id.
    let mut counts: HashMap<i32, usize> = HashMap::new();
    let mut tex_files: HashMap<usize, usize> = HashMap::new();
    for (f, e) in bundle.iter_objects() {
        *counts.entry(e.class_id).or_default() += 1;
        if e.class_id == ids::TEXTURE_2D {
            *tex_files.entry(f).or_default() += 1;
        }
    }
    let mut keys: Vec<i32> = counts.keys().copied().collect();
    keys.sort();
    println!("object counts by class id:");
    for k in keys {
        println!("  class {k}: {}", counts[&k]);
    }
    println!("Texture2D per file index: {tex_files:?}");

    // Dump the first few materials' full property sheets.
    let mut shown = 0;
    for (f, e) in bundle.iter_objects() {
        if e.class_id != ids::MATERIAL || shown >= 4 {
            continue;
        }
        shown += 1;
        let obj = resolver
            .find(f, e.path_id)
            .ok_or_else(|| anyhow::anyhow!("no object"))?;
        let mat = obj.typed::<Material>()?;
        println!(
            "\nMATERIAL {:?} shader={:?} queue={} keywords={:?}",
            mat.name, mat.shader, mat.custom_render_queue, mat.valid_keywords
        );
        println!("  tex_envs ({}):", mat.saved.tex_envs.len());
        for (k, t) in &mat.saved.tex_envs {
            println!(
                "    {k}: texture=(file={}, path={}) scale={:?} offset={:?}",
                t.texture.file_id, t.texture.path_id, t.scale, t.offset
            );
        }
        println!("  colors ({}):", mat.saved.colors.len());
        for (k, c) in mat.saved.colors.iter().take(6) {
            println!("    {k}: ({:.3},{:.3},{:.3},{:.3})", c.r, c.g, c.b, c.a);
        }
        println!("  floats ({}):", mat.saved.floats.len());
        for (k, v) in mat.saved.floats.iter().take(6) {
            println!("    {k}: {v}");
        }
    }

    // Try to actually read the _MainTex texture of the first material that has one.
    for (f, e) in bundle.iter_objects() {
        if e.class_id != ids::MATERIAL {
            continue;
        }
        let obj = match resolver.find(f, e.path_id) {
            Some(o) => o,
            None => continue,
        };
        let mat = match obj.typed::<Material>() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if let Some(t) = mat.saved.tex_env("_MainTex") {
            if t.texture.is_null() {
                continue;
            }
            println!(
                "\nTRY read _MainTex of {:?} from file {f}: ptr={:?}",
                mat.name, t.texture
            );
            match resolver.typed::<unity_asset_model::classes::texture::Texture2D>(f, t.texture) {
                Ok(tex) => {
                    println!(
                        "  OK: {} {}x{} fmt={} complete={} data={}bytes stream={{offset={} size={} path={:?}}} mip={} readable={}",
                        tex.name,
                        tex.width,
                        tex.height,
                        tex.texture_format,
                        tex.complete_image_size,
                        tex.image_data.len(),
                        tex.stream_data.offset,
                        tex.stream_data.size,
                        tex.stream_data.path,
                        tex.mip_count,
                        tex.is_readable
                    );
                    if !tex.stream_data.path.is_empty() {
                        match resolver.resource(&tex.stream_data.path) {
                            Some(res) => println!(
                                "  resource {:?}: {}bytes (offset {} size {})",
                                tex.stream_data.path,
                                res.len(),
                                tex.stream_data.offset,
                                tex.stream_data.size
                            ),
                            None => println!("  resource {:?}: NOT FOUND", tex.stream_data.path),
                        }
                    }
                }
                Err(err) => println!("  ERR: {err:#}"),
            }
            break;
        }
    }
    Ok(())
}
