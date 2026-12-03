//! Streamed `AudioClip` (class 83) → the audio file it holds, plus its `AudioImporter` meta.
//!
//! A bundle keeps a clip's samples in the streamed `m_Resource` slice of a `.resource`
//! node, in the container FMOD wrote for the platform (an `FSB5` bank for VRChat bundles).
//! The container's leading magic decides what the file is called: `OggS` → `.ogg`,
//! `RIFF`/`WAVE` → `.wav` (both are imported by Unity as an `AudioClip`), `FSB5` → `.fsb`
//! (written unchanged, but Unity cannot import it — see [`Clip::note`]), and the ID3/MPEG
//! and ADTS/ADIF headers → `.mp3`/`.aac`.
//!
//! The bytes are never re-encoded: the export is deterministic and lossless.

use anyhow::{bail, Result};
use unity_asset_io::Val;
use unity_asset_model::{Object, Resolver};
use unity_asset_package::{Guid, Meta};

/// Name of the file the clip is written to, decided by the container's magic.
pub const OGG: &str = "ogg";
/// See [`OGG`].
pub const WAV: &str = "wav";
/// FMOD sample bank: a container Unity does not read.
pub const FSB: &str = "fsb";
/// LAME/MPEG audio.
pub const MP3: &str = "mp3";
/// ADTS/ADIF AAC.
pub const AAC: &str = "aac";
/// Anything else: the bytes are kept, the extension says nothing is known about them.
pub const UNKNOWN: &str = "bin";

/// A remark about a container Unity cannot import.
pub const FSB_NOTE: &str =
    "FMOD FSB5 bank: written unchanged, Unity cannot import .fsb (convert it to .ogg or .wav)";

/// The setup a clip's `AudioImporter` needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    /// `m_Frequency`.
    pub frequency: i32,
    /// `m_PreloadAudioData`.
    pub preload: bool,
    /// `m_LoadInBackground`.
    pub background: bool,
    /// `m_Legacy3D`.
    pub legacy_3d: bool,
}

/// An extracted clip: the audio file and what the importer should be told.
pub struct Clip {
    /// The file contents, exactly as stored in the bundle.
    pub bytes: Vec<u8>,
    /// Extension without the dot, one of [`OGG`], [`WAV`], [`FSB`], [`MP3`], [`AAC`],
    /// [`UNKNOWN`].
    pub ext: &'static str,
    /// Set when Unity cannot import the file as it is.
    pub note: Option<&'static str>,
    /// Importer settings taken from the clip.
    pub info: Info,
}

/// Extract the clip `obj`: its streamed samples and the importer settings.
pub fn build(resolver: &Resolver<'_>, obj: &Object<'_>) -> Result<Clip> {
    let v = obj.read()?;
    let source = v
        .dig(&["m_Resource", "m_Source"])
        .and_then(Val::as_str)
        .unwrap_or_default();
    let offset = v
        .dig(&["m_Resource", "m_Offset"])
        .and_then(Val::as_i64)
        .unwrap_or(0);
    let size = v
        .dig(&["m_Resource", "m_Size"])
        .and_then(Val::as_i64)
        .unwrap_or(0);
    if size <= 0 {
        bail!("clip has no streamed data (m_Resource.m_Size is {size})");
    }
    let resource = resolver
        .resource(source)
        .ok_or_else(|| anyhow::anyhow!("resource `{source}` is not in the bundle"))?;
    let start = usize::try_from(offset)?;
    let end = start
        .checked_add(usize::try_from(size)?)
        .filter(|e| *e <= resource.len())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "clip slice {start}..{} lies outside `{source}` ({} bytes)",
                start + size as usize,
                resource.len()
            )
        })?;
    let bytes = resource[start..end].to_vec();
    let ext = detect(&bytes);
    Ok(Clip {
        bytes,
        ext,
        note: note(ext),
        info: Info {
            frequency: int(&v, "m_Frequency", 44_100),
            preload: flag(&v, "m_PreloadAudioData", true),
            background: flag(&v, "m_LoadInBackground", false),
            legacy_3d: flag(&v, "m_Legacy3D", true),
        },
    })
}

/// The extension of the container `bytes` starts with, by its magic.
pub fn detect(bytes: &[u8]) -> &'static str {
    let head = &bytes[..bytes.len().min(16)];
    if head.starts_with(b"OggS") {
        OGG
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WAVE") {
        WAV
    } else if head.starts_with(b"FSB5") || head.starts_with(b"FSB4") {
        FSB
    } else if head.starts_with(b"ID3") || mpeg_sync(head) {
        MP3
    } else if head.starts_with(b"ADIF") || adts(head) {
        AAC
    } else {
        UNKNOWN
    }
}

/// Why Unity cannot import the container, when it cannot.
pub fn note(ext: &str) -> Option<&'static str> {
    match ext {
        FSB => Some(FSB_NOTE),
        UNKNOWN => Some("unrecognized audio container: written unchanged, Unity cannot import it"),
        _ => None,
    }
}

/// An MPEG audio frame: `0xFF` then three sync bits, a version and a non-zero layer
/// (layer `00` is reserved, which is how an ADTS header starts).
fn mpeg_sync(head: &[u8]) -> bool {
    matches!(head, [0xFF, b, ..] if b & 0xE0 == 0xE0 && b & 0x06 != 0)
}

fn adts(head: &[u8]) -> bool {
    matches!(head, [0xFF, b, ..] if b & 0xF6 == 0xF0)
}

/// `AudioImporter` meta for the extracted file, with the clip's own rate and load flags.
pub fn meta(guid: &Guid, info: &Info) -> Meta {
    let b = |v: bool| i32::from(v);
    let tail = "  userData: \n  assetBundleName: \n  assetBundleVariant: \n";
    Meta::from_text(format!(
        concat!(
            "fileFormatVersion: 2\n",
            "guid: {guid}\n",
            "AudioImporter:\n",
            "  externalObjects: {{}}\n",
            "  serializedVersion: 12\n",
            "  defaultSettings:\n",
            "    serializedVersion: 2\n",
            "    loadType: 0\n",
            "    sampleRateSetting: 0\n",
            "    sampleRateOverride: {rate}\n",
            "    compressionFormat: 1\n",
            "    quality: 1\n",
            "    conversionMode: 0\n",
            "  platformSettingOverrides: {{}}\n",
            "  forceToMono: 0\n",
            "  normalize: 1\n",
            "  preloadAudioData: {preload}\n",
            "  loadInBackground: {background}\n",
            "  ambisonic: 0\n",
            "  3D: {legacy_3d}\n",
            "{}",
        ),
        tail,
        guid = guid,
        rate = info.frequency,
        preload = b(info.preload),
        background = b(info.background),
        legacy_3d = b(info.legacy_3d),
    ))
}

fn int(v: &Val, key: &str, default: i32) -> i32 {
    v.get(key)
        .and_then(Val::as_i64)
        .and_then(|x| i32::try_from(x).ok())
        .unwrap_or(default)
}

fn flag(v: &Val, key: &str, default: bool) -> bool {
    v.get(key).and_then(Val::as_bool).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> Guid {
        Guid::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    #[test]
    fn magic_decides_the_extension() {
        assert_eq!(detect(b"OggS\0\x02\0\0"), OGG);
        assert_eq!(detect(b"RIFF\x24\x08\0\0WAVEfmt "), WAV);
        assert_eq!(detect(b"FSB5\x01\0\0\0"), FSB);
        assert_eq!(detect(b"ID3\x04\0\0\0\0\0\0"), MP3);
        assert_eq!(detect(&[0xFF, 0xFB, 0x90, 0x00]), MP3);
        assert_eq!(detect(&[0xFF, 0xF1, 0x50, 0x00]), AAC);
        assert_eq!(detect(b"RIFFxxxxAVI "), UNKNOWN);
        assert_eq!(detect(b""), UNKNOWN);
        assert_eq!(detect(b"junk"), UNKNOWN);
    }

    #[test]
    fn only_the_containers_unity_cannot_read_carry_a_note() {
        assert_eq!(note(OGG), None);
        assert_eq!(note(WAV), None);
        assert_eq!(note(MP3), None);
        assert_eq!(note(FSB), Some(FSB_NOTE));
        assert!(note(UNKNOWN).is_some());
    }

    #[test]
    fn importer_is_an_audio_importer_with_the_clips_rate() {
        let info = Info {
            frequency: 48_000,
            preload: true,
            background: false,
            legacy_3d: true,
        };
        let m = meta(&g(), &info);
        assert_eq!(m.importer_name(), Some("AudioImporter"));
        assert_eq!(m.guid(), Some(g()));
        assert!(m.text().contains("  serializedVersion: 12\n"));
        assert!(m.text().contains("    sampleRateOverride: 48000\n"));
        assert!(m
            .text()
            .contains("  preloadAudioData: 1\n  loadInBackground: 0\n"));
        assert!(m.text().ends_with("assetBundleVariant: \n"));
    }
}
