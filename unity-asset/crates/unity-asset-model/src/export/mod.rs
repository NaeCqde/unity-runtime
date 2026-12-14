//! Export of typed assets: meshes as neutral JSON and OBJ/MTL, textures as PNG, materials
//! as JSON with resolved texture file names.

pub mod material;
pub mod mesh;
pub mod obj;
pub mod texture;

/// A file-system safe version of an asset name (path separators and control characters
/// become `_`; empty names become `unnamed`).
pub fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = s.trim().trim_matches('.').to_owned();
    if s.is_empty() {
        "unnamed".to_owned()
    } else {
        s
    }
}

/// The stable file stem used for an exported asset: `<safe name>_<path id as 16 hex>`.
pub fn file_stem(name: &str, path_id: i64) -> String {
    format!("{}_{:016x}", safe_name(name), path_id as u64)
}
