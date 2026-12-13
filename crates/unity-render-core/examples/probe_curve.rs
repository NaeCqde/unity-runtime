//! Probe: confirm the binding→curve mapping and the coefficient layout of a Unity
//! AnimationClip's streamed/dense/constant curve data, so unity-render's anim.rs decoder can be
//! written against the real structs instead of guessed.
//!
//! For every clip that drives at least one Transform attribute (1=pos, 2=rot, 3=scale) it prints:
//! the binding count, the streamed/dense/constant curve counts, and the first few streamed frames
//! with each key's curve index and all four coefficients.

use unity_asset_io::Bundle;
use unity_asset_model::classes::animation_clip::AnimationClip;
use unity_asset_model::classes::ids;
use unity_asset_model::object::Resolver;

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .expect("usage: probe_curve <file.vrca>");
    let bytes = std::fs::read(&path)?;
    let bundle = Bundle::from_bytes(&bytes)?;
    let resolver = Resolver::new(&bundle);

    let clips = resolver.of_class(ids::ANIMATION_CLIP);
    println!("clips: {}", clips.len());
    let mut shown = 0;
    for obj in clips.iter() {
        let clip: AnimationClip = obj.typed()?;
        let bindings = &clip.binding.bindings;
        let has_transform = bindings
            .iter()
            .any(|b| matches!(b.attribute, 1..=3) && b.script.is_null());
        if !has_transform {
            continue;
        }
        shown += 1;
        if shown > 6 {
            break;
        }
        let mc = &clip.muscle;
        println!(
            "\n== clip {:?} start={} stop={} bindings={} ==\n   streamed: curve_count={} data_words={}\n   dense: curve_count={} frame_count={} sample_rate={} begin={} samples={}\n   constant: data_words={}",
            clip.name,
            mc.start_time,
            mc.stop_time,
            bindings.len(),
            mc.clip.streamed.curve_count,
            mc.clip.streamed.data.len(),
            mc.clip.dense.curve_count,
            mc.clip.dense.frame_count,
            mc.clip.dense.sample_rate,
            mc.clip.dense.begin_time,
            mc.clip.dense.samples.len(),
            mc.clip.constant.data.len(),
        );
        // Binding table: path hash, attribute, script, typeID, customType.
        for (i, b) in bindings.iter().enumerate() {
            println!(
                "   binding[{i}]: path={} attr={} script_file={} script_path={} typeID={} customType={} pptr={}",
                b.path, b.attribute, b.script.file_id, b.script.path_id, b.type_id, b.custom_type, b.is_pptr_curve
            );
        }
        // First few streamed frames with curve index + coefficients.
        if let Ok(frames) = mc.clip.streamed.frames() {
            println!("   streamed frames: {}", frames.len());
            for (fi, f) in frames.iter().take(3).enumerate() {
                println!("   frame[{fi}] t={}", f.time);
                for (ki, k) in f.keys.iter().take(8).enumerate() {
                    println!(
                        "     key[{ki}]: curve={} coeff=[{}, {}, {}, {}]",
                        k.curve, k.coeff[0], k.coeff[1], k.coeff[2], k.coeff[3]
                    );
                }
            }
        }
        // Dense samples layout: first few values.
        if !mc.clip.dense.samples.is_empty() {
            println!(
                "   dense samples (first 12): {:?}",
                &mc.clip.dense.samples[..mc.clip.dense.samples.len().min(12)]
            );
        }
        if !mc.clip.constant.data.is_empty() {
            println!(
                "   constant data (first 12): {:?}",
                &mc.clip.constant.data[..mc.clip.constant.data.len().min(12)]
            );
        }
    }
    Ok(())
}
