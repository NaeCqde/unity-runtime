//! `unity-toolkit asset formats`: a histogram of Texture2D dimensions, formats and mip counts.

use super::all_objects;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::texture_formats;
use anyhow::{bail, Result};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use unity_asset_io::Reader;

const TEXTURE2D: i32 = 28;

/// Run `unity-toolkit asset formats` (JSON only).
pub async fn run(path: &Path) -> Result<()> {
    let input = Input::open_async(path).await?;
    let bundle = input.bundle()?;
    let mut hist: BTreeMap<(i64, i64, i64, i64), usize> = BTreeMap::new();
    let mut total = 0usize;
    let mut failures = Vec::new();
    for (f, o) in all_objects(bundle).filter(|(_, o)| o.class_id == TEXTURE2D) {
        total += 1;
        // Everything the histogram needs comes before the pixel data; stop reading there.
        let read = (|| {
            let tree = f
                .type_tree_of(o)
                .ok_or_else(|| anyhow::anyhow!("no type tree"))?;
            let body = f
                .object_bytes(o)
                .ok_or_else(|| anyhow::anyhow!("object outside file"))?;
            tree.read_until(&mut Reader::new(body), "m_MipCount")
        })();
        match read {
            Ok(v) => {
                let n = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(-1);
                *hist
                    .entry((
                        n("m_Width"),
                        n("m_Height"),
                        n("m_TextureFormat"),
                        n("m_MipCount"),
                    ))
                    .or_default() += 1;
            }
            Err(e) => failures.push(format!("{} object {}: {e:#}", f.node_name(), o.path_id)),
        }
    }
    let mut rows: Vec<_> = hist.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let entries: Vec<_> = rows
        .iter()
        .map(|((w, h, fmt, mips), count)| {
            json!({
                "width": w,
                "height": h,
                "format": fmt,
                "formatName": texture_formats::name(*fmt),
                "mipCount": mips,
                "count": count,
            })
        })
        .collect();
    print_json(&json!({
        "bundle": path.display().to_string(),
        "textures": total,
        "distinct": entries.len(),
        "histogram": entries,
        "failures": failures,
    }))?;
    if !failures.is_empty() {
        bail!("{} Texture2D object(s) failed to parse", failures.len());
    }
    Ok(())
}
