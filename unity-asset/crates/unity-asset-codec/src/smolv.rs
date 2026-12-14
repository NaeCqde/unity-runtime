//! SMOL-V decoding: the compact encoding Unity applies to Vulkan SPIR-V programs.
//!
//! SMOL-V (Aras Pranckevicius, public domain / MIT; this is an independent Rust
//! implementation of the format) stores a SPIR-V module as:
//!
//! ```text
//! header:  magic word | SPIR-V version word with the SMOL-V encoding version in its
//!          top byte | generator | id bound | schema | decoded size in bytes
//! body:    one record per instruction
//! ```
//!
//! Each instruction record is a varint packing the (remapped) opcode and the
//! instruction length, followed by the operands in a per-opcode encoding: the type id
//! as a plain varint, the result id as a zigzag varint delta from the previous result
//! id, a table-driven number of leading operand ids as zigzag varint deltas from the
//! result id, and the remaining words either as varints or raw, again per opcode.
//! `OpDecorate`/`OpMemberDecorate` targets are deltas from the previous decoration
//! target, a run of `OpMemberDecorate` on one type folds into a single record, and a
//! small-component `OpVectorShuffle` becomes a compact record with the swizzle in one
//! byte. Opcodes the encoding version does not know are stored with all operands raw,
//! so newer extension instructions survive a round trip untouched.
//!
//! Two encoding versions exist. Version 1 (2020) knows opcodes up to
//! `OpGroupNonUniformQuadSwap`; version 0 knows them up to `OpModuleProcessed`.
//! Version 0 is ambiguous, though: files Unity 2017-2020 produced use the original
//! 2016-08-31 rules (no zigzag on decoration targets or most operand ids, no
//! `OpMemberDecorate` folding), while other version-0 files use the rules that
//! replaced them a day later. The header cannot tell the two apart, so decoding a
//! version-0 program tries the Unity-era rules first and falls back to the later
//! ones; a candidate is only accepted when it decodes to exactly the declared size
//! and the result walks as a SPIR-V module with every id inside the header bound,
//! which the wrong rule set essentially never manages.
//!
//! Decoding never panics on malformed input: every read is bounds-checked and every
//! size the header declares is sanity-checked before it sizes an allocation.

use crate::spirv;

/// The SMOL-V magic word, as stored little-endian at the start of a program
/// (the bytes read `LOMS`).
pub const MAGIC: u32 = 0x534d_4f4c;

/// The newest SMOL-V encoding version this decoder understands.
const MAX_ENCODING_VERSION: u8 = 1;
/// Opcodes known to encoding version 0 (`OpModuleProcessed` is 330).
const KNOWN_OPS_V0: u32 = 331;
/// Opcodes known to encoding version 1 (`OpGroupNonUniformQuadSwap` is 366).
const KNOWN_OPS_V1: u32 = 367;
/// The largest decoded program accepted. Real shader modules are far smaller; the
/// size is attacker-controlled in a malformed blob, so it is capped before use.
const MAX_DECODED_SIZE: u32 = 256 << 20;
/// The largest id bound accepted, matching [`spirv`]'s sanity limit.
const MAX_BOUND: u32 = 1 << 22;

const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;
const OP_VECTOR_SHUFFLE: u32 = 79;
/// Not a SPIR-V opcode: the compact-swizzle record SMOL-V stores in this slot.
const OP_VECTOR_SHUFFLE_COMPACT: u32 = 13;
/// `Decoration::Offset`, whose member-decoration value is delta-encoded in a fold.
const DECORATION_OFFSET: u32 = 35;

/// Per-opcode operand encoding, one packed byte per opcode below
/// [`KNOWN_OPS_V1`]: bit 0 = has result id, bit 1 = has type id, bit 2 = remaining
/// words are varints (else raw), bits 3.. = how many leading operand words are ids
/// delta-encoded from the result id. This table is part of the format: encoder and
/// decoder must agree on it exactly, which is also why a new table needs a new
/// encoding version.
#[rustfmt::skip]
const OP_DATA: [u8; KNOWN_OPS_V1 as usize] = [
    0x00,0x03,0x00,0x04,0x00,0x00,0x00,0x00,0x04,0x03,0x00,0x01,0x07,0x17,0x04,0x04,  // 0
    0x04,0x04,0x03,0x05,0x05,0x05,0x05,0x05,0x05,0x05,0x05,0x05,0x05,0x05,0x05,0x05,  // 16
    0x05,0x05,0x05,0x05,0x05,0x05,0x05,0x04,0x03,0x03,0x03,0x03,0x4b,0x07,0x03,0x03,  // 32
    0x03,0x03,0x03,0x4b,0x03,0x03,0x07,0x03,0x00,0x4b,0x03,0x07,0x03,0x0f,0x14,0x00,  // 48
    0x00,0x07,0x03,0x03,0x03,0x03,0x03,0x04,0x04,0x01,0x00,0x00,0x03,0x0f,0x17,0x17,  // 64
    0x4b,0x0f,0x17,0x0b,0x03,0x03,0x03,0x17,0x17,0x1f,0x1f,0x17,0x17,0x1f,0x1f,0x17,  // 80
    0x1f,0x1f,0x17,0x1c,0x0b,0x0b,0x0b,0x13,0x0b,0x13,0x0b,0x0b,0x03,0x0b,0x0b,0x0b,  // 96
    0x0b,0x0b,0x0b,0x0b,0x0b,0x0b,0x0b,0x0b,0x0b,0x0b,0x0b,0x0f,0x0b,0x03,0x0b,0x0b,  // 112
    0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,  // 128
    0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x03,0x0b,0x0b,0x0b,0x0b,0x0b,0x0b,  // 144
    0x0b,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x0b,0x1b,0x13,0x13,0x13,0x13,0x13,0x13,  // 160
    0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,0x13,  // 176
    0x03,0x03,0x13,0x13,0x13,0x13,0x13,0x13,0x0b,0x23,0x1b,0x1b,0x0b,0x0b,0x03,0x03,  // 192
    0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x00,0x00,0x00,0x00,0x03,0x03,  // 208
    0x18,0x10,0x03,0x03,0x00,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,  // 224
    0x03,0x03,0x03,0x03,0x03,0x03,0x14,0x0c,0x01,0x08,0x1c,0x00,0x00,0x00,0x00,0x00,  // 240
    0x00,0x00,0x03,0x03,0x00,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,  // 256
    0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x00,0x00,0x03,0x03,0x03,0x03,0x03,0x00,  // 272
    0x00,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x00,0x00,0x03,0x03,0x00,0x00,0x03,  // 288
    0x03,0x17,0x17,0x1f,0x1f,0x17,0x17,0x1f,0x1f,0x17,0x1f,0x1f,0x0b,0x00,0x03,0x00,  // 304
    0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x03,0x07,0x14,0x03,0x04,0x04,0x0f,0x0f,0x0f,  // 320
    0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,  // 336
    0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,0x0f,  // 352
];

/// How one opcode's operands are encoded; all-false/zero for unknown opcodes.
#[derive(Clone, Copy, Default)]
struct OpData {
    has_result: bool,
    has_type: bool,
    var_rest: bool,
    delta_from_result: u32,
}

fn op_data(op: u32, known_ops: u32) -> OpData {
    if op >= known_ops {
        return OpData::default();
    }
    let packed = OP_DATA[op as usize];
    OpData {
        has_result: packed & 1 != 0,
        has_type: packed & 2 != 0,
        var_rest: packed & 4 != 0,
        delta_from_result: u32::from(packed >> 3),
    }
}

/// The six-word header of a SMOL-V program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// The SPIR-V version word (encoding-version byte already stripped):
    /// major in bits 16..=23, minor in bits 8..=15.
    pub spirv_version: u32,
    /// The SMOL-V encoding version (0 or 1).
    pub encoding_version: u8,
    /// The generator tool's magic number, kept for diagnostics.
    pub generator: u32,
    /// One more than the largest id used in the module.
    pub bound: u32,
    /// Reserved schema word; zero in every module Unity produces.
    pub schema: u32,
    /// The size of the decoded SPIR-V program, in bytes.
    pub decoded_size: u32,
}

impl Header {
    /// `(major, minor)` of the SPIR-V version.
    pub fn version_major_minor(&self) -> (u32, u32) {
        (
            (self.spirv_version >> 16) & 0xff,
            (self.spirv_version >> 8) & 0xff,
        )
    }
}

fn word(d: &[u8], at: usize) -> Option<u32> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The header of the program starting at `at`, when the bytes there are a plausible
/// one. This only checks the header; [`decode_at`] validates the whole program.
pub fn header_at(d: &[u8], at: usize) -> Option<Header> {
    if word(d, at)? != MAGIC {
        return None;
    }
    let version_word = word(d, at + 4)?;
    let header = Header {
        spirv_version: version_word & 0x00ff_ffff,
        encoding_version: (version_word >> 24) as u8,
        generator: word(d, at + 8)?,
        bound: word(d, at + 12)?,
        schema: word(d, at + 16)?,
        decoded_size: word(d, at + 20)?,
    };
    let (major, minor) = header.version_major_minor();
    // SPIR-V 1.0..=1.6 covers every Vulkan shader Unity has shipped; a "version"
    // outside that, an unknown encoding version, a zero/huge bound, a nonzero schema
    // or an implausible decoded size means the magic was a coincidence.
    if major != 1 || minor > 6 || header.encoding_version > MAX_ENCODING_VERSION {
        return None;
    }
    if header.bound == 0 || header.bound > MAX_BOUND || header.schema != 0 {
        return None;
    }
    if header.decoded_size < 20
        || header.decoded_size > MAX_DECODED_SIZE
        || !header.decoded_size.is_multiple_of(4)
    {
        return None;
    }
    Some(header)
}

/// Which rule set a version-0 program follows; version 1 always uses `Current`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rules {
    /// The rules as of 2016-09-01 and later (encoding versions 0 and 1).
    Current,
    /// The original 2016-08-31 rules Unity 2017-2020 shipped (version 0 only).
    BeforeZero,
}

/// A bounds-checked cursor over the encoded bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        let b = *self.bytes.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn word(&mut self) -> Option<u32> {
        let w = word(self.bytes, self.pos)?;
        self.pos += 4;
        Some(w)
    }

    /// A protobuf-style varint: seven payload bits per byte, high bit = more follow.
    /// At most five bytes, and the value must fit a `u32`.
    fn varint(&mut self) -> Option<u32> {
        let mut value: u64 = 0;
        for i in 0..5 {
            let b = self.byte()?;
            value |= u64::from(b & 0x7f) << (7 * i);
            if b & 0x80 == 0 {
                return u32::try_from(value).ok();
            }
        }
        None
    }
}

fn zig_decode(v: u32) -> u32 {
    // The wrapping form of `(v >> 1) ^ -(v & 1)`: small magnitudes of either sign
    // were stored as small unsigned values.
    (v >> 1) ^ 0u32.wrapping_sub(v & 1)
}

/// Common opcodes are swapped into the values below 16 so their packed
/// length+opcode varint stays one byte. The swap is its own inverse.
fn remap_op(op: u32) -> u32 {
    match op {
        0 => OP_DECORATE,
        OP_DECORATE => 0,
        1 => 61, // OpLoad
        61 => 1,
        2 => 62, // OpStore
        62 => 2,
        3 => 65, // OpAccessChain
        65 => 3,
        4 => OP_VECTOR_SHUFFLE,
        OP_VECTOR_SHUFFLE => 4,
        7 => OP_MEMBER_DECORATE,
        OP_MEMBER_DECORATE => 7,
        8 => 248, // OpLabel
        248 => 8,
        9 => 59, // OpVariable
        59 => 9,
        10 => 133, // OpFMul
        133 => 10,
        11 => 129, // OpFAdd
        129 => 11,
        14 => 32, // OpTypePointer
        32 => 14,
        15 => 127, // OpFNegate
        127 => 15,
        _ => op,
    }
}

/// The stored length is biased by each common opcode's minimum length, so the
/// common case fits the low bits of the packed varint.
fn decode_len(op: u32, stored: u32) -> u32 {
    let extra = match op {
        OP_VECTOR_SHUFFLE | OP_VECTOR_SHUFFLE_COMPACT => 4,
        OP_DECORATE => 2,
        61 | 65 => 3, // OpLoad, OpAccessChain
        _ => 0,
    };
    stored + 1 + extra
}

/// Extra operand words a member decoration carries, when the format knows the
/// decoration well enough not to store the instruction length.
fn decoration_extra_ops(decoration: u32) -> Option<u32> {
    match decoration {
        0 | 2..=5 => Some(0), // RelaxedPrecision, Block..ColMajor
        29..=37 => Some(1),   // Stream..XfbStride (includes Offset)
        _ => None,
    }
}

/// Whether the 2016-08-31 rules zigzag-encoded this opcode's delta-from-result ids.
/// (Everything else stored them as plain wrapping deltas.)
fn before_zero_zig(op: u32) -> bool {
    matches!(
        op,
        224 | 225 | 246 | 247 | 249 | 250 | 329 // barriers, merges, branches
    )
}

/// Decode one program under one rule set. On success returns the SPIR-V bytes and
/// how many encoded bytes they consumed.
fn decode_with(d: &[u8], at: usize, header: &Header, rules: Rules) -> Option<(Vec<u8>, usize)> {
    let known_ops = if header.encoding_version == 0 {
        KNOWN_OPS_V0
    } else {
        KNOWN_OPS_V1
    };
    let mut reader = Reader {
        bytes: d,
        pos: at + 24,
    };
    let mut out: Vec<u8> = Vec::with_capacity(header.decoded_size as usize);
    let push = |out: &mut Vec<u8>, w: u32| out.extend_from_slice(&w.to_le_bytes());
    push(&mut out, spirv::MAGIC);
    push(&mut out, header.spirv_version);
    push(&mut out, header.generator);
    push(&mut out, header.bound);
    push(&mut out, header.schema);

    let mut prev_result: u32 = 0;
    let mut prev_decorate: u32 = 0;
    // Ids must stay inside the header bound; besides rejecting malformed input,
    // this is what tells the two version-0 rule sets apart.
    let id_ok = |id: u32| id < header.bound;

    while out.len() < header.decoded_size as usize {
        // Packed length+opcode: the low nibble is the remapped opcode's low bits,
        // the next nibble the biased length's low bits, and the remaining bits the
        // high parts of both.
        let packed = reader.varint()?;
        let stored_len = ((packed >> 20) << 4) | ((packed >> 4) & 0xf);
        let op = remap_op(((packed >> 4) & 0xfff0) | (packed & 0xf));
        let instr_len = decode_len(op, stored_len) as usize;
        let compact_shuffle = op == OP_VECTOR_SHUFFLE_COMPACT;
        let out_op = if compact_shuffle {
            OP_VECTOR_SHUFFLE
        } else {
            op
        };
        if instr_len == 0 || instr_len > 0xffff {
            return None;
        }
        let data = op_data(out_op, known_ops);
        // Words this instruction will occupy in the output, header word included.
        // A folded OpMemberDecorate run accounts for its whole run instead.
        let mut written = 1usize;
        push(&mut out, ((instr_len as u32) << 16) | out_op);

        if data.has_type {
            let type_id = reader.varint()?;
            if !id_ok(type_id) {
                return None;
            }
            push(&mut out, type_id);
            written += 1;
        }
        if data.has_result {
            let result = prev_result.wrapping_add(zig_decode(reader.varint()?));
            if !id_ok(result) {
                return None;
            }
            push(&mut out, result);
            prev_result = result;
            written += 1;
        }
        if out_op == OP_DECORATE || out_op == OP_MEMBER_DECORATE {
            let stored = reader.varint()?;
            let target = prev_decorate.wrapping_add(if rules == Rules::BeforeZero {
                stored
            } else {
                zig_decode(stored)
            });
            if !id_ok(target) {
                return None;
            }
            push(&mut out, target);
            prev_decorate = target;
            written += 1;
        }

        if out_op == OP_MEMBER_DECORATE && rules == Rules::Current {
            // A folded run: a count byte, then per member a delta-encoded index, the
            // decoration (plus a stored length for decorations the format does not
            // know), and its operands as varints — except Offset, whose value is a
            // delta from the previous member's offset.
            let count = reader.byte()?;
            if count == 0 {
                return None;
            }
            let mut prev_index: u32 = 0;
            let mut prev_offset: u32 = 0;
            for m in 0..count {
                let index = prev_index.wrapping_add(reader.varint()?);
                prev_index = index;
                let decoration = reader.varint()?;
                let member_len = match decoration_extra_ops(decoration) {
                    Some(extra) => 4 + extra as usize,
                    None => 4 + reader.varint()? as usize,
                };
                if !(4..=0xffff).contains(&member_len) {
                    return None;
                }
                if m == 0 {
                    // The run's first instruction header and target are already out;
                    // its length must be the one the record declared.
                    if member_len != instr_len {
                        return None;
                    }
                } else {
                    push(&mut out, ((member_len as u32) << 16) | OP_MEMBER_DECORATE);
                    push(&mut out, prev_decorate);
                }
                push(&mut out, index);
                push(&mut out, decoration);
                if decoration == DECORATION_OFFSET {
                    if member_len != 5 {
                        return None;
                    }
                    let offset = prev_offset.wrapping_add(reader.varint()?);
                    prev_offset = offset;
                    push(&mut out, offset);
                } else {
                    for _ in 4..member_len {
                        let v = reader.varint()?;
                        push(&mut out, v);
                    }
                }
            }
            continue;
        }

        if written > instr_len {
            return None;
        }
        // Leading operand ids, delta-encoded from the (previous) result id.
        let relative = (data.delta_from_result as usize).min(instr_len - written);
        for _ in 0..relative {
            let stored = reader.varint()?;
            let delta = if rules == Rules::BeforeZero && !before_zero_zig(out_op) {
                stored
            } else {
                zig_decode(stored)
            };
            let id = prev_result.wrapping_sub(delta);
            if !id_ok(id) {
                return None;
            }
            push(&mut out, id);
            written += 1;
        }

        if compact_shuffle && instr_len <= 9 {
            // The swizzle components (two bits each) ride in one byte; the record
            // holds at most four of them.
            let swizzle = reader.byte()?;
            for i in 0..(instr_len - written) {
                push(&mut out, u32::from(swizzle >> (6 - 2 * i)) & 3);
            }
        } else if data.var_rest {
            for _ in written..instr_len {
                let v = reader.varint()?;
                push(&mut out, v);
            }
        } else {
            for _ in written..instr_len {
                let v = reader.word()?;
                push(&mut out, v);
            }
        }
        if out.len() > header.decoded_size as usize {
            return None;
        }
    }
    if out.len() != header.decoded_size as usize {
        return None;
    }
    // The result must walk as one whole SPIR-V module (capability, entry point,
    // exact length), not just fill the declared size.
    match spirv::module_at(&out, 0) {
        Some((_, len)) if len == out.len() => Some((out, reader.pos - at)),
        _ => None,
    }
}

/// Decode the SMOL-V program starting at `at`: the SPIR-V bytes and how many encoded
/// bytes they consumed (so a caller can step over trailing padding or a following
/// program). `None` when there is no valid program there.
pub fn decode_at(d: &[u8], at: usize) -> Option<(Vec<u8>, usize)> {
    let header = header_at(d, at)?;
    if header.encoding_version == 0 {
        // Ambiguous version (see the module docs): Unity-era rules first, since
        // Unity bundles are this decoder's main input, then the later rules.
        decode_with(d, at, &header, Rules::BeforeZero)
            .or_else(|| decode_with(d, at, &header, Rules::Current))
    } else {
        decode_with(d, at, &header, Rules::Current)
    }
}

/// Decode a slice holding exactly one SMOL-V program into SPIR-V bytes.
pub fn decode(d: &[u8]) -> Option<Vec<u8>> {
    let (spirv, consumed) = decode_at(d, 0)?;
    (consumed == d.len()).then_some(spirv)
}

/// One SMOL-V program found in a blob: where it sits, its header and the decoded
/// SPIR-V bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// Byte offset of the encoded program inside the scanned slice.
    pub offset: usize,
    /// The SMOL-V header.
    pub header: Header,
    /// The decoded SPIR-V module, exactly.
    pub spirv: Vec<u8>,
}

/// Every SMOL-V program in `d`, found by scanning 4-byte-aligned offsets for the
/// magic and fully decoding each candidate. Alignment is required, as with raw
/// SPIR-V: Unity stores programs word-aligned inside a segment.
pub fn find_programs(d: &[u8]) -> Vec<Program> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 24 <= d.len() {
        match header_at(d, at)
            .and_then(|header| decode_at(d, at).map(|(spirv, consumed)| (header, spirv, consumed)))
        {
            Some((header, spirv, consumed)) => {
                out.push(Program {
                    offset: at,
                    header,
                    spirv,
                });
                at += consumed.div_ceil(4) * 4;
            }
            None => at += 4,
        }
    }
    out
}

#[cfg(test)]
mod tests;
