//! DXBC container parsing and a decoder for the D3D10/SM4 instruction stream.
//!
//! Layout (all words little-endian):
//!
//! ```text
//! container: "DXBC" | checksum[16] | 1 | total size | chunk count | chunk offset * count
//! chunk:     fourcc | size | payload
//! program:   version token | length in words | instruction token * length
//! ```
//!
//! An instruction token holds the opcode in bits 0..=10 and the token length in words in
//! bits 24..=30; the remaining words are operands, optionally preceded by a modifier token
//! (`0xd000` in bits 12..=15). Operand tokens are decoded as described in [`Operand`].
//!
//! The opcode values below were confirmed by decoding Unity-compiled shaders
//! (`imul 0x26`, `imad 0x23`, `iadd 0x1e`, `xor 0x57`, `ushr 0x55`, `ishl 0x29`, `and 0x01`,
//! `or 0x3c`, `ine 0x27`, `ftou 0x1c`, `itof 0x2b`, `round_ni 0x40`, `if 0x1f`, `endif 0x15`,
//! `ret 0x3e`, `mov 0x36`, `movc 0x37`, `mul 0x38`, `min 0x34`, `mad 0x33`, `lrp 0x31`,
//! `dp3 0x10`, `dp4 0x11`, `add 0x00`, `else 0x12`); `round_ne = 0x3f` and `lto = 0x32` are
//! placed by where they sort, and unused opcodes stay [`Opcode::Other`].

mod container;
mod display;
mod opcode;
mod operand;
mod program;
#[cfg(test)]
mod tests;

pub use container::{find_containers, parse_container, Chunk, Container, MAGIC};
pub use opcode::{Instruction, Opcode};
pub use operand::{Operand, RegKind};
pub use program::Program;
