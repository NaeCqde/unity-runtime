use unity_asset_io::Bundle;
use unity_asset_model::classes::animation_clip::AnimationClip;
use unity_asset_model::classes::avatar::Avatar;
use unity_asset_model::classes::game_object::GameObject;
use unity_asset_model::classes::ids;
use unity_asset_model::classes::renderer::Renderer;
use unity_asset_model::classes::transform::Transform;
use unity_asset_model::object::Resolver;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(&path)?;
    let bundle = Bundle::from_bytes(&bytes)?;
    let resolver = Resolver::new(&bundle);

    // Avatar m_TOS
    for (f, e) in bundle.iter_objects() {
        if e.class_id == ids::AVATAR {
            if let Some(o) = resolver.find(f, e.path_id) {
                if let Ok(av) = o.typed::<Avatar>() {
                    println!("AVATAR m_TOS entries: {}", av.tos.len());
                    for (h, p) in av.tos.iter().take(12) {
                        println!("  {:08x} -> {}", h, p);
                    }
                }
            }
        }
    }

    // AnimationClip bindings
    for (f, e) in bundle.iter_objects() {
        if e.class_id == ids::ANIMATION_CLIP {
            if let Some(o) = resolver.find(f, e.path_id) {
                if let Ok(clip) = o.typed::<AnimationClip>() {
                    println!(
                        "CLIP {} bindings={}",
                        clip.name,
                        clip.binding.bindings.len()
                    );
                    for b in clip.binding.bindings.iter().take(10) {
                        println!(
                            "  path={:08x} attr={:08x} typeID={}",
                            b.path, b.attribute, b.type_id
                        );
                    }
                }
            }
        }
    }

    // SkinnedMeshRenderer bones + names
    for (f, e) in bundle.iter_objects() {
        if e.class_id == ids::SKINNED_MESH_RENDERER {
            if let Some(o) = resolver.find(f, e.path_id) {
                if let Ok(r) = o.typed::<Renderer>() {
                    println!("SMR bones={}", r.bones.len());
                    for (i, bp) in r.bones.iter().enumerate().take(8) {
                        let name = resolver
                            .resolve_opt(f, *bp)
                            .and_then(|t| t.typed::<Transform>().ok())
                            .and_then(|t| resolver.resolve_opt(f, t.game_object))
                            .and_then(|g| g.typed::<GameObject>().ok())
                            .map(|g| g.name);
                        println!("  bone[{i}] name={:?}", name);
                    }
                }
            }
        }
    }
    Ok(())
}
