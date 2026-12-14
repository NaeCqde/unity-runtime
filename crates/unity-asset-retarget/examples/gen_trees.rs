//! Regenerates `data/trees/<version>/<class id>.bin` from one 2019.4 and one 2022.3 bundle
//! built by the editors from the same fixtures.
//!
//! Usage: `cargo run --release -p unity-asset-retarget --example gen_trees -- <2019 bundle> <2022 bundle>`
//!
//! Each file is the 16-byte old type hash followed by the type-tree blob as the editor
//! wrote it. Only the classes the rule table converts are exported.

use anyhow::{bail, Context, Result};
use std::path::Path;
use unity_asset_io::Bundle;
use unity_asset_retarget::rules;

fn export(bundle: &Path, dir: &Path) -> Result<()> {
    let bundle = Bundle::open(bundle)?;
    let file = bundle
        .files()
        .first()
        .context("bundle has no SerializedFile")?;
    std::fs::create_dir_all(dir)?;
    for class_id in rules::measured_classes() {
        let Some(t) = file.types().iter().find(|t| t.class_id == class_id) else {
            bail!("class {class_id} is missing from {}", dir.display());
        };
        let mut out = t.old_type_hash.to_vec();
        out.extend_from_slice(&t.tree_bytes);
        std::fs::write(dir.join(format!("{class_id}.bin")), out)?;
        println!(
            "{}: class {class_id} ({} bytes)",
            dir.display(),
            t.tree_bytes.len()
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, b19, b22] = args.as_slice() else {
        bail!("usage: gen_trees <2019 bundle> <2022 bundle>");
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/trees");
    export(Path::new(b19), &root.join("2019"))?;
    export(Path::new(b22), &root.join("2022"))
}
