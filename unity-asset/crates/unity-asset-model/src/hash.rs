//! The path/name hash Unity uses in `m_TOS`, animation bindings and animator controllers.
//!
//! It is the plain zlib CRC-32 of the UTF-8 bytes.

/// CRC-32 (IEEE, reflected, init/xorout `0xffff_ffff`) of `s`.
pub fn crc32(s: &str) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in s.as_bytes() {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::crc32;

    #[test]
    fn known_vectors() {
        assert_eq!(crc32(""), 0);
        assert_eq!(crc32("123456789"), 0xcbf4_3926);
        assert_eq!(
            crc32("Armature/Hips/Spine/Chest/Neck/Head/Eye.L"),
            3_237_624_151
        );
    }
}
