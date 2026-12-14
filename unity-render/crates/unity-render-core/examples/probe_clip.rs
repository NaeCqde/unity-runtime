//! Probe: scan every AnimationClip of a .vrca, find the one with the most Transform (typeID=4)
//! bindings, and dump its full binding + curve structure to reverse-engineer the
//! attribute→property mapping and the curve→binding layout.

use std::collections::HashMap;
use unity_asset_io::Bundle;
use unity_asset_model::classes::animation_clip::AnimationClip;
use unity_asset_model::classes::ids;
use unity_asset_model::hash::crc32;
use unity_asset_model::object::Resolver;
use unity_asset_model::scene::Scene;

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .expect("usage: probe_clip <file.vrca>");
    let bytes = std::fs::read(&path)?;
    let bundle = Bundle::from_bytes(&bytes)?;
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver)?;

    println!("== file: {path} == nodes={}", scene.nodes.len());
    for (i, f) in bundle.files().iter().enumerate() {
        println!(
            "  file {i}: node={} ver={} unity={} type_trees={}",
            f.node_name(),
            f.version(),
            f.unity_version(),
            f.has_type_trees()
        );
    }

    let hashes = scene.path_hashes();
    let clips = resolver.of_class(ids::ANIMATION_CLIP);
    println!("clips: {}", clips.len());

    // Per-clip summary table.
    println!("\n== clip summary ==");
    for obj in clips.iter() {
        let clip: AnimationClip = obj.typed()?;
        let mut hist: HashMap<u32, usize> = HashMap::new();
        for b in clip.binding.bindings.iter() {
            *hist.entry(b.attribute).or_default() += 1;
        }
        let mut hist_sorted: Vec<_> = hist.into_iter().collect();
        hist_sorted.sort_by_key(|(k, ..)| *k);
        println!(
            "  clip {:>20} name={:?} start={} stop={} bindings={} attrs={:?}",
            obj.path_id(),
            clip.name,
            clip.muscle.start_time,
            clip.muscle.stop_time,
            clip.binding.bindings.len(),
            hist_sorted
        );
    }

    // Score each clip by its number of Transform bindings.
    let mut best: Option<(usize, i64, AnimationClip)> = None;
    let mut attr_seen: HashMap<u32, usize> = HashMap::new();
    for obj in clips.iter() {
        let clip: AnimationClip = obj.typed()?;
        let n_transform = clip
            .binding
            .bindings
            .iter()
            .filter(|b| b.type_id == ids::TRANSFORM)
            .count();
        for b in clip.binding.bindings.iter() {
            if b.type_id == ids::TRANSFORM {
                *attr_seen.entry(b.attribute).or_default() += 1;
            }
        }
        if best.as_ref().is_none_or(|(n, ..)| n_transform > *n) {
            best = Some((n_transform, obj.path_id(), clip));
        }
    }
    println!("\nTransform attribute values seen across all clips: {attr_seen:?}");

    let Some((n_transform, clip_id, clip)) = best else {
        println!("no clips");
        return Ok(());
    };
    println!(
        "\n== richest clip: path_id={} name={:?} distinct_transform_attrs={} total_bindings={} ==",
        clip_id,
        clip.name,
        n_transform,
        clip.binding.bindings.len()
    );
    println!(
        "   legacy={} compressed={} sample_rate={} wrap={}",
        clip.legacy, clip.compressed, clip.sample_rate, clip.wrap_mode
    );
    println!(
        "   muscle start={} stop={} index_array_len={}",
        clip.muscle.start_time,
        clip.muscle.stop_time,
        clip.muscle.index_array.len()
    );
    println!(
        "   index_array (first 40): {:?}",
        &clip.muscle.index_array[..40.min(clip.muscle.index_array.len())]
    );

    // All bindings, with resolved anim_path.
    println!("\n   -- bindings --");
    for (i, b) in clip.binding.bindings.iter().enumerate() {
        let resolved = hashes
            .get(&b.path)
            .cloned()
            .unwrap_or_else(|| format!("?({:#010x})", b.path));
        println!(
            "   [{i}] path={:#010x} attr={:#010x}({}) typeID={} customType={} pptr={} script={} -> {}",
            b.path, b.attribute, b.attribute, b.type_id, b.custom_type, b.is_pptr_curve, b.script.path_id, resolved
        );
    }

    // Curve stores.
    let m = &clip.muscle;
    let sc = &m.clip.streamed;
    println!(
        "\n   streamed: curve_count={} data_words={}",
        sc.curve_count,
        sc.data.len()
    );
    if let Ok(frames) = sc.frames() {
        println!("   streamed frames={}", frames.len());
        for (fi, fr) in frames.iter().enumerate().take(4) {
            println!("     frame {fi} t={} keys={}", fr.time, fr.keys.len());
            for k in fr.keys.iter().take(8) {
                println!(
                    "       curve={} coeff=[{:.4}, {:.4}, {:.4}, {:.4}]",
                    k.curve, k.coeff[0], k.coeff[1], k.coeff[2], k.coeff[3]
                );
            }
        }
    }
    let dc = &m.clip.dense;
    println!(
        "   dense: frame_count={} curve_count={} sample_rate={} begin={} samples={}",
        dc.frame_count,
        dc.curve_count,
        dc.sample_rate,
        dc.begin_time,
        dc.samples.len()
    );
    if dc.curve_count > 0 && dc.frame_count > 0 {
        println!("   dense samples (first row, {} curves):", dc.curve_count);
        let row = &dc.samples[..dc.curve_count as usize];
        println!("     {:?}", row);
    }
    println!("   constant: data len={}", m.clip.constant.data.len());
    println!(
        "   constant data: {:?}",
        &m.clip.constant.data[..40.min(m.clip.constant.data.len())]
    );

    // crc32 candidates for reference.
    for name in ["m_LocalPosition", "m_LocalRotation", "m_LocalScale"] {
        println!("crc32({name}) = {:#010x}", crc32(name));
    }
    Ok(())
}
