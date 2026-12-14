//! Print what a loaded scene contains: meshes, materials, textures and the bounds the camera frames.
//!
//! Run it against any Unity input to see whether the loader found the geometry and the textures:
//! `cargo run --example probe_scene -- <input>`.

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("usage: probe_scene <input>"))?;
    let scene = unity_render_core::load::load_any(std::path::Path::new(&path))?;
    let (min, max) = scene.bounds();
    println!("name: {}", scene.name);
    println!("meshes: {}", scene.meshes.len());
    for (i, mesh) in scene.meshes.iter().enumerate() {
        let t = &mesh.transform.0;
        println!(
            "  [{i}] vertices={} indices={} submeshes={} bones={} skinned={} clips={} ofs=({:.3},{:.3},{:.3}) scale=({:.3},{:.3},{:.3})",
            mesh.vertex_count,
            mesh.indices.len(),
            mesh.submeshes.len(),
            mesh.bones.len(),
            mesh.skin.is_some(),
            mesh.animations.len(),
            t[12],
            t[13],
            t[14],
            t[0],
            t[5],
            t[10]
        );
    }
    println!("bounds: min={min:?} max={max:?}");
    println!("materials: {}", scene.materials.len());
    for (i, material) in scene.materials.iter().enumerate() {
        println!(
            "  [{i}] {:?} color={:?} tex={:?} surface={:?}",
            material.name, material.color, material.main_texture, material.surface
        );
    }
    println!("textures: {}", scene.textures.len());
    for (i, texture) in scene.textures.iter().enumerate() {
        println!(
            "  [{i}] {} {}x{} bytes={} srgb={}",
            texture.name,
            texture.width,
            texture.height,
            texture.data.len(),
            texture.srgb
        );
    }
    Ok(())
}
