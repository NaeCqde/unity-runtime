//! Merging one package into another, reporting every GUID whose content differs.
//!
//! A merge never silently overwrites: same GUID with the same `asset` bytes and `pathname`
//! is a no-op, different content is a conflict that is left as it was, and GUIDs only in
//! the other package are added.
//!
//! ```
//! use unity_asset_package::{AssetEntry, Guid, Meta, Package};
//! let g = Guid::parse("0123456789abcdef0123456789abcdef").unwrap();
//! let mut here = Package::new();
//! let mut there = Package::new();
//! there
//!     .add_asset(
//!         g,
//!         AssetEntry {
//!             asset_bytes: Some(b"%YAML 1.1\n".to_vec()),
//!             meta: Meta::prefab(&g),
//!             pathname: "Assets/a.prefab".into(),
//!             preview: None,
//!         },
//!     )
//!     .unwrap();
//! let report = here.merge(&there).unwrap();
//! assert_eq!(report.added, vec![g]);
//! assert!(report.conflicts.is_empty());
//! ```

use crate::guid::Guid;
use crate::package::{AssetEntry, Package};
use anyhow::{bail, Result};

/// What [`Package::merge`] did with the GUIDs of the other package. GUIDs that exist only
/// in `self` are not mentioned.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeReport {
    /// GUIDs that only the other package had, in GUID order; now in `self`.
    pub added: Vec<Guid>,
    /// GUIDs both packages had with identical `asset` bytes and `pathname`, in GUID order.
    pub unchanged: Vec<Guid>,
    /// GUIDs both packages had with different content, in GUID order; `self` kept its entry.
    pub conflicts: Vec<MergeConflict>,
}

/// One GUID that a merge could not take over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeConflict {
    /// The GUID both packages had.
    pub guid: Guid,
    /// The pathname `self` has for it (the other package's is in [`Self::reason`] when it
    /// differs).
    pub pathname: String,
    /// Why it is a conflict, e.g. `asset bytes differ`.
    pub reason: String,
}

impl Package {
    /// Add every GUID of `other` that `self` does not have. Nothing is overwritten: a GUID
    /// with different `asset` bytes or `pathname` is reported as a conflict. The merge is
    /// validated first, so an error leaves `self` unchanged.
    pub fn merge(&mut self, other: &Package) -> Result<MergeReport> {
        let mut report = MergeReport::default();
        let mut incoming: Vec<(Guid, &AssetEntry)> = Vec::new();
        for (guid, theirs) in other.entries() {
            let Some(mine) = self.entries.get(guid) else {
                if let Some(meta_guid) = theirs.meta.guid() {
                    if meta_guid != *guid {
                        bail!(
                            "cannot merge {guid}: the meta of {:?} names guid {meta_guid}",
                            theirs.pathname
                        );
                    }
                }
                incoming.push((*guid, theirs));
                continue;
            };
            let same_asset = mine.asset_bytes == theirs.asset_bytes;
            let same_path = mine.pathname == theirs.pathname;
            if same_asset && same_path {
                report.unchanged.push(*guid);
                continue;
            }
            let mut reasons = Vec::new();
            if !same_asset {
                reasons.push("asset bytes differ".to_owned());
            }
            if !same_path {
                reasons.push(format!(
                    "pathname differs: {:?} here, {:?} there",
                    mine.pathname, theirs.pathname
                ));
            }
            report.conflicts.push(MergeConflict {
                guid: *guid,
                pathname: mine.pathname.clone(),
                reason: reasons.join("; "),
            });
        }
        for (guid, entry) in incoming {
            self.insert_entry(guid, entry.clone());
            report.added.push(guid);
        }
        Ok(report)
    }
}
