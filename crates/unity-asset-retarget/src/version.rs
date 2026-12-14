//! The Unity streams this crate converts between and their container constants.

use crate::rule::Dir;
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
    /// Unity 6000.0 LTS (measured with 6000.0.67f1).
    V6000,
}

impl Version {
    /// Parse `2019.4`, `2019`, `2022.3`, `2022`, `6000.0`, `6000` or `6`.
    pub fn parse(text: &str) -> Result<Version> {
        match text.trim() {
            "2019" | "2019.4" => Ok(Version::V2019),
            "2022" | "2022.3" => Ok(Version::V2022),
            "6" | "6000" | "6000.0" => Ok(Version::V6000),
            other => bail!(
                "unsupported Unity version `{other}`: use 2019.4, 2022.3 or 6000.0 (the three \
                 streams this crate has measured data for)"
            ),
        }
    }

    /// Short label, `2019.4`, `2022.3` or `6000.0`.
    pub fn label(self) -> &'static str {
        match self {
            Version::V2019 => "2019.4",
            Version::V2022 => "2022.3",
            Version::V6000 => "6000.0",
        }
    }

    /// The full editor version written into converted files (the measured editors).
    pub fn unity_version(self) -> &'static str {
        match self {
            Version::V2019 => "2019.4.31f1",
            Version::V2022 => "2022.3.22f1",
            Version::V6000 => "6000.0.67f1",
        }
    }

    /// SerializedFile format version.
    pub fn serialized_version(self) -> i32 {
        match self {
            Version::V2019 => 21,
            Version::V2022 => 22,
            Version::V6000 => 22,
        }
    }

    /// UnityFS container format version.
    pub fn bundle_format(self) -> u32 {
        match self {
            Version::V2019 => 7,
            Version::V2022 => 8,
            Version::V6000 => 8,
        }
    }

    /// Whether bundles of this version set [`FLAG_DATA_PADDED`].
    pub fn pads_data(self) -> bool {
        self != Version::V2019
    }

    /// The other stream (2019.4 and 2022.3 are the pair this crate calls "other").
    pub fn other(self) -> Version {
        match self {
            Version::V2019 => Version::V2022,
            Version::V2022 => Version::V2019,
            Version::V6000 => Version::V2022,
        }
    }

    /// Directory name of the embedded type-tree snapshots.
    pub fn data_dir(self) -> &'static str {
        match self {
            Version::V2019 => "2019",
            Version::V2022 => "2022",
            Version::V6000 => "6000",
        }
    }
}

/// One retargeting step: two adjacent streams whose differences were measured.
///
/// The versions form a chain `2019.4 → 2022.3 → 6000.0`; a conversion is one step along it
/// (a jump over the middle is refused, the two steps are made one after the other).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// 2019.4 → 2022.3.
    Up19,
    /// 2022.3 → 2019.4.
    Down19,
    /// 2022.3 → 6000.0.
    Up6,
    /// 6000.0 → 2022.3.
    Down6,
}

impl Step {
    /// The step between two different versions.
    pub fn between(from: Version, to: Version) -> Result<Step> {
        Ok(match (from, to) {
            (Version::V2019, Version::V2022) => Step::Up19,
            (Version::V2022, Version::V2019) => Step::Down19,
            (Version::V2022, Version::V6000) => Step::Up6,
            (Version::V6000, Version::V2022) => Step::Down6,
            (a, b) if a == b => bail!("{} to {} is not a step", a.label(), b.label()),
            (a, b) => bail!(
                "{} to {} spans two steps: retarget to {} first, then to {}",
                a.label(),
                b.label(),
                Version::V2022.label(),
                b.label()
            ),
        })
    }

    /// The source version.
    pub fn from(self) -> Version {
        match self {
            Step::Up19 => Version::V2019,
            Step::Down19 => Version::V2022,
            Step::Up6 => Version::V2022,
            Step::Down6 => Version::V6000,
        }
    }

    /// The target version.
    pub fn to(self) -> Version {
        match self {
            Step::Up19 => Version::V2022,
            Step::Down19 => Version::V2019,
            Step::Up6 => Version::V6000,
            Step::Down6 => Version::V2022,
        }
    }

    /// The rule-table direction, for the steps the 2019.4 ↔ 2022.3 table covers.
    pub fn dir(self) -> Option<Dir> {
        match self {
            Step::Up19 => Some(Dir::Up),
            Step::Down19 => Some(Dir::Down),
            Step::Up6 | Step::Down6 => None,
        }
    }

    /// `2019.4 -> 2022.3` style label.
    pub fn label(self) -> &'static str {
        match self {
            Step::Up19 => "2019.4 -> 2022.3",
            Step::Down19 => "2022.3 -> 2019.4",
            Step::Up6 => "2022.3 -> 6000.0",
            Step::Down6 => "6000.0 -> 2022.3",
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
    } else if unity_asset_io::version::is_unity_6(text) {
        Some(Version::V6000)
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
    if unity_asset_io::version::is_unity_6(file.unity_version()) {
        return Ok(Version::V6000);
    }
    match file.version() {
        21 => Ok(Version::V2019),
        // 22 is the format of both 2020.1 – 2022.3 and 6000.0; without an engine string the
        // older stream is the safer reading, and `check` reports the mismatch.
        22 => Ok(Version::V2022),
        n if n >= unity_asset_io::version::TYPETREE_HASHED => bail!(
            "SerializedFile version {n} (Unity `{}`) is newer than the measured streams: the \
             read path handles it, but no type trees or rules have been measured for it",
            file.unity_version()
        ),
        n => bail!(
            "unsupported source: Unity `{}`, SerializedFile version {n} (only 2019.4, 2022.3 and \
             6000.0)",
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
        assert_eq!(Version::parse("6000.0").ok(), Some(Version::V6000));
        assert_eq!(Version::parse("6").ok(), Some(Version::V6000));
        assert!(Version::parse("2021.3").is_err());
        assert!(Version::parse("6000.1").is_err());
    }

    #[test]
    fn steps_are_adjacent() {
        assert_eq!(
            Step::between(Version::V2022, Version::V6000).ok(),
            Some(Step::Up6)
        );
        assert_eq!(Step::Up6.dir(), None);
        assert_eq!(Step::Up19.dir(), Some(Dir::Up));
        assert!(Step::between(Version::V2019, Version::V6000).is_err());
    }

    #[test]
    fn flags_follow_the_target() {
        assert_eq!(retarget_flags(0x243, Version::V2019), 0x43);
        assert_eq!(retarget_flags(0x43, Version::V2022), 0x243);
    }
}
