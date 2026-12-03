//! The `SHDR` program: instruction stream and operand decoding.

use super::{Instruction, Opcode, Operand, RegKind};
use anyhow::{anyhow, bail, Result};

/// A decoded `SHDR` program.
#[derive(Clone, Debug)]
pub struct Program {
    /// Version token (e.g. `0x0000_0040` = SM4.0).
    pub version: u32,
    pub instructions: Vec<Instruction>,
}

const OPCODE_CUSTOMDATA: u16 = 0x35;

impl Program {
    /// Decode a `SHDR` chunk payload: version token, length in words, instruction tokens.
    pub fn parse(shdr: &[u8]) -> Result<Program> {
        if shdr.len() < 8 {
            bail!("SHDR too short ({} bytes)", shdr.len());
        }
        let words: Vec<u32> = shdr
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        let version = words[0];
        let len = words[1] as usize;
        if len > words.len() {
            bail!(
                "SHDR length {len} words exceeds the chunk ({} words)",
                words.len()
            );
        }
        let mut instructions = Vec::new();
        let mut p = 2;
        while p < len {
            let token = words[p];
            let opcode = Opcode::from_u16((token & 0x7FF) as u16);
            if (token & 0x7FF) as u16 == OPCODE_CUSTOMDATA {
                let words_in_payload = words[p + 1] as usize;
                instructions.push(Instruction {
                    offset: p,
                    opcode,
                    operands: vec![Operand {
                        kind: RegKind::Other(0xff),
                        index: vec![(token >> 11) & 0x1f],
                        immediate: Vec::new(),
                        mask: 0,
                        swizzle: [0, 1, 2, 3],
                        single: false,
                    }],
                    modifiers: Vec::new(),
                });
                p += words_in_payload.max(1);
                continue;
            }
            let length = ((token >> 24) & 0x7F) as usize;
            if length == 0 {
                bail!("instruction at word {p} has no length");
            }
            let end = p + length;
            if end > len {
                bail!("instruction at word {p} runs past the program");
            }
            let mut operands = Vec::new();
            let mut modifiers = Vec::new();
            let mut q = p + 1;
            while q < end {
                if (words[q] & 0xF000) == 0xD000 {
                    modifiers.push(words[q]);
                    q += 1;
                    continue;
                }
                let (next, operand) = parse_operand(&words, q, end)?;
                operands.push(operand);
                q = next;
            }
            instructions.push(Instruction {
                offset: p,
                opcode,
                operands,
                modifiers,
            });
            p = end;
        }
        Ok(Program {
            version,
            instructions,
        })
    }
}

fn parse_operand(words: &[u32], at: usize, end: usize) -> Result<(usize, Operand)> {
    let token = *words
        .get(at)
        .ok_or_else(|| anyhow!("operand token past the instruction"))?;
    let nc = (token & 3) as usize;
    let sel = (token >> 2) & 3;
    let data = (token >> 4) & 0xFF;
    let kind = RegKind::from_u8(((token >> 12) & 0xFF) as u8);
    let idim = ((token >> 20) & 3) as usize;
    let mut p = at + 1;
    let mut index = Vec::with_capacity(idim);
    for _ in 0..idim {
        let w = *words
            .get(p)
            .ok_or_else(|| anyhow!("truncated operand index"))?;
        index.push(w);
        p += 1;
    }
    let mut swizzle = [0u8, 1, 2, 3];
    let single = sel == 2;
    if sel == 1 {
        for (k, s) in swizzle.iter_mut().enumerate() {
            *s = ((data >> (2 * k)) & 3) as u8;
        }
    } else if sel == 2 {
        swizzle = [((data & 3) as u8); 4];
    }
    let mask = if sel == 0 { data as u8 } else { 0x0F };
    let mut immediate = Vec::new();
    if kind == RegKind::Immediate64 {
        let count = if sel != 1 {
            2 * if nc == 2 { 4 } else { 1 }
        } else {
            0
        };
        for _ in 0..count {
            let w = *words.get(p).ok_or_else(|| anyhow!("truncated immediate"))?;
            immediate.push(w);
            p += 1;
        }
    } else if kind == RegKind::Immediate32 {
        let count = match (nc, sel) {
            (2, 2) => 1,
            (2, _) => 4,
            (1, _) => 1,
            (_, 2) => 1,
            _ => 0,
        };
        for _ in 0..count {
            let w = *words.get(p).ok_or_else(|| anyhow!("truncated immediate"))?;
            immediate.push(w);
            p += 1;
        }
    }
    if p > end {
        bail!("operand at word {at} runs past the instruction");
    }
    Ok((
        p,
        Operand {
            kind,
            index,
            immediate,
            mask,
            swizzle,
            single,
        },
    ))
}
