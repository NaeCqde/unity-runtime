//! The two Unity streams this crate converts between and their container constants.

use anyhow::{bail, Result};
use std::fmt;
use unity_asset_io::Bundle;

/// UnityFS flag: align the first data block to 16 bytes (set by the 2022.3 editor only).
pub const FLAG_DATA_PADDED: u32 = 0x200;

/// A supported Unity version stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Version {
    /// Unity 2019.4 LTS (measured with 2019.4.31f1).
    V2019,
    /// Unity 2022.3 LTS (measured with 2022.3.22f1).
    V2022,
}

impl Version {
    /// Parse `2019.4`, `2019`, `2022.3` or `2022`.
    pub fn parse(text: &str) -> Result<Version> {
        match text.trim() {
            "2019" | "2019.4" => Ok(Version::V2019),
            "2022" | "2022.3" => Ok(Version::V2022),
            other => bail!(
                "unsupported Unity version `{other}`: use 2019.4 or 2022.3 (Unity 6 / 6000.0 \
                 bundles are read and written, but no retargeting rules have been measured for them)"
            ),
        }
    }

    /// Short label, `2019.4` or `2022.3`.
    pub fn label(self) -> &'static str {
        match self {
            Version::V2019 => "2019.4",
            Version::V2022 => "2022.3",
        }
    }

    /// The full editor version written into converted files (the measured editors).
    pub fn unity_version(self) -> &'static str {
        match self {
            Version::V2019 => "2019.4.31f1",
            Version::V2022 => "2022.3.22f1",
        }
    }

    /// SerializedFile format version.
    pub fn serialized_version(self) -> i32 {
        match self {
            Version::V2019 => 21,
            Version::V2022 => 22,
        }
    }

    /// UnityFS container format version.
    pub fn bundle_format(self) -> u32 {
        match self {
            Version::V2019 => 7,
            Version::V2022 => 8,
        }
    }

    /// Whether bundles of this version set [`FLAG_DATA_PADDED`].
    pub fn pads_data(self) -> bool {
        self == Version::V2022
    }

    /// The other stream.
    pub fn other(self) -> Version {
        match self {
            Version::V2019 => Version::V2022,
            Version::V2022 => Version::V2019,
        }
    }

    /// Directory name of the embedded type-tree snapshots.
    pub fn data_dir(self) -> &'static str {
        match self {
            Version::V2019 => "2019",
            Version::V2022 => "2022",
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Header flags of `flags` as they must look in a bundle of version `to`.
pub fn retarget_flags(flags: u32, to: Version) -> u32 {
    if to.pads_data() {
        flags | FLAG_DATA_PADDED
    } else {
        flags & !FLAG_DATA_PADDED
    }
}

/// Which stream a version string such as `2022.3.22f1` belongs to.
pub fn from_unity_string(text: &str) -> Option<Version> {
    if text.starts_with("2019.4") {
        Some(Version::V2019)
    } else if text.starts_with("2022.3") {
        Some(Version::V2022)
    } else {
        None
    }
}

/// The version stream a bundle was written by: the engine string of its first
/// SerializedFile, else its SerializedFile format version.
pub fn identify(bundle: &Bundle) -> Result<Version> {
    let Some(file) = bundle.files().first() else {
        bail!("the bundle has no SerializedFile");
    };
    if let Some(v) = from_unity_string(file.unity_version()) {
        return Ok(v);
    }
    match file.version() {
        21 => Ok(Version::V2019),
        22 => Ok(Version::V2022),
        n if n >= unity_asset_io::version::TYPETREE_HASHED
            || unity_asset_io::version::is_unity_6(file.unity_version()) =>
        {
            bail!(
                "Unity 6 source: Unity `{}`, SerializedFile version {n}. Reading and writing it \
                 is supported, but retargeting to or from 2019.4/2022.3 has no measured rules \
                 yet, so nothing was converted",
                file.unity_version()
            )
        }
        n => bail!(
            "unsupported source: Unity `{}`, SerializedFile version {n} (only 2019.4 and 2022.3)",
            file.unity_version()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_labels() {
        assert_eq!(Version::parse("2019.4").ok(), Some(Version::V2019));
        assert_eq!(Version::parse("2022").ok(), Some(Version::V2022));
        assert!(Version::parse("2021.3").is_err());
    }

    #[test]
    fn flags_follow_the_target() {
        assert_eq!(retarget_flags(0x243, Version::V2019), 0x43);
        assert_eq!(retarget_flags(0x43, Version::V2022), 0x243);
    }
}
