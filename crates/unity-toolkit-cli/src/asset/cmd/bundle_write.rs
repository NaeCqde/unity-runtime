//! `unity-toolkit asset bundle write` and `unity-toolkit asset bundle roundtrip`: repack a bundle, check the repack.

use crate::asset::cli;
use crate::asset::output::{human_size, print_json};
use crate::asset::write;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;
use unity_asset_io::lzma::LzmaSettings;
use unity_asset_io::sha256::sha256_hex;
use unity_asset_io::{Bundle, Compression, WriteOptions};

/// Parse `none|lz4|lzma`.
pub fn parse_compression(name: &str) -> Result<Compression> {
    match name.to_ascii_lowercase().as_str() {
        "none" => Ok(Compression::None),
        "lz4" => Ok(Compression::Lz4),
        "lz4hc" => Ok(Compression::Lz4Hc),
        "lzma" => Ok(Compression::Lzma),
        other => bail!("unknown compression {other:?}; use none, lz4, lz4hc or lzma"),
    }
}

pub fn compression_name(c: Compression) -> &'static str {
    match c {
        Compression::None => "none",
        Compression::Lz4 => "lz4",
        Compression::Lz4Hc => "lz4hc",
        Compression::Lzma => "lzma",
    }
}

/// Repack `bundle` on this thread, telling the runtime it is busy.
///
/// [`Bundle::to_bytes`] compresses blocks on its own threads, so it cannot move to
/// `spawn_blocking`; [`tokio::task::block_in_place`] lets the other tasks keep running.
fn repack(bundle: &Bundle, options: &WriteOptions) -> Result<Vec<u8>> {
    tokio::task::block_in_place(|| bundle.to_bytes(options))
}

/// Fresh options: every block is recompressed with `compression`.
///
/// `--preset` and `--block-size` override the defaults; `inherit_lzma_dict` stays on, so a
/// rewritten block keeps the window the source was encoded with unless the caller asks.
fn plain(compression: Compression) -> WriteOptions {
    WriteOptions {
        compression,
        reuse_blocks: false,
        ..WriteOptions::default()
    }
}

fn options(args: &cli::BundleWriteArgs, compression: Compression) -> WriteOptions {
    let mut options = plain(compression);
    if let Some(preset) = args.preset {
        options.lzma = LzmaSettings::new(preset, options.lzma.dict_size);
    }
    if let Some(size) = args.block_size {
        options.block_size = size;
    }
    options
}

fn node_table(bundle: &Bundle) -> Vec<Value> {
    bundle
        .nodes()
        .iter()
        .map(|n| {
            json!({
                "path": n.path,
                "flags": n.flags,
                "offset": n.offset,
                "size": n.size,
                "sha256": sha256_hex(bundle.node_bytes(n).unwrap_or(&[])),
            })
        })
        .collect()
}

fn block_summary(bundle: &Bundle) -> Value {
    let blocks = bundle.blocks();
    json!({
        "count": blocks.len(),
        "compression": blocks.first().map_or("none", |b| {
            Compression::from_flags(u32::from(b.flags)).map_or("unknown", compression_name)
        }),
        "compressedBytes": blocks.iter().map(|b| u64::from(b.compressed_size)).sum::<u64>(),
        "uncompressedBytes": blocks.iter().map(|b| u64::from(b.uncompressed_size)).sum::<u64>(),
    })
}

/// Run `unity-toolkit asset bundle write`.
pub async fn run(args: &cli::BundleWriteArgs, json: bool) -> Result<()> {
    let input: &Path = &args.input;
    let output: &Path = &args.output;
    let compression = parse_compression(&args.compression)?;
    let options = options(args, compression);
    let destination = write::destination(output, json)?;
    // Read once into memory: `-` (stdin) and pipes have no length to stat and no offset to
    // return to, and the input hash must cover exactly the bytes that were parsed.
    let raw = crate::asset::input::bytes_async(input).await?;
    let bundle = Bundle::from_vec(raw.clone())?;
    let bytes = repack(&bundle, &options)?;
    let report = write::write_bytes(&destination, &bytes, None)?;
    let in_len = raw.len() as u64;
    let (in_sha, out_sha) = (sha256_hex(&raw), sha256_hex(&bytes));
    let written = Bundle::from_bytes(&bytes)?;
    if json {
        return print_json(&json!({
            "input": {"path": input.display().to_string(), "size": in_len, "sha256": in_sha,
                      "blocks": block_summary(&bundle)},
            "output": {"path": output.display().to_string(), "size": bytes.len(), "sha256": out_sha,
                       "compression": compression_name(compression), "blocks": block_summary(&written)},
            "nodes": node_table(&written),
            "write": report.to_json(),
        }));
    }
    eprintln!(
        "{output_label}: {}",
        report.human(),
        output_label = output.display()
    );
    eprintln!(
        "{} -> {}: {} -> {} ({})",
        input.display(),
        output.display(),
        human_size(in_len),
        human_size(bytes.len() as u64),
        compression_name(compression)
    );
    for n in written.nodes() {
        eprintln!(
            "  {:<8} flags {:<2} {:>10}  {}",
            n.offset,
            n.flags,
            human_size(n.size),
            n.path
        );
    }
    eprintln!("input  sha256 {in_sha}\noutput sha256 {out_sha}");
    Ok(())
}

/// Run `unity-toolkit asset bundle roundtrip`: read, write, read again, compare nodes and objects.
pub async fn roundtrip(input: &Path, compression: &str, json: bool) -> Result<()> {
    let compression = parse_compression(compression)?;
    let raw = crate::asset::input::bytes_async(input).await?;
    let bundle = Bundle::from_vec(raw.clone())?;
    let identical_file = repack(&bundle, &WriteOptions::like(&bundle))? == raw;
    let bytes = repack(&bundle, &plain(compression))?;
    let again = Bundle::from_bytes(&bytes)?;
    let same_twice = repack(&again, &plain(compression))? == bytes;
    let mut nodes = Vec::new();
    for (a, b) in bundle.nodes().iter().zip(again.nodes()) {
        let (x, y) = (bundle.node_bytes(a), again.node_bytes(b));
        nodes.push((
            a.path.clone(),
            a.path == b.path && a.flags == b.flags && a.size == b.size && x == y,
        ));
    }
    let nodes_ok = bundle.nodes().len() == again.nodes().len() && nodes.iter().all(|n| n.1);
    let (mut objects, mut differing) = (0usize, 0usize);
    for (fa, fb) in bundle.files().iter().zip(again.files()) {
        for (oa, ob) in fa.objects().iter().zip(fb.objects()) {
            objects += 1;
            let same = oa.path_id == ob.path_id
                && match (fa.read_object(oa), fb.read_object(ob)) {
                    (Ok(x), Ok(y)) => x.identical(&y),
                    _ => false,
                };
            differing += usize::from(!same);
        }
    }
    let objects_ok = differing == 0 && bundle.files().len() == again.files().len();
    let ok = nodes_ok && objects_ok && same_twice;
    if json {
        print_json(&json!({
            "ok": ok,
            "compression": compression_name(compression),
            "wholeFileIdenticalWithOriginalSettings": identical_file,
            "idempotent": same_twice,
            "nodes": nodes.iter().map(|(p, s)| json!({"path": p, "identical": s})).collect::<Vec<_>>(),
            "objects": {"count": objects, "differing": differing},
            "inputSize": raw.len(),
            "outputSize": bytes.len(),
        }))?;
    } else {
        for (p, s) in &nodes {
            eprintln!("node {} {p}", if *s { "same     " } else { "DIFFERENT" });
        }
        eprintln!("objects: {objects} compared, {differing} differing");
        eprintln!("idempotent: {same_twice}; whole-file identical with original settings: {identical_file}");
        eprintln!("{}", if ok { "OK" } else { "FAILED" });
    }
    if !ok {
        bail!("round trip is not exact");
    }
    Ok(())
}
