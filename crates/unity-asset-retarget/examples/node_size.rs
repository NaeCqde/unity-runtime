//! Print the re-serialized size of each SerializedFile of a bundle (debug aid).
use std::path::PathBuf;
fn main() -> anyhow::Result<()> {
    let Some(path) = std::env::args().nth(1).map(PathBuf::from) else {
        anyhow::bail!("usage: node_size <bundle>");
    };
    let bundle = unity_asset_io::Bundle::open(&path)?;
    for (i, file) in bundle.files().iter().enumerate() {
        let bytes = file.to_bytes()?;
        let declared = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        let meta = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        let data_offset = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        println!(
            "file {i}: version {} to_bytes {} meta {} declared {} data_offset {}",
            file.version(),
            bytes.len(),
            meta,
            declared,
            data_offset
        );
    }
    Ok(())
}
