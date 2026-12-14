//! `unity-toolkit asset anims`: AnimationClips with their bindings and curve stores.

use crate::asset::input::Input;
use crate::asset::output::print_json;
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use unity_asset_io::class_ids;
use unity_asset_model::classes::animation_clip::AnimationClip;
use unity_asset_model::classes::ids;
use unity_asset_model::scene::Scene;
use unity_asset_model::Resolver;

fn clip_json(
    clip: &AnimationClip,
    path_id: i64,
    hashes: &std::collections::HashMap<u32, String>,
) -> Value {
    let mut classes: BTreeMap<String, usize> = BTreeMap::new();
    let (mut resolved, mut unresolved) = (0usize, 0usize);
    let bindings: Vec<Value> = clip
        .binding
        .bindings
        .iter()
        .map(|b| {
            let class = class_ids::class_name(b.type_id)
                .map_or_else(|| b.type_id.to_string(), str::to_owned);
            *classes.entry(class.clone()).or_default() += 1;
            let path = hashes.get(&b.path);
            if path.is_some() || b.path == 0 {
                resolved += 1;
            } else {
                unresolved += 1;
            }
            json!({
                "pathHash": b.path,
                "path": path,
                "attribute": b.attribute,
                "classId": b.type_id,
                "class": class,
                "isPPtrCurve": b.is_pptr_curve,
            })
        })
        .collect();
    let c = &clip.muscle.clip;
    let frames = c.streamed.frames().map(|f| f.len()).ok();
    json!({
        "name": clip.name,
        "pathId": path_id,
        "legacy": clip.legacy,
        "sampleRate": clip.sample_rate,
        "startTime": clip.muscle.start_time,
        "stopTime": clip.muscle.stop_time,
        "length": clip.muscle.stop_time - clip.muscle.start_time,
        "bindingCount": bindings.len(),
        "bindingClasses": classes,
        "resolvedBindings": resolved,
        "unresolvedBindings": unresolved,
        "streamed": { "curveCount": c.streamed.curve_count, "words": c.streamed.data.len(), "frames": frames },
        "dense": { "curveCount": c.dense.curve_count, "frameCount": c.dense.frame_count, "sampleRate": c.dense.sample_rate },
        "constant": { "valueCount": c.constant.data.len() },
        "legacyCurves": clip.legacy_curve_counts().into_iter().collect::<BTreeMap<_, _>>(),
        "bindings": bindings,
    })
}

/// Run `unity-toolkit asset anims`.
pub async fn run(path: &Path, json: bool) -> Result<()> {
    let input = Input::open_async(path).await?;
    let bundle = input.bundle()?;
    let resolver = Resolver::new(bundle);
    let scene = Scene::build(&resolver)?;
    let hashes = scene.path_hashes();
    let mut entries = Vec::new();
    for o in resolver.of_class(ids::ANIMATION_CLIP) {
        let clip: AnimationClip = o.typed()?;
        entries.push(clip_json(&clip, o.path_id(), &hashes));
    }
    if json {
        return print_json(&json!({ "clipCount": entries.len(), "clips": entries }));
    }
    for e in &entries {
        eprintln!(
            "{}  {:.2}s  bindings={} (unresolved {})  streamed={} dense={} constant={}",
            e["name"].as_str().unwrap_or(""),
            e["length"].as_f64().unwrap_or(0.0),
            e["bindingCount"],
            e["unresolvedBindings"],
            e["streamed"]["curveCount"],
            e["dense"]["curveCount"],
            e["constant"]["valueCount"],
        );
    }
    eprintln!("# {} clips", entries.len());
    Ok(())
}
