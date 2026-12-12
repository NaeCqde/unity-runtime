//! Probe: open a real .vrca and report the type-tree status and object classes per file.
use unity_asset_io::Bundle;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("usage: probe_bundle <file.vrca>");
    let bytes = std::fs::read(&path)?;
    let bundle = Bundle::from_bytes(&bytes)?;
    let h = bundle.header();
    println!(
        "file={path} size={}",
        bytes.len()
    );
    println!(
        "bundle_version={} unity_version={} unity_revision={} files={} nodes={}",
        h.version,
        h.unity_version,
        h.unity_revision,
        bundle.files().len(),
        bundle.nodes().len()
    );
    let mut total: std::collections::BTreeMap<i32, usize> = Default::default();
    for (i, f) in bundle.files().iter().enumerate() {
        println!(
            "\n-- file {i} node={} version={} unity={} type_trees={} little_endian={} objects={} externals={}",
            f.node_name(),
            f.version(),
            f.unity_version(),
            f.has_type_trees(),
            f.is_little_endian(),
            f.objects().len(),
            f.externals().len()
        );
        let counts = f.class_counts();
        for (cid, n) in &counts {
            println!("   class {cid:>4} ({}) x{n}", f.class_name(*cid));
            *total.entry(*cid).or_default() += n;
        }
    }
    println!("\n== totals per class ==");
    for (cid, n) in total {
        println!("class {cid:>4} x{n}");
    }
    Ok(())
}