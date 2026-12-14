fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(&path)?;
    println!("file size {}", bytes.len());
    // header magic
    println!("first 16 bytes: {:02x?}", &bytes[..16.min(bytes.len())]);
    match unity_asset_io::Bundle::from_bytes_unparsed(&bytes) {
        Ok(b) => {
            let h = b.header();
            println!(
                "header unity_version={} rev={} files_parsed={}",
                h.unity_version,
                h.unity_revision,
                b.files().len()
            );
            println!("nodes={}", b.nodes().len());
            for (i, n) in b.nodes().iter().enumerate() {
                println!(
                    "  node {i} path={} serialized={} size={}",
                    n.path,
                    n.is_serialized(),
                    n.size
                );
            }
        }
        Err(e) => println!("unparsed failed: {e:#}"),
    }
    Ok(())
}
