//! `unity-toolkit asset package`: restore a bundle as a `.unitypackage`, and optionally as a project tree.

use crate::asset::input::Input;
use crate::asset::output::{human_size, print_json};
use crate::asset::write::write_regular;
use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use unity_asset_io::sha256::sha256_hex;
use unity_asset_package::Package;
use unity_asset_restore::{Options, RefMap};

/// Fixed file id of a `.shader` main object.
const SHADER_FILE_ID: i64 = 4_800_000;
/// Fixed file id of a `.cs` (MonoScript) main object.
const SCRIPT_FILE_ID: i64 = 11_500_000;
/// Longest a file name (extension excluded) may become, in bytes.
///
/// APFS and ext4 refuse a single name over 255 bytes, and a project tree also carries
/// `<name>.<ext>.meta` next to `<name>.<ext>`; 200 leaves room for the extension and `.meta`.
const MAX_STEM_BYTES: usize = 200;
/// Bytes of the uniqueness suffix appended to a shortened name: `~` plus eight hex digits.
const SUFFIX_BYTES: usize = 9;

/// File and byte count of a written project tree.
struct ProjectStats {
    files: usize,
    bytes: u64,
}

/// Shorten a file name (extension excluded) that the file system would refuse.
///
/// A protection tool can write a whole value list into an asset name, and such a name cannot be
/// a file name on macOS (`File name too long`, os error 63). The cut is made on a UTF-8 boundary,
/// and the first eight hex digits of the SHA-256 of the original name are appended: names that
/// share a prefix (the usual case — they differ only past the cut) must not land in one file.
fn shorten_stem(stem: &str) -> Option<String> {
    if stem.len() <= MAX_STEM_BYTES {
        return None;
    }
    let mut end = MAX_STEM_BYTES - SUFFIX_BYTES;
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    let hash = sha256_hex(stem.as_bytes());
    Some(format!("{}~{}", &stem[..end], &hash[..8]))
}

/// Rewrite a package `pathname` so its file name fits the file system, if it does not already.
///
/// Only the last component is touched: the folder keeps its name, the extension is kept (Unity
/// picks the importer by it), and the `.meta` sibling is built from the result by the caller, as
/// Unity requires `<file>.meta`.
fn shorten_pathname(pathname: &str) -> Option<String> {
    let (dir, name) = match pathname.rfind('/') {
        Some(i) => pathname.split_at(i + 1),
        None => ("", pathname),
    };
    let name_path = Path::new(name);
    let stem = name_path.file_stem()?.to_str()?;
    let short = shorten_stem(stem)?;
    Some(match name_path.extension().and_then(|e| e.to_str()) {
        Some(ext) => format!("{dir}{short}.{ext}"),
        None => format!("{dir}{short}"),
    })
}

/// Read a reference map given on the command line.
fn ref_map(path: &Path, file_id: i64) -> Result<RefMap> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    RefMap::from_json(&text, file_id).with_context(|| path.display().to_string())
}

/// Write the project tree (`<dir>/Assets/...` with `.meta` files) of a package.
fn write_assets_dir(pkg: &Package, dir: &Path) -> Result<ProjectStats> {
    let mut stats = ProjectStats { files: 0, bytes: 0 };
    // Names shortened for the file system, for one warning. A bundle from a protection tool has
    // hundreds of them, so the whole list would drown the report; the first one shows the shape
    // of the problem and the count says how widespread it is.
    let mut shortened: Vec<(String, String)> = Vec::new();
    for (_, e) in pkg.entries() {
        // The archive keeps the original `pathname` (a tar entry has no 255-byte name limit and
        // the package should stay what the author produced), but the tree is written to a real
        // file system, so there the name is shortened. Only the tree can hit this limit.
        let pathname = match shorten_pathname(&e.pathname) {
            Some(short) => {
                shortened.push((e.pathname.clone(), short.clone()));
                short
            }
            None => e.pathname.clone(),
        };
        let target = dir.join(&pathname);
        let meta = dir.join(format!("{pathname}.meta"));
        match &e.asset_bytes {
            Some(b) => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("creating {}", parent.display()))?;
                }
                std::fs::write(&target, b)
                    .with_context(|| format!("writing {}", target.display()))?;
                stats.files += 1;
                stats.bytes += b.len() as u64;
            }
            None => std::fs::create_dir_all(&target)
                .with_context(|| format!("creating {}", target.display()))?,
        }
        let text = e.meta.text();
        std::fs::write(&meta, text).with_context(|| format!("writing {}", meta.display()))?;
        stats.files += 1;
        stats.bytes += text.len() as u64;
    }
    if let Some((original, short)) = shortened.first() {
        let head: String = original.chars().take(40).collect();
        eprintln!("warning: name too long for the file system, shortened: {head}… -> {short}");
        if shortened.len() > 1 {
            eprintln!(
                "warning: {} names were shortened for the file system",
                shortened.len()
            );
        }
    }
    Ok(stats)
}

/// Run `unity-toolkit asset package`.
pub async fn run(
    bundle: &Path,
    out: Option<&Path>,
    assets_dir: Option<&Path>,
    shader_map: Option<&Path>,
    script_map: Option<&Path>,
    keep_rejected: bool,
    json: bool,
) -> Result<()> {
    if out.is_some_and(|p| p.as_os_str() == "-") {
        bail!("`--out -` is not supported: a .unitypackage is binary, and standard output carries the report");
    }
    let input = Input::open_async(bundle).await?;
    let b = input.bundle()?;
    let name = bundle
        .file_stem()
        .map_or_else(|| "bundle".to_owned(), |s| s.to_string_lossy().into_owned());

    // The tables shipped with the crate: a bundle names its shaders and scripts, and these are
    // the GUIDs those names have in a Unity project. Maps on the command line layer over them.
    let mut shaders = RefMap::bundled_shaders()?;
    let mut scripts = RefMap::bundled_scripts()?;
    if let Some(p) = shader_map {
        shaders.extend(ref_map(p, SHADER_FILE_ID)?);
    }
    if let Some(p) = script_map {
        scripts.extend(ref_map(p, SCRIPT_FILE_ID)?);
    }
    let exported = unity_asset_restore::export(
        b,
        &name,
        &Options {
            shaders,
            scripts,
            keep_rejected,
        },
    )?;

    let bytes = exported.package.to_bytes()?;
    let default = PathBuf::from(format!("{name}.unitypackage"));
    let dest = out.unwrap_or(&default);
    write_regular(dest, &bytes)?;

    let project = match assets_dir {
        Some(dir) => Some((dir, write_assets_dir(&exported.package, dir)?)),
        None => None,
    };
    let report = &exported.report;
    let (total, in_prefab, as_asset, rejected) = report.totals();

    if json {
        let mut doc = report.to_json();
        doc["archive"] = json!({
            "path": dest.display().to_string(),
            "bytes": bytes.len(),
            "entries": exported.package.len(),
            "sha256": sha256_hex(&bytes),
        });
        if let Some((dir, stats)) = &project {
            doc["projectDir"] = json!({
                "path": dir.display().to_string(),
                "files": stats.files,
                "bytes": stats.bytes,
            });
        }
        print_json(&doc)?;
    } else {
        eprintln!(
            "wrote {} ({}), {} entries",
            dest.display(),
            human_size(bytes.len() as u64),
            exported.package.len()
        );
        eprintln!(
            "objects {total}: {in_prefab} in prefabs, {as_asset} as assets, {rejected} rejected"
        );
        for (class, c) in &report.classes {
            eprintln!(
                "  {class:<22} total {:>5}  prefab {:>5}  asset {:>5}  rejected {:>5}",
                c.total, c.in_prefab, c.as_asset, c.rejected
            );
        }
        eprintln!(
            "unresolved: {} missing shaders, {} unresolved scripts, {} dropped reference kinds",
            report.missing_shaders.len(),
            report.unresolved_scripts.len(),
            report.dropped_refs.len()
        );
        if let Some((dir, stats)) = &project {
            eprintln!(
                "wrote {} files ({}) to {}",
                stats.files,
                human_size(stats.bytes),
                dir.display()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{shorten_pathname, shorten_stem, write_assets_dir, MAX_STEM_BYTES};
    use unity_asset_package::{AssetEntry, Guid, Meta, Package};

    /// A name of the shape a protection tool leaves behind: a fixed prefix and a long value list.
    fn long_name(extra: &str) -> String {
        format!(
            "AAP_ VF_ybmcoKAY_Frotting_Others_LegacyLengthSample_{}{extra}",
            "x".repeat(300)
        )
    }

    #[test]
    fn a_short_name_is_left_alone() {
        assert!(shorten_stem("Idle").is_none());
        assert!(shorten_stem("AAP_ VF_ybmcoKAY_Frotting_Others").is_none());
        assert!(shorten_pathname("Assets/Avatar/AnimationClip/Idle.anim").is_none());
    }

    #[test]
    fn a_long_name_fits_the_limit_and_keeps_its_extension() {
        let name = long_name("");
        let short = shorten_pathname(&format!("Assets/Avatar/AnimationClip/{name}.anim"))
            .expect("shortened");
        assert!(
            short.starts_with("Assets/Avatar/AnimationClip/AAP_ VF_"),
            "{short}"
        );
        assert!(short.ends_with(".anim"), "{short}");
        let stem = short
            .rsplit('/')
            .next()
            .and_then(|n| n.strip_suffix(".anim"))
            .expect("name");
        assert!(stem.len() <= MAX_STEM_BYTES, "{} bytes: {stem}", stem.len());
        // Unity は `<file>.meta` を求めるので、切り詰めた名前に `.meta` を足した長さも名前の上限に収まること。
        assert!(format!("{stem}.anim.meta").len() <= 255);
    }

    #[test]
    fn the_cut_never_splits_a_character() {
        // 200 バイト目が 3 バイト文字の途中に落ちる名前。
        let name = format!("{}{}", "あ".repeat(67), "x".repeat(500));
        let short = shorten_stem(&name).expect("shortened");
        assert!(std::str::from_utf8(short.as_bytes()).is_ok());
        assert!(short.len() <= MAX_STEM_BYTES, "{} bytes", short.len());
        assert!(short.starts_with("あ"), "{short}");
    }

    #[test]
    fn names_that_share_a_prefix_stay_distinct() {
        let a = shorten_stem(&long_name("A")).expect("shortened");
        let b = shorten_stem(&long_name("B")).expect("shortened");
        assert_ne!(a, b);
        // 同じ名前は何度切り詰めても同じ結果になること(ハッシュは元の名前から取る)。
        assert_eq!(a, shorten_stem(&long_name("A")).expect("shortened"));
    }

    #[test]
    fn a_long_name_is_written_with_a_matching_meta() {
        let dir =
            std::env::temp_dir().join(format!("unity-package-longname-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let name = long_name("");
        let pathname = format!("Assets/Avatar/AnimationClip/{name}.anim");
        let guid = Guid::parse("0123456789abcdef0123456789abcdef").expect("guid");
        let mut pkg = Package::new();
        pkg.add_asset(
            guid,
            AssetEntry {
                asset_bytes: Some(b"%YAML 1.1\n".to_vec()),
                meta: Meta::prefab(&guid),
                pathname,
                preview: None,
            },
        )
        .expect("add");

        let stats = write_assets_dir(&pkg, &dir).expect("write tree");
        assert_eq!(stats.files, 2);

        let folder = dir.join("Assets/Avatar/AnimationClip");
        let mut written: Vec<String> = std::fs::read_dir(&folder)
            .expect("read dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        written.sort();
        assert_eq!(written.len(), 2, "{written:?}");
        // 本体 `<name>~<hash>.anim` と、その名前に `.meta` を足した 1 つだけが書かれていること。
        let short = written.iter().find(|n| n.ends_with(".anim")).expect("body");
        assert_eq!(written[1], format!("{short}.meta"));
        assert!(short.len() <= MAX_STEM_BYTES + ".anim".len(), "{short}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
