//! Deterministic GUIDs and collision-free, sanitised `Assets/...` pathnames.

use std::collections::BTreeSet;
use unity_asset_io::sha256::sha256;
use unity_asset_package::Guid;

/// The GUID of an exported asset: a v4-shaped GUID derived from
/// `sha256(bundle name 00 class 00 key)`, so repeated runs give identical GUIDs.
///
/// `key` is the decimal path id of the asset's main object (the root Transform for a
/// prefab) or, for folders, the folder's pathname.
pub fn derive_guid(bundle_name: &str, class: &str, key: &str) -> Guid {
    let mut data = Vec::new();
    for part in [bundle_name, class, key] {
        data.extend_from_slice(part.as_bytes());
        data.push(0);
    }
    Guid::from_digest(&sha256(&data))
}

/// Replace characters that are illegal in file names (or special to Unity) with `_`
/// and trim blanks and dots from both ends. May return an empty string.
pub fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{0}'..='\u{1f}' => '_',
            c => c,
        })
        .collect();
    cleaned
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_owned()
}

/// Hands out unique pathnames (compared case-insensitively, like macOS and Windows do).
#[derive(Default)]
pub struct PathAllocator {
    taken: BTreeSet<String>,
}

impl PathAllocator {
    /// Allocate `<dir>/<name>.<ext>`; every segment of `dir` and `name` is sanitised,
    /// and an empty segment or name becomes `id`/`_`. On a collision `_<id>` is appended,
    /// and then `_<id>_<n>` until the path is free.
    pub fn alloc(&mut self, dir: &str, name: &str, id: i64, ext: &str) -> String {
        let dir: String = dir
            .split('/')
            .map(|segment| match sanitize(segment) {
                s if s.is_empty() => "_".to_owned(),
                s => s,
            })
            .collect::<Vec<_>>()
            .join("/");
        let base = match sanitize(name) {
            s if s.is_empty() => id.to_string(),
            s => s,
        };
        let make = |stem: &str| match ext {
            "" => format!("{dir}/{stem}"),
            e => format!("{dir}/{stem}.{e}"),
        };
        let mut path = make(&base);
        let mut n = 0u32;
        while !self.taken.insert(path.to_lowercase()) {
            path = match n {
                0 => make(&format!("{base}_{id}")),
                n => make(&format!("{base}_{id}_{n}")),
            };
            n += 1;
        }
        path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_replaces_and_trims() {
        assert_eq!(sanitize(" a/b:c*d?.. "), "a_b_c_d_");
        assert_eq!(sanitize("..."), "");
        assert_eq!(sanitize("Ünï cödé"), "Ünï cödé");
    }

    #[test]
    fn collisions_get_the_id_and_ignore_case() {
        let mut a = PathAllocator::default();
        assert_eq!(a.alloc("Assets/x", "Foo", 1, "mat"), "Assets/x/Foo.mat");
        assert_eq!(a.alloc("Assets/x", "foo", 2, "mat"), "Assets/x/foo_2.mat");
        assert_eq!(a.alloc("Assets/x", "foo", 2, "mat"), "Assets/x/foo_2_1.mat");
        assert_eq!(a.alloc("Assets/x", "", -7, "png"), "Assets/x/-7.png");
    }

    #[test]
    fn a_traversing_directory_cannot_escape_assets() {
        let mut a = PathAllocator::default();
        assert_eq!(
            a.alloc("Assets/x/../../etc", "passwd", 1, "mat"),
            "Assets/x/_/_/etc/passwd.mat"
        );
        assert_eq!(a.alloc("Assets//x", "n", 1, "asset"), "Assets/_/x/n.asset");
    }

    #[test]
    fn guid_is_stable_and_depends_on_every_part() {
        let g = derive_guid("b", "Mesh", "42");
        assert_eq!(g, derive_guid("b", "Mesh", "42"));
        assert_ne!(g, derive_guid("c", "Mesh", "42"));
        assert_ne!(g, derive_guid("b", "Material", "42"));
        assert_ne!(g, derive_guid("b", "Mesh", "43"));
    }
}
