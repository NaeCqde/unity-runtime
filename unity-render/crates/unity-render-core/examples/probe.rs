fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(&path)?;
    let bundle = unity_asset_io::Bundle::from_bytes(&bytes)?;
    println!(
        "unity_version={} revision={} files={}",
        bundle.header().unity_version,
        bundle.header().unity_revision,
        bundle.files().len()
    );
    for f in bundle.files() {
        println!(
            "  file {} ver={} type_trees={} objects={}",
            f.node_name(),
            f.version(),
            f.has_type_trees(),
            f.objects().len()
        );
        let counts = f.class_counts();
        for (id, n) in counts {
            println!("    class {id}: {n}");
        }
    }
    Ok(())
}
