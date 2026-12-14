//! Instruction opcodes and decoded instructions.

use super::{Operand, RegKind};

/// Instruction opcodes; the values are the ones this bytecode uses (see the module docs).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Opcode {
    Add,
    And,
    Else,
    EndIf,
    Dp3,
    Dp4,
    FtoU,
    Ge,
    IAdd,
    IfNz,
    IMad,
    IMul,
    INe,
    IShl,
    IToF,
    Lrp,
    Lto,
    Mad,
    Min,
    Mov,
    MovC,
    Mul,
    Or,
    Ret,
    RoundNe,
    RoundNi,
    Ushr,
    Xor,
    Other(u16),
}

impl Opcode {
    pub fn from_u16(v: u16) -> Self {
        match v {
            0x00 => Opcode::Add,
            0x01 => Opcode::And,
            0x10 => Opcode::Dp3,
            0x11 => Opcode::Dp4,
            0x12 => Opcode::Else,
            0x15 => Opcode::EndIf,
            0x1c => Opcode::FtoU,
            0x1d => Opcode::Ge,
            0x1e => Opcode::IAdd,
            0x1f => Opcode::IfNz,
            0x23 => Opcode::IMad,
            0x26 => Opcode::IMul,
            0x27 => Opcode::INe,
            0x29 => Opcode::IShl,
            0x2b => Opcode::IToF,
            0x31 => Opcode::Lrp,
            0x32 => Opcode::Lto,
            0x33 => Opcode::Mad,
            0x34 => Opcode::Min,
            0x36 => Opcode::Mov,
            0x37 => Opcode::MovC,
            0x38 => Opcode::Mul,
            0x3c => Opcode::Or,
            0x3e => Opcode::Ret,
            0x3f => Opcode::RoundNe,
            0x40 => Opcode::RoundNi,
            0x55 => Opcode::Ushr,
            0x57 => Opcode::Xor,
            other => Opcode::Other(other),
        }
    }

    /// Whether the first operand of this instruction is a written register.
    ///
    /// Flow-control instructions (`if_nz`, `else`, `endif`, `ret`) carry source operands only, so
    /// they must not be mistaken for definitions of the register they test.
    pub fn writes_dst(self) -> bool {
        !matches!(
            self,
            Opcode::IfNz | Opcode::Else | Opcode::EndIf | Opcode::Ret
        )
    }

    pub fn value(self) -> u16 {
        match self {
            Opcode::Add => 0x00,
            Opcode::And => 0x01,
            Opcode::Dp3 => 0x10,
            Opcode::Dp4 => 0x11,
            Opcode::Else => 0x12,
            Opcode::EndIf => 0x15,
            Opcode::FtoU => 0x1c,
            Opcode::Ge => 0x1d,
            Opcode::IAdd => 0x1e,
            Opcode::IfNz => 0x1f,
            Opcode::IMad => 0x23,
            Opcode::IMul => 0x26,
            Opcode::INe => 0x27,
            Opcode::IShl => 0x29,
            Opcode::IToF => 0x2b,
            Opcode::Lrp => 0x31,
            Opcode::Lto => 0x32,
            Opcode::Mad => 0x33,
            Opcode::Min => 0x34,
            Opcode::Mov => 0x36,
            Opcode::MovC => 0x37,
            Opcode::Mul => 0x38,
            Opcode::Or => 0x3c,
            Opcode::Ret => 0x3e,
            Opcode::RoundNe => 0x3f,
            Opcode::RoundNi => 0x40,
            Opcode::Ushr => 0x55,
            Opcode::Xor => 0x57,
            Opcode::Other(v) => v,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Opcode::Add => "add",
            Opcode::And => "and",
            Opcode::Dp3 => "dp3",
            Opcode::Dp4 => "dp4",
            Opcode::Else => "else",
            Opcode::EndIf => "endif",
            Opcode::FtoU => "ftou",
            Opcode::Ge => "ge",
            Opcode::IAdd => "iadd",
            Opcode::IfNz => "if_nz",
            Opcode::IMad => "imad",
            Opcode::IMul => "imul",
            Opcode::INe => "ine",
            Opcode::IShl => "ishl",
            Opcode::IToF => "itof",
            Opcode::Lrp => "lrp",
            Opcode::Lto => "lto",
            Opcode::Mad => "mad",
            Opcode::Min => "min",
            Opcode::Mov => "mov",
            Opcode::MovC => "movc",
            Opcode::Mul => "mul",
            Opcode::Or => "or",
            Opcode::Ret => "ret",
            Opcode::RoundNe => "round_ne",
            Opcode::RoundNi => "round_ni",
            Opcode::Ushr => "ushr",
            Opcode::Xor => "xor",
            Opcode::Other(_) => "other",
        }
    }
}

/// One decoded instruction.
#[derive(Clone, Debug)]
pub struct Instruction {
    /// Word offset of the instruction token inside the program.
    pub offset: usize,
    pub opcode: Opcode,
    pub operands: Vec<Operand>,
    /// Modifier tokens that appeared before an operand (`0xd000` = saturate-free clamps).
    pub modifiers: Vec<u32>,
}

impl Instruction {
    /// Destination operand, if the instruction writes a temporary.
    pub fn temp_dst(&self) -> Option<&Operand> {
        if !self.opcode.writes_dst() {
            return None;
        }
        self.operands.first().filter(|o| o.kind.is_temp())
    }

    /// Destination register index, if the instruction writes a temporary.
    pub fn dst_reg(&self) -> Option<u32> {
        self.temp_dst().map(Operand::reg)
    }

    /// Source operand `n` (0-based, skipping the destination).
    pub fn src(&self, n: usize) -> Option<&Operand> {
        self.operands.get(n + 1)
    }

    /// Source operand `n` when it is a temporary register (and its index).
    pub fn src_temp(&self, n: usize) -> Option<u32> {
        self.src(n).filter(|o| o.kind.is_temp()).map(Operand::reg)
    }

    /// Immediate of source operand `n`.
    pub fn src_imm(&self, n: usize) -> Option<u32> {
        self.src(n).and_then(Operand::immediate_scalar)
    }

    /// Immediate with several components of source operand `n`.
    pub fn src_imm_words(&self, n: usize) -> Option<&[u32]> {
        let o = self.src(n).filter(|o| o.kind == RegKind::Immediate32)?;
        (!o.immediate.is_empty()).then_some(o.immediate.as_slice())
    }
}
