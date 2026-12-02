//! Unit tests of the DXBC decoder.

use super::*;

/// Build a program from instruction words (without the version/length preamble).
fn program(instrs: &[Vec<u32>]) -> Program {
    let version = 0x0000_0040u32;
    let body: Vec<u32> = instrs.iter().flatten().copied().collect();
    let mut bytes = Vec::new();
    for w in [version, (body.len() + 2) as u32] {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    for w in body {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    Program::parse(&bytes).unwrap()
}

fn operand_token(kind: RegKind, reg: u32, sel: u32, data: u32) -> Vec<u32> {
    let kind = match kind {
        RegKind::Temp => 0u32,
        RegKind::Input => 1,
        RegKind::Immediate32 => 4,
        other => panic!("unsupported kind {other:?}"),
    };
    let index = (kind != 4) as u32;
    let mut out = vec![2 | sel << 2 | data << 4 | kind << 12 | index << 20];
    if index == 1 {
        out.push(reg);
    }
    out
}

/// `r<reg>.<mask>`
fn dst(reg: u32, mask: u32) -> Vec<u32> {
    operand_token(RegKind::Temp, reg, 0, mask)
}

/// `r<reg>.<comp>`
fn src_temp(reg: u32, comp: u32) -> Vec<u32> {
    operand_token(RegKind::Temp, reg, 2, comp)
}

/// `v<reg>.<comp>`
fn src_input(reg: u32, comp: u32) -> Vec<u32> {
    operand_token(RegKind::Input, reg, 2, comp)
}

/// `l(value)`
fn immediate(value: u32) -> Vec<u32> {
    let mut out = operand_token(RegKind::Immediate32, 0, 2, 0);
    out.push(value);
    out
}

/// One instruction: opcode, then the given words.
fn instr(opcode: u16, words: &[Vec<u32>]) -> Vec<u32> {
    let words: Vec<u32> = words.iter().flatten().copied().collect();
    let mut out = vec![u32::from(opcode) | ((words.len() as u32 + 1) << 24)];
    out.extend(words);
    out
}

#[test]
fn decodes_tokens_lengths_and_operands() {
    // imul r0.x, v1.y, l(0x0f0f0f0f)  |  iadd r0.z, r0.z, l(0x01020304)
    let p = program(&[
        instr(
            0x26,
            &[
                vec![0x0000_d000],
                dst(0, 0x1),
                src_input(1, 1),
                immediate(0x5631_9831),
            ],
        ),
        instr(0x1e, &[dst(0, 0x4), src_temp(0, 2), immediate(0x8f8d_f218)]),
    ]);
    assert_eq!(p.version, 0x40);
    assert_eq!(p.instructions.len(), 2);
    let imul = &p.instructions[0];
    assert_eq!(imul.opcode, Opcode::IMul);
    assert_eq!(imul.offset, 2);
    assert_eq!(imul.dst_reg(), Some(0));
    assert_eq!(imul.operands[0].components(), ".x");
    let src = imul.src(0).unwrap();
    assert_eq!(src.kind, RegKind::Input);
    assert_eq!(src.reg(), 1);
    assert_eq!(src.component(), Some(1));
    assert_eq!(imul.src_imm(1), Some(0x5631_9831));
    assert_eq!(imul.modifiers, vec![0x0000_d000]);
    let iadd = &p.instructions[1];
    assert_eq!(iadd.opcode, Opcode::IAdd);
    assert_eq!(iadd.src_imm(1), Some(0x8f8d_f218));
    assert_eq!(iadd.offset, 10);
    // the write mask names the components the register keeps
    assert_eq!(iadd.operands[0].components(), ".z");
}

#[test]
fn decodes_swizzle_and_customdata() {
    // xor r0.z, r0.z, r2.w  followed by a customdata token
    let p = program(&[
        instr(0x57, &[dst(0, 0x4), src_temp(0, 2), src_temp(2, 3)]),
        vec![0x0000_0035, 3, 0xdead_beef],
    ]);
    let xor = &p.instructions[0];
    assert_eq!(xor.opcode, Opcode::Xor);
    assert_eq!(xor.operands.len(), 3);
    assert_eq!(xor.src_temp(1), Some(2));
    assert_eq!(xor.src(1).unwrap().component(), Some(3));
    assert!(matches!(p.instructions[1].opcode, Opcode::Other(0x35)));
    assert_eq!(p.instructions[1].offset, 9);
}

#[test]
fn rejects_broken_programs() {
    let mut bytes = Vec::new();
    for w in [0x0000_0040u32, 99, 0x0100_001e] {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    assert!(Program::parse(&bytes).is_err());
    assert!(Program::parse(&[0u8; 4]).is_err());
}

#[test]
fn container_chunk_table() {
    // one container with a single SHDR chunk
    let mut d = Vec::new();
    d.extend_from_slice(&MAGIC);
    d.extend_from_slice(&[0u8; 16]);
    for w in [1u32, 52, 1, 36] {
        d.extend_from_slice(&w.to_le_bytes());
    }
    d.extend_from_slice(b"SHDR");
    d.extend_from_slice(&8u32.to_le_bytes());
    d.extend_from_slice(&0x40u32.to_le_bytes());
    d.extend_from_slice(&2u32.to_le_bytes());
    let c = parse_container(&d, 0).unwrap();
    assert_eq!(c.chunks.len(), 1);
    assert_eq!(c.chunk(b"SHDR").unwrap().len(), 8);
    assert!(c.chunk(b"ISGN").is_none());
    assert_eq!(find_containers(&d).len(), 1);
}
