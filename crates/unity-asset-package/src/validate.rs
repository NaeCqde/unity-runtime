//! Structural validation: [`Package::problems`] and the pathname rules used by the mutation
//! API.

use crate::package::Package;
use anyhow::{bail, Result};
use std::collections::BTreeSet;

impl Package {
    /// Everything that is wrong with the package, one line each: first the irregularities
    /// found while reading (in archive order), then the structural checks in GUID order
    /// (meta GUID differs from the directory, wrong `fileFormatVersion`, no importer,
    /// pathname outside `Assets/`, duplicate pathnames, a folder with an `asset` file or a
    /// file asset without one). Empty means nothing was found.
    pub fn problems(&self) -> Vec<String> {
        let mut out = self.read_problems.clone();
        out.extend(structural_problems(self));
        out
    }
}

/// The rules for a `pathname`: a non-empty `Assets/...` path with forward slashes and no
/// relative or empty segment.
pub(crate) fn validate_pathname(pathname: &str) -> Result<()> {
    if pathname.is_empty() {
        bail!("pathname is empty");
    }
    if pathname.contains('\\') {
        bail!("pathname {pathname:?} contains a backslash; use forward slashes");
    }
    if pathname.contains('\n') || pathname.contains('\r') {
        bail!("pathname {pathname:?} contains a line break");
    }
    if !pathname.starts_with("Assets/") {
        bail!("pathname {pathname:?} does not start with Assets/");
    }
    if pathname.ends_with('/') {
        bail!("pathname {pathname:?} ends with a slash");
    }
    if pathname
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        bail!("pathname {pathname:?} has an empty or relative path segment");
    }
    Ok(())
}

fn structural_problems(p: &Package) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (guid, e) in &p.entries {
        if e.meta.guid().as_ref() != Some(guid) {
            out.push(format!("{guid}: meta guid does not match the directory"));
        }
        if e.meta.file_format_version() != Some(2) {
            out.push(format!("{guid}: fileFormatVersion is not 2"));
        }
        if e.meta.importer().is_none() {
            out.push(format!("{guid}: meta has no importer block"));
        }
        if !e.pathname.starts_with("Assets/") {
            out.push(format!(
                "{guid}: pathname {:?} does not start with Assets/",
                e.pathname
            ));
        }
        if !seen.insert(e.pathname.as_str()) {
            out.push(format!("{guid}: duplicate pathname {:?}", e.pathname));
        }
        match (e.meta.is_folder(), &e.asset_bytes) {
            (true, Some(_)) => out.push(format!("{guid}: folder has an asset file")),
            (false, None) => out.push(format!("{guid}: asset file is missing")),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pathname_rules() {
        assert!(validate_pathname("Assets/a.prefab").is_ok());
        assert!(validate_pathname("Assets/Foo/bar.png").is_ok());
        for bad in [
            "",
            "Assets",
            "Assets/",
            "Other/a.prefab",
            "Assets\\a.prefab",
            "Assets/a/\r\n",
            "Assets/a.prefab\nAssets/b.prefab",
            "Assets//a.prefab",
            "Assets/./a.prefab",
            "Assets/../a.prefab",
            "Assets/a/",
        ] {
            assert!(validate_pathname(bad).is_err(), "{bad:?} was accepted");
        }
    }
}
