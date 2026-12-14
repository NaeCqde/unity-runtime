fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(&path)?;
    let b = unity_asset_io::Bundle::from_bytes_unparsed(&bytes)?;
    let node = &b.nodes()[0];
    let nb = b.node_bytes(node).expect("node bytes");
    println!("node0 decompressed len {}", nb.len());
    println!("first 96 bytes hex:");
    for row in nb[..96.min(nb.len())].chunks(16) {
        let hex: Vec<String> = row.iter().map(|x| format!("{x:02x}")).collect();
        let asc: String = row
            .iter()
            .map(|&x| if x.is_ascii_graphic() { x as char } else { '.' })
            .collect();
        println!("  {:02x?}", hex.join(" "));
        println!("      |{}|", asc);
    }
    // version fields
    let meta = u32::from_be_bytes([nb[0], nb[1], nb[2], nb[3]]);
    let decl = u32::from_be_bytes([nb[4], nb[5], nb[6], nb[7]]);
    let ver = i32::from_be_bytes([nb[8], nb[9], nb[10], nb[11]]);
    let doff = u32::from_be_bytes([nb[12], nb[13], nb[14], nb[15]]);
    println!(
        "meta={} decl={} version={} data_offset={} endian={}",
        meta, decl, ver, doff, nb[16]
    );
    Ok(())
}
