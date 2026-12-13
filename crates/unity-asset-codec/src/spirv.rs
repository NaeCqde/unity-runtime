//! SPIR-V module identification inside a Unity shader blob segment.
//!
//! A Vulkan program in a Unity bundle is (when it is stored raw) one SPIR-V module: a
//! five-word header followed by instructions, each instruction a word whose high 16 bits
//! are its length in words and whose low 16 bits are the opcode. That is all this module
//! needs to find a module embedded in a larger segment and to know where it ends, which
//! matters because a segment may carry a Unity-side prefix or trailing padding and the
//! module itself stores no total length. Decoding the instruction stream is left to a
//! real SPIR-V consumer (naga, in the renderer's real-shader path); this layer only
//! identifies and slices modules, so it stays dependency-free.
//!
//! Note that Unity may also store Vulkan programs SMOL-V-encoded instead of raw. Those
//! segments contain no SPIR-V magic and are reported by callers as unclassified; a
//! SMOL-V decoder is deliberately not part of this module yet.

/// The SPIR-V magic word, as stored little-endian at the start of a module.
pub const MAGIC: u32 = 0x0723_0203;

/// `OpEntryPoint`. A graphics/compute module worth extracting declares at least one.
const OP_ENTRY_POINT: u32 = 15;
/// `OpCapability`, the first instruction of a well-formed module.
const OP_CAPABILITY: u32 = 17;
/// The largest opcode this scan accepts. Core opcodes stay below 600; extension opcodes
/// (ray tracing, mesh shading, ...) live in the thousands. Anything far beyond that is
/// not an instruction stream but unrelated bytes that happen to follow a magic word.
const MAX_OPCODE: u32 = 10_000;
/// The largest id bound accepted. Real shader modules stay far below this; the bound is
/// attacker-controlled in a malformed blob, so it is sanity-checked, not trusted.
const MAX_BOUND: u32 = 1 << 22;

/// The five-word header of a SPIR-V module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Version word: major in bits 16..=23, minor in bits 8..=15 (1.0 is `0x0001_0000`).
    pub version: u32,
    /// The generator tool's magic number (word 2), kept for diagnostics.
    pub generator: u32,
    /// One more than the largest id used in the module (word 3).
    pub bound: u32,
    /// Reserved schema word (word 4); zero in every module Unity produces.
    pub schema: u32,
}

impl Header {
    /// `(major, minor)` of the SPIR-V version.
    pub fn version_major_minor(&self) -> (u32, u32) {
        ((self.version >> 16) & 0xff, (self.version >> 8) & 0xff)
    }
}

fn word(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The header of the module starting at `at`, when the bytes there are a plausible one.
pub fn header_at(d: &[u8], at: usize) -> Option<Header> {
    if word(d, at)? != MAGIC {
        return None;
    }
    let header = Header {
        version: word(d, at + 4)?,
        generator: word(d, at + 8)?,
        bound: word(d, at + 12)?,
        schema: word(d, at + 16)?,
    };
    let (major, minor) = header.version_major_minor();
    // SPIR-V 1.0..=1.6 covers every Vulkan shader Unity has shipped; a "version" outside
    // that, a zero/huge bound or a nonzero schema means the magic was a coincidence.
    if major != 1 || minor > 6 || header.bound == 0 || header.bound > MAX_BOUND {
        return None;
    }
    if header.schema != 0 {
        return None;
    }
    Some(header)
}

/// The byte length of the module starting at `at`, and its header, when a whole module
/// can be walked there.
///
/// Instructions are walked by their length words until the stream ends, hits padding
/// (a zero word) or stops looking like instructions. The walk only succeeds when it
/// consumed at least a capability and an entry point, so a lone magic word inside other
/// data is not mistaken for a program. When the segment holds exactly one module plus
/// trailing bytes, the returned length is the module's, not the segment's.
pub fn module_at(d: &[u8], at: usize) -> Option<(Header, usize)> {
    let header = header_at(d, at)?;
    let mut p = at + 20;
    let mut saw_capability = false;
    let mut saw_entry_point = false;
    while let Some(first) = word(d, p) {
        let words = (first >> 16) as usize;
        let opcode = first & 0xffff;
        if words == 0 || opcode > MAX_OPCODE {
            break;
        }
        let Some(end) = p.checked_add(words * 4) else {
            break;
        };
        if end > d.len() {
            // A truncated final instruction: the module is not whole, so it is not
            // extractable. (Padding after a whole module is a zero word, handled above.)
            return None;
        }
        match opcode {
            OP_CAPABILITY => saw_capability = true,
            OP_ENTRY_POINT => saw_entry_point = true,
            _ => {}
        }
        p = end;
        if p >= d.len() {
            break;
        }
    }
    if saw_capability && saw_entry_point && p > at + 20 {
        Some((header, p - at))
    } else {
        None
    }
}

/// One module found in a blob: where it sits, its header and its exact bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Module<'a> {
    /// Byte offset of the module inside the scanned slice.
    pub offset: usize,
    /// The module header.
    pub header: Header,
    /// The module bytes, exactly `header` plus its instructions.
    pub bytes: &'a [u8],
}

/// Every SPIR-V module in `d`, found by scanning 4-byte-aligned offsets for the magic.
///
/// Alignment is required: SPIR-V is a word stream, and Unity stores it word-aligned
/// inside a segment; an unaligned magic is data, not a program.
pub fn find_modules(d: &[u8]) -> Vec<Module<'_>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 20 <= d.len() {
        match module_at(d, at) {
            Some((header, len)) => {
                out.push(Module {
                    offset: at,
                    header,
                    bytes: &d[at..at + len],
                });
                at += len.div_ceil(4) * 4;
            }
            None => at += 4,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest plausible module: capability, memory model, one entry point.
    fn module_words() -> Vec<u32> {
        vec![
            MAGIC,
            0x0001_0000, // version 1.0
            0,           // generator
            8,           // bound
            0,           // schema
            (2 << 16) | OP_CAPABILITY,
            1, // Capability Shader
            (3 << 16) | 14,
            0, // MemoryModel Logical
            1, // GLSL450
            (4 << 16) | OP_ENTRY_POINT,
            5, // ExecutionModel Fragment
            4, // entry point id
            u32::from_le_bytes(*b"main"),
        ]
    }

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn finds_a_module_and_its_exact_length() {
        let m = bytes(&module_words());
        let found = find_modules(&m);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].offset, 0);
        assert_eq!(found[0].bytes, &m[..]);
        assert_eq!(found[0].header.version_major_minor(), (1, 0));
        assert_eq!(found[0].header.bound, 8);
    }

    #[test]
    fn a_module_inside_a_segment_is_sliced_out_of_its_padding() {
        let m = bytes(&module_words());
        let mut segment = vec![0xaa; 12]; // a Unity-side prefix
        segment.extend_from_slice(&m);
        segment.extend_from_slice(&[0; 16]); // trailing padding
        let found = find_modules(&segment);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].offset, 12);
        assert_eq!(found[0].bytes, &m[..]);
    }

    #[test]
    fn a_lone_magic_word_is_not_a_module() {
        let mut d = bytes(&[MAGIC, 0x0001_0000, 0, 8, 0]);
        d.extend_from_slice(&[0; 32]);
        assert!(find_modules(&d).is_empty());
        // An implausible version is rejected even with instructions after it.
        let mut words = module_words();
        words[1] = 0x0009_0000;
        assert!(find_modules(&bytes(&words)).is_empty());
    }

    #[test]
    fn a_truncated_module_is_rejected() {
        let m = bytes(&module_words());
        assert!(find_modules(&m[..m.len() - 4]).is_empty());
    }
}
