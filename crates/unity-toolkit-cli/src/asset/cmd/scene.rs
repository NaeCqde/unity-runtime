//! `unity-toolkit asset scene`: the GameObject hierarchy with local TRS, world position and components.

use crate::asset::input::Input;
use crate::asset::output::print_json;
use anyhow::Result;
use serde_json::{json, Value};
use std::fmt::Write;
use std::path::Path;
use unity_asset_model::scene::{Node, Scene, TextObject};
use unity_asset_model::Resolver;

fn node_json(scene: &Scene, i: usize) -> Value {
    let n = &scene.nodes[i];
    let classes: Vec<&str> = n.components.iter().map(|c| c.class_name.as_str()).collect();
    json!({
        "name": n.name,
        "path": n.path,
        "depth": n.depth,
        "active": n.is_active,
        "layer": n.layer,
        "gameObjectId": n.game_object_id,
        "transformId": n.transform_id,
        "localPosition": n.local_position.to_array(),
        "localRotation": [n.local_rotation.x, n.local_rotation.y, n.local_rotation.z, n.local_rotation.w],
        "localScale": n.local_scale.to_array(),
        "worldPosition": n.world_position.to_array(),
        "components": classes,
        "children": n.children.iter().map(|&c| node_json(scene, c)).collect::<Vec<_>>(),
    })
}

fn line(n: &Node, out: &mut String) {
    let comps: Vec<&str> = n.components.iter().map(|c| c.class_name.as_str()).collect();
    let _ = write!(
        out,
        "{}{} pos=({:.3}, {:.3}, {:.3}) world=({:.3}, {:.3}, {:.3})",
        "  ".repeat(n.depth),
        n.name,
        n.local_position.x,
        n.local_position.y,
        n.local_position.z,
        n.world_position.x,
        n.world_position.y,
        n.world_position.z
    );
    if !comps.is_empty() {
        let _ = write!(out, " [{}]", comps.join(", "));
    }
    out.push('\n');
}

/// Build the scene of a bundle or of a text scene, with the same assembly code.
fn scene_of(input: &Input) -> Result<Scene> {
    match input {
        Input::Bundle { bundle, .. } => Scene::build(&Resolver::new(bundle)),
        Input::Text { asset, .. } => {
            let objects = asset.scene_objects();
            let refs: Vec<TextObject<'_>> = objects
                .iter()
                .map(|o| TextObject {
                    class_id: o.class_id,
                    file_id: o.file_id,
                    class_name: &o.type_name,
                    val: &o.val,
                })
                .collect();
            Scene::from_objects(&refs)
        }
    }
}

/// Run `unity-toolkit asset scene`.
pub async fn run(path: &Path, json: bool) -> Result<()> {
    let input = Input::open_async(path).await?;
    let scene = scene_of(&input)?;
    let hist = scene.depth_histogram();
    if json {
        return print_json(&json!({
            "nodeCount": scene.nodes.len(),
            "rootCount": scene.roots.len(),
            "orphanCount": scene.orphans.len(),
            "depthHistogram": hist.iter().map(|&(d, n)| json!([d, n])).collect::<Vec<_>>(),
            "roots": scene.roots.iter().map(|&r| node_json(&scene, r)).collect::<Vec<_>>(),
        }));
    }
    let mut out = String::new();
    for &r in &scene.roots {
        for i in scene.descendants(r) {
            line(&scene.nodes[i], &mut out);
        }
    }
    eprint!("{out}");
    eprintln!(
        "# {} nodes, {} roots, {} orphans",
        scene.nodes.len(),
        scene.roots.len(),
        scene.orphans.len()
    );
    let h: Vec<String> = hist.iter().map(|(d, n)| format!("{d}:{n}")).collect();
    eprintln!("# depth histogram: {}", h.join(" "));
    Ok(())
}
