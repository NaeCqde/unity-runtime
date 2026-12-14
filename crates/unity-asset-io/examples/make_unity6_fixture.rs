//! Trims a real Unity 6 bundle down to its SerializedFile metadata, for the committed
//! fixture in `tests/data/unity6-hana-types.vrca`.
//!
//! Usage: `cargo run -p unity-asset-io --example make_unity6_fixture -- <bundle> <out>`
//!
//! The source is a 200.2 MiB avatar `.vrca` (UnityFS v8, header engine version
//! `6000.0.67f1-DWR`, block table at the end, 1 SerializedFile of 42 types and 5143 objects,
//! its own SerializedFile header saying `2022.3.22f1` — the container was repacked by a
//! 6000.0 editor). The output keeps the container header, the SerializedFile header and all
//! 42 type trees, and drops every object row and the `.resS` / `.resource` nodes.
//!
//! What that leaves is structural metadata only — Unity's own type trees and the header
//! layout — with no mesh, texture or animation bytes, so the fixture carries none of the
//! avatar asset itself. `tests/unity6.rs` runs it.

use anyhow::{Context, Result};
use std::path::Path;
use unity_asset_io::{Bundle, WriteOptions};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output] = args.as_slice() else {
        anyhow::bail!("usage: make_unity6_fixture <bundle> <out>");
    };
    let mut bundle = Bundle::open(Path::new(input))?;
    let mut removed = 0usize;
    for index in 0..bundle.files().len() {
        let path_ids: Vec<i64> = bundle.files()[index]
            .objects()
            .iter()
            .map(|o| o.path_id)
            .collect();
        // Removing the rows without walking the objects: the bodies are not decoded, every
        // `PPtr` in the bundle pointed at an object that is gone anyway.
        if let Some(file) = bundle.file_mut(index) {
            removed += file.remove(&path_ids);
        }
    }
    let dropped = bundle.remove_resource_nodes(|_| true);
    let options = WriteOptions::like(&bundle);
    let out = Path::new(output);
    bundle
        .write(out, &options)
        .with_context(|| format!("writing {}", out.display()))?;
    println!(
        "{} objects and {dropped} resource nodes dropped, wrote {} bytes to {}",
        removed,
        std::fs::metadata(out)?.len(),
        out.display()
    );
    Ok(())
}
