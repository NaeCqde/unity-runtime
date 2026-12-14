//! Exports the type trees a Unity 6000.0 editor wrote, from a real Unity 6 bundle.
//!
//! Usage: `cargo run -p unity-asset-retarget --example gen_trees6 -- <bundle> <out dir>`
//!
//! Each file is the 16-byte old type hash followed by the type-tree blob exactly as the
//! editor stored it, the same shape as `data/trees/2022/<class id>.bin`. Only Unity's own
//! classes are exported: a `MonoBehaviour` tree belongs to a script, not to the engine.

use anyhow::{Context, Result};
use std::path::Path;
use unity_asset_io::Bundle;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, dir] = args.as_slice() else {
        anyhow::bail!("usage: gen_trees6 <bundle> <out dir>");
    };
    let bundle = Bundle::open(Path::new(input))?;
    let file = bundle
        .files()
        .first()
        .context("bundle has no SerializedFile")?;
    let out = Path::new(dir);
    std::fs::create_dir_all(out)?;
    let mut total = 0usize;
    for t in file.types() {
        if t.class_id == 114 {
            continue;
        }
        let mut bytes = t.old_type_hash.to_vec();
        bytes.extend_from_slice(&t.tree_bytes);
        std::fs::write(out.join(format!("{}.bin", t.class_id)), &bytes)?;
        total += bytes.len();
        println!("class {:3} tree {} bytes", t.class_id, t.tree_bytes.len());
    }
    println!("total {total} bytes");
    Ok(())
}
