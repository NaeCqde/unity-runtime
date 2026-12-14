//! Prints what the writer chose for each bundle on the command line.
//!
//! `cargo run --release -p unity-asset-io --example probe_blocks -- <bundle>...`

use unity_asset_io::{Bundle, Compression, WriteOptions};

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: probe_blocks <bundle>...");
        return;
    }
    for path in &paths {
        let raw = match std::fs::read(path) {
            Ok(raw) => raw,
            Err(e) => {
                eprintln!("{path}: {e}");
                continue;
            }
        };
        let bundle = match Bundle::open(path) {
            Ok(bundle) => bundle,
            Err(e) => {
                eprintln!("{path}: {e}");
                continue;
            }
        };
        println!(
            "{path}: {} B, UnityFS v{}, flags {:#x}, {} block(s), {} node(s)",
            raw.len(),
            bundle.header().version,
            bundle.header().flags,
            bundle.blocks().len(),
            bundle.nodes().len()
        );
        let options = WriteOptions {
            compression: Compression::Lzma,
            block_size: 0,
            reuse_blocks: false,
            ..WriteOptions::default()
        };
        match bundle.to_bytes_report(&options) {
            Ok((bytes, report)) => println!(
                "  one LZMA block: {} B ({:.2}x source)\n  {}",
                bytes.len(),
                bytes.len() as f64 / raw.len() as f64,
                report.to_json()
            ),
            Err(e) => println!("  write failed: {e:#}"),
        }
    }
}
