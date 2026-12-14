//! Probe: dump the binding table, index_array and streamed keys of one AnimationClip in detail,
//! to nail the curve -> binding -> component mapping for the anim decoder.
use unity_asset_io::Bundle;
use unity_asset_model::classes::animation_clip::AnimationClip;
use unity_asset_model::classes::ids;
use unity_asset_model::scene::Scene;
use unity_asset_model::Resolver;

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .expect("usage: probe_clip_detail <file.vrca>");
    let bytes = std::fs::read(&path)?;
    let bundle = Bundle::from_bytes(&bytes)?;
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver)?;
    let path_hashes = scene.path_hashes(); // crc32(anim_path) -> anim_path

    // Find all AnimationClips.
    let clips: Vec<_> = resolver.of_class(ids::ANIMATION_CLIP);
    println!("clips={}", clips.len());

    // Pick the clip with the most bindings whose attribute is 1, 2 or 3 (Transform props).
    let mut best: Option<(usize, i64)> = None;
    for obj in &clips {
        let clip: AnimationClip = obj.typed()?;
        let n = clip
            .binding
            .bindings
            .iter()
            .filter(|b| matches!(b.attribute, 1..=3))
            .count();
        if best.is_none_or(|(bn, _)| n > bn) {
            best = Some((n, obj.path_id()));
        }
    }
    let (_, path_id) = best.expect("no clip with Transform bindings");
    let obj = clips
        .iter()
        .find(|o| o.path_id() == path_id)
        .copied()
        .expect("clip vanished");
    let clip: AnimationClip = obj.typed()?;

    println!(
        "\n== clip {:?} name={:?} start={} stop={} ==",
        path_id, clip.name, clip.muscle.start_time, clip.muscle.stop_time
    );
    println!(
        "compressed={} sample_rate={} wrap_mode={}",
        clip.compressed, clip.sample_rate, clip.wrap_mode
    );
    println!(
        "bindings={} index_array.len={}",
        clip.binding.bindings.len(),
        clip.muscle.index_array.len()
    );

    println!("\n-- binding table --");
    for (i, b) in clip.binding.bindings.iter().enumerate() {
        let anim_path = path_hashes
            .get(&b.path)
            .map(|s| s.as_str())
            .unwrap_or("<unmatched>");
        println!(
            "  [{i}] path={:>10} attribute={:<10} type_id={:<5} custom_type={:<5} pptr={}  anim_path={:?}",
            b.path, b.attribute, b.type_id, b.custom_type, b.is_pptr_curve, anim_path
        );
    }

    println!("\n-- index_array (first 40) --");
    for (i, v) in clip.muscle.index_array.iter().enumerate().take(40) {
        print!("{v} ");
        if i % 10 == 9 {
            println!();
        }
    }
    println!();

    println!(
        "\n-- index_array full (all {}) --",
        clip.muscle.index_array.len()
    );
    println!("{:?}", clip.muscle.index_array);

    // Streamed clip.
    let sc = &clip.muscle.clip.streamed;
    println!(
        "\n-- streamed clip: curve_count={} data.len={}",
        sc.curve_count,
        sc.data.len()
    );
    let frames = sc.frames()?;
    println!("frames={}", frames.len());
    for (fi, f) in frames.iter().take(4).enumerate() {
        println!("  frame {fi} time={}", f.time);
        for k in f.keys.iter().take(12) {
            println!(
                "    curve={:<6} coeff=[{:.6}, {:.6}, {:.6}, {:.6}]",
                k.curve, k.coeff[0], k.coeff[1], k.coeff[2], k.coeff[3]
            );
        }
        if f.keys.len() > 12 {
            println!("    ... ({} more keys)", f.keys.len() - 12);
        }
    }

    // Dense + constant.
    let dc = &clip.muscle.clip.dense;
    println!(
        "\n-- dense clip: frame_count={} curve_count={} sample_rate={} begin={} samples.len={}",
        dc.frame_count,
        dc.curve_count,
        dc.sample_rate,
        dc.begin_time,
        dc.samples.len()
    );
    let cc = &clip.muscle.clip.constant;
    println!("-- constant clip: data.len={}", cc.data.len());
    println!(
        "constant data (first 20): {:?}",
        cc.data.iter().take(20).collect::<Vec<_>>()
    );

    Ok(())
}
