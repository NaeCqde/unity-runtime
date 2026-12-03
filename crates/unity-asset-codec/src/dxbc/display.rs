//! `Display` for instructions and operands (disassembly).

use super::{Instruction, Operand, RegKind};

impl std::fmt::Display for Instruction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:<9}", self.opcode.name())?;
        for (i, o) in self.operands.iter().enumerate() {
            if i > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}", o)?;
        }
        Ok(())
    }
}

impl std::fmt::Display for Operand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.kind == RegKind::Immediate32 {
            let words: Vec<String> = self
                .immediate
                .iter()
                .map(|w| format!("{w:#010x}"))
                .collect();
            return write!(f, "l({})", words.join(" "));
        }
        write!(f, "{}{}", self.kind.name(), self.reg())?;
        if self.kind == RegKind::ConstantBuffer {
            write!(f, "[{}]", self.cbuf_offset())?;
        }
        write!(f, "{}", self.components())
    }
}
