//! Unity asset GUIDs: 32 lowercase hexadecimal characters.

use anyhow::{bail, Result};
use std::fmt;
use std::str::FromStr;

/// A Unity GUID in its text form (`0123456789abcdef0123456789abcdef`).
///
/// Only lowercase hex is accepted, because that is all Unity writes; accepting upper case
/// would hide mistakes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Guid([u8; 32]);

impl Guid {
    /// Parse a GUID: exactly 32 characters of `[0-9a-f]`.
    pub fn parse(text: &str) -> Result<Guid> {
        let b = text.as_bytes();
        if b.len() != 32 || !b.iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
            bail!("invalid guid {text:?}: expected 32 lowercase hex characters");
        }
        let mut a = [0u8; 32];
        a.copy_from_slice(b);
        Ok(Guid(a))
    }

    /// Build a GUID from the first 16 bytes of a digest, shaped like a version-4 UUID
    /// (version nibble `4`, variant nibble `8..b`), so derived GUIDs look like random ones.
    pub fn from_digest(digest: &[u8; 32]) -> Guid {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let mut a = [0u8; 32];
        for (i, b) in bytes.iter().enumerate() {
            a[i * 2] = HEX[usize::from(b >> 4)];
            a[i * 2 + 1] = HEX[usize::from(b & 15)];
        }
        Guid(a)
    }

    /// The 32 hex characters.
    pub fn as_str(&self) -> &str {
        // The bytes are ASCII hex by construction; the fallback is unreachable.
        std::str::from_utf8(&self.0).unwrap_or("")
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Guid {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Guid> {
        Guid::parse(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn parse_and_display() {
        assert_eq!(Guid::parse(G).unwrap().to_string(), G);
        assert!(Guid::parse(&G[..31]).is_err());
        assert!(Guid::parse(&G.to_uppercase()).is_err());
        assert!(Guid::parse(&format!("{G}\n")).is_err());
    }

    #[test]
    fn digest_is_v4_shaped() {
        let g = Guid::from_digest(&[0xff; 32]);
        let s = g.as_str();
        assert_eq!(s.len(), 32);
        assert_eq!(&s[12..13], "4");
        assert!(matches!(&s[16..17], "8" | "9" | "a" | "b"));
        assert!(Guid::parse(s).is_ok());
    }
}
