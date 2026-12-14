use super::*;

/// A hand-assembled SPIR-V module exercising the encodings that matter:
/// decorations (including a folded `OpMemberDecorate` run with `Offset` and an
/// unknown decoration), compact and non-compact vector shuffles, the remapped
/// common opcodes, strings, barriers and branches, version-1-only opcodes
/// (`OpExecutionModeId`, `OpDecorateId`, `OpGroupNonUniformElect`) and an
/// unknown extension opcode stored raw.
const SPIRV_HEX: &str = concat!(
    "030223070003010034120000c80000000000000011000200010000000b00060001000000474c534c2e7374642e34353000000000",
    "0e00030000000000010000000f00070004000000320000006d61696e000000003c0000003d000000100003003200000007000000",
    "4b0104003200000011000000460000000300030002000000c201000005000400320000006d61696e00000000060004001e000000",
    "00000000706f7300070005005a0000007368616465722e676c736c00470004003c0000001e00000000000000470004003d000000",
    "1e00000001000000470003001e00000002000000480005001e000000000000002300000000000000480005001e00000001000000",
    "2300000010000000480005001e000000020000002300000020000000480004001e0000000300000000000000480005001e000000",
    "040000002300000030000000480005001e000000050000000b000000000000004c0104003c0000000b0000004600000013000200",
    "02000000140002000300000015000400040000002000000000000000160003000500000020000000170004000600000005000000",
    "04000000180004000700000006000000040000001c0004000800000005000000460000001e0008001e0000000600000006000000",
    "0500000005000000060000000500000020000400090000000700000006000000200004000a000000010000000600000020000400",
    "0c0000000300000006000000210003000b000000020000002b0004000400000046000000040000002b0004000500000047000000",
    "0000c03f2c0007000600000048000000470000004700000047000000470000002900030003000000490000003b0004000a000000",
    "3c000000010000003b0004000c0000003d000000030000003b000400090000003e00000007000000360005000200000032000000",
    "000000000b000000f8000200330000003d00040006000000500000003c0000004100050009000000510000003e00000046000000",
    "4f00090006000000520000005000000050000000000000000100000002000000030000004f000900060000005300000050000000",
    "48000000040000000500000006000000070000004f00070006000000540000005000000050000000030000000200000081000500",
    "0600000055000000520000005300000085000500060000005600000055000000480000007f000400060000005700000056000000",
    "510005000500000058000000570000000000000050000700060000005900000058000000580000005800000058000000a9000600",
    "060000005b0000004900000059000000480000000c000600050000005c0000000100000005000000580000008000050004000000",
    "5d00000046000000460000003e0003003e0000005b0000003e0003003d00000059000000f70003003400000000000000fa000400",
    "490000003400000034000000f800020034000000f6000400350000003300000000000000f900020035000000f800020035000000",
    "e0000400460000004600000046000000e100030046000000460000004d010400030000005e000000460000005911040001000000",
    "0200000003000000fd00010038000100",
);

/// [`SPIRV_HEX`] encoded by the reference SMOL-V encoder (encoding version 1).
/// Decoding it must reproduce the module byte for byte; this pins the format
/// independently of the test encoder below.
const SMOLV_HEX: &str = concat!(
    "4c4f4d530003010134120000c80000000000000088040000910201d11002474c534c2e7374642e34353000000000a0040001ef0e",
    "0432edc2a5f306003c3da0023207bb28321146a10802c20335320000006d61696e00000000361e00000000000000706f7300c808",
    "5a0000007368616465722e676c736c0010781e0010021e01003d024700060023000123100123100100012310010b0100bc283c0b",
    "46930202940202b502022000a6020220b702020504b802020604bc02020546fe022c0606050506053e2907063e0201063e040306",
    "a1040102bb04047604000000bb0405020000c03fec04060202020202a9040302390a1901390c020339090207c6060217000b1802",
    "01063a281309023e464d060204041b4406020616040506072d06020808e04b060206044a0602021c3f060202c10a05020200e00a",
    "060202020202d91406042404265c0502010558c01004022e2e223e04224008a71e5200ba1e2852521851b61e010200991e011802",
    "b01c212121a11c2121bd28035230b9aa040100000002000000030000008d1e8806",
);

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn spirv() -> Vec<u8> {
    unhex(SPIRV_HEX)
}

/// A test-only encoder, written from the same format description as the decoder,
/// so round trips cover rule sets no reference encoder still produces (both
/// version-0 variants).
fn encode(spirv_bytes: &[u8], encoding_version: u8, rules: Rules) -> Vec<u8> {
    fn varint(out: &mut Vec<u8>, mut v: u32) {
        while v > 127 {
            out.push((v as u8 & 0x7f) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }
    fn zig(delta: u32) -> u32 {
        let d = delta as i32;
        ((d << 1) ^ (d >> 31)) as u32
    }
    let words: Vec<u32> = spirv_bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let known_ops = if encoding_version == 0 {
        KNOWN_OPS_V0
    } else {
        KNOWN_OPS_V1
    };
    let mut out = Vec::new();
    for w in [
        MAGIC,
        (words[1] & 0x00ff_ffff) | (u32::from(encoding_version) << 24),
        words[2],
        words[3],
        words[4],
        spirv_bytes.len() as u32,
    ] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    let mut prev_result = 0u32;
    let mut prev_decorate = 0u32;
    let mut at = 5usize;
    while at < words.len() {
        let instr_len = (words[at] >> 16) as usize;
        let mut op = words[at] & 0xffff;
        let instr = &words[at..at + instr_len];
        // Compact swizzle form, as the format defines it.
        let mut swizzle = 0u8;
        if op == OP_VECTOR_SHUFFLE && instr_len <= 9 {
            let comps: Vec<u32> = (0..4)
                .map(|i| instr.get(5 + i).copied().unwrap_or(0))
                .collect();
            if comps.iter().all(|&c| c < 4) {
                op = OP_VECTOR_SHUFFLE_COMPACT;
                swizzle = comps
                    .iter()
                    .enumerate()
                    .fold(0u8, |acc, (i, &c)| acc | ((c as u8) << (6 - 2 * i)));
            }
        }
        let bias = match op {
            OP_VECTOR_SHUFFLE | OP_VECTOR_SHUFFLE_COMPACT => 5,
            OP_DECORATE => 3,
            61 | 65 => 4,
            _ => 1,
        };
        let stored_len = instr_len as u32 - bias;
        let remapped = remap_op(op);
        varint(
            &mut out,
            ((stored_len >> 4) << 20)
                | ((remapped >> 4) << 8)
                | ((stored_len & 0xf) << 4)
                | (remapped & 0xf),
        );
        let data = op_data(op, known_ops);
        let mut i = 1usize;
        if data.has_type {
            varint(&mut out, instr[i]);
            i += 1;
        }
        if data.has_result {
            varint(&mut out, zig(instr[i].wrapping_sub(prev_result)));
            prev_result = instr[i];
            i += 1;
        }
        if op == OP_DECORATE || op == OP_MEMBER_DECORATE {
            let delta = instr[i].wrapping_sub(prev_decorate);
            varint(
                &mut out,
                if rules == Rules::BeforeZero {
                    delta
                } else {
                    zig(delta)
                },
            );
            prev_decorate = instr[i];
            i += 1;
        }
        if op == OP_MEMBER_DECORATE && rules == Rules::Current {
            let target = prev_decorate;
            let count_at = out.len();
            out.push(0);
            let mut count = 0u8;
            let mut prev_index = 0u32;
            let mut prev_offset = 0u32;
            while at < words.len() && count < 255 {
                let member_len = (words[at] >> 16) as usize;
                if words[at] & 0xffff != OP_MEMBER_DECORATE || words[at + 1] != target {
                    break;
                }
                let member = &words[at..at + member_len];
                varint(&mut out, member[2].wrapping_sub(prev_index));
                prev_index = member[2];
                varint(&mut out, member[3]);
                if decoration_extra_ops(member[3]).is_none() {
                    varint(&mut out, member_len as u32 - 4);
                }
                if member[3] == DECORATION_OFFSET {
                    varint(&mut out, member[4].wrapping_sub(prev_offset));
                    prev_offset = member[4];
                } else {
                    for &v in &member[4..] {
                        varint(&mut out, v);
                    }
                }
                at += member_len;
                count += 1;
            }
            out[count_at] = count;
            continue;
        }
        let relative = (data.delta_from_result as usize).min(instr_len - i);
        for _ in 0..relative {
            let delta = prev_result.wrapping_sub(instr[i]);
            varint(
                &mut out,
                if rules == Rules::BeforeZero && !before_zero_zig(op) {
                    delta
                } else {
                    zig(delta)
                },
            );
            i += 1;
        }
        if op == OP_VECTOR_SHUFFLE_COMPACT {
            out.push(swizzle);
        } else if data.var_rest {
            for &v in &instr[i..] {
                varint(&mut out, v);
            }
        } else {
            for &v in &instr[i..] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        at += instr_len;
    }
    out
}

#[test]
fn reference_encoded_program_decodes_to_the_original_module() {
    let encoded = unhex(SMOLV_HEX);
    let header = header_at(&encoded, 0).unwrap();
    assert_eq!(header.encoding_version, 1);
    assert_eq!(header.version_major_minor(), (1, 3));
    assert_eq!(header.bound, 200);
    assert_eq!(header.decoded_size as usize, spirv().len());
    assert_eq!(decode(&encoded).unwrap(), spirv());
}

#[test]
fn own_encoder_agrees_with_the_reference_encoding() {
    assert_eq!(encode(&spirv(), 1, Rules::Current), unhex(SMOLV_HEX));
}

#[test]
fn every_encoding_variant_round_trips() {
    // Version 1, and both ambiguous version-0 rule sets. The version-0 cases
    // also cover version-1-only opcodes falling back to raw operand storage.
    for (version, rules) in [
        (1, Rules::Current),
        (0, Rules::Current),
        (0, Rules::BeforeZero),
    ] {
        let encoded = encode(&spirv(), version, rules);
        assert_eq!(header_at(&encoded, 0).unwrap().encoding_version, version);
        assert_eq!(decode(&encoded).unwrap(), spirv(), "version {version}");
    }
}

#[test]
fn programs_are_found_inside_a_segment() {
    let encoded = unhex(SMOLV_HEX);
    let mut segment = vec![0xaa; 12]; // a Unity-side prefix
    segment.extend_from_slice(&encoded);
    segment.extend_from_slice(&[0; 7]); // padding to the next word boundary
    let second = segment.len();
    segment.extend_from_slice(&encoded);
    let found = find_programs(&segment);
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].offset, 12);
    assert_eq!(found[0].spirv, spirv());
    assert_eq!(found[1].offset, second);
    assert_eq!(found[1].spirv, spirv());
    // `decode` wants exactly one program; `decode_at` reports the consumption.
    assert!(decode(&segment[12..]).is_none());
    let (bytes, consumed) = decode_at(&segment, 12).unwrap();
    assert_eq!(bytes, spirv());
    assert_eq!(consumed, encoded.len());
}

#[test]
fn implausible_headers_are_rejected() {
    let mut encoded = unhex(SMOLV_HEX);
    assert!(header_at(&encoded, 0).is_some());
    encoded[0] ^= 0xff; // magic
    assert!(header_at(&encoded, 0).is_none());
    assert!(decode(&encoded).is_none());

    let mut encoded = unhex(SMOLV_HEX);
    encoded[7] = 2; // encoding version 2 does not exist
    assert!(decode(&encoded).is_none());

    let mut encoded = unhex(SMOLV_HEX);
    encoded[20..24].copy_from_slice(&u32::MAX.to_le_bytes()); // decoded size
    assert!(decode(&encoded).is_none());

    let mut encoded = unhex(SMOLV_HEX);
    encoded[12..16].copy_from_slice(&0u32.to_le_bytes()); // bound
    assert!(decode(&encoded).is_none());
}

#[test]
fn truncated_and_corrupted_input_never_panics() {
    let encoded = unhex(SMOLV_HEX);
    for end in 0..encoded.len() {
        assert!(decode(&encoded[..end]).is_none(), "prefix of {end} bytes");
    }
    // Single-byte corruption anywhere: either rejected, or still a whole SPIR-V
    // module — never a panic and never a partial program.
    for at in 0..encoded.len() {
        let mut corrupted = encoded.clone();
        corrupted[at] ^= 0xff;
        if let Some(bytes) = decode(&corrupted) {
            let (_, len) = spirv::module_at(&bytes, 0).unwrap();
            assert_eq!(len, bytes.len());
        }
    }
    // Deterministic pseudo-random garbage behind a plausible header.
    let mut state = 0x1234_5678u32;
    let mut next = move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 24) as u8
    };
    for _ in 0..64 {
        let mut garbage = encoded[..24].to_vec();
        garbage.extend((0..256).map(|_| next()));
        let _ = decode(&garbage);
        let _ = find_programs(&garbage);
    }
}
