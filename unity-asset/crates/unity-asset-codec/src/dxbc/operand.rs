//! Operands of an SM4 instruction: register kinds, indices, swizzles, immediates.

/// Shader stage / register kinds of an operand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RegKind {
    Temp,
    Input,
    Output,
    IndexableTemp,
    Immediate32,
    Immediate64,
    Sampler,
    Resource,
    ConstantBuffer,
    IndexableConstantBuffer,
    Other(u8),
}

impl RegKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => RegKind::Temp,
            1 => RegKind::Input,
            2 => RegKind::Output,
            3 => RegKind::IndexableTemp,
            4 => RegKind::Immediate32,
            5 => RegKind::Immediate64,
            6 => RegKind::Sampler,
            7 => RegKind::Resource,
            8 => RegKind::ConstantBuffer,
            9 => RegKind::IndexableConstantBuffer,
            other => RegKind::Other(other),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            RegKind::Temp => "r",
            RegKind::Input => "v",
            RegKind::Output => "o",
            RegKind::IndexableTemp => "x",
            RegKind::Immediate32 => "l",
            RegKind::Immediate64 => "d",
            RegKind::Sampler => "s",
            RegKind::Resource => "t",
            RegKind::ConstantBuffer => "cb",
            RegKind::IndexableConstantBuffer => "icb",
            RegKind::Other(_) => "?",
        }
    }

    /// Temporary registers (the ones a shader computes into).
    pub fn is_temp(self) -> bool {
        matches!(self, RegKind::Temp | RegKind::IndexableTemp)
    }
}

/// One operand of an instruction.
///
/// The token carries a component count selector (bits 0..=1), a component selection mode
/// (bits 2..=3: 0 = write mask, 1 = full swizzle, 2 = one component), the selection data
/// (bits 4..=11), the register kind (bits 12..=19) and the index dimension (bits 20..=21)
/// followed by that many index words; immediate operands add their components afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Operand {
    pub kind: RegKind,
    /// Register indices (one per index dimension; constant buffers use `[slot, offset]`).
    pub index: Vec<u32>,
    /// Components of an immediate32 operand.
    pub immediate: Vec<u32>,
    /// Write mask of a destination operand (bit 0 = x).
    pub mask: u8,
    /// Source components as 0..=3 (`xyzw`); for destinations, the masked components.
    pub swizzle: [u8; 4],
    /// The selection was a single component (`.x` rather than `.xyzw` or a mask).
    pub single: bool,
}

const COMPONENTS: [char; 4] = ['x', 'y', 'z', 'w'];

impl Operand {
    /// First register index (0 for immediates).
    pub fn reg(&self) -> u32 {
        self.index.first().copied().unwrap_or(0)
    }

    /// Constant buffer slot (`cb<slot>[offset]`).
    pub fn slot(&self) -> u32 {
        self.index.first().copied().unwrap_or(0)
    }

    /// Constant buffer offset in 16-byte registers.
    pub fn cbuf_offset(&self) -> u32 {
        self.index.get(1).copied().unwrap_or(0)
    }

    /// The single selected component, if the operand selects exactly one.
    pub fn component(&self) -> Option<u8> {
        self.single.then(|| self.swizzle[0])
    }

    /// First immediate word.
    pub fn immediate_u32(&self) -> Option<u32> {
        self.immediate.first().copied()
    }

    /// A single-component immediate.
    pub fn immediate_scalar(&self) -> Option<u32> {
        (self.immediate.len() == 1).then(|| self.immediate[0])
    }

    /// Selected components as a string (`.yzw`, `.xxxx`, a write mask such as `.xz`); empty
    /// when the operand spans every component in order.
    pub fn components(&self) -> String {
        if self.single {
            return format!(".{}", COMPONENTS[self.swizzle[0] as usize]);
        }
        if self.swizzle != [0, 1, 2, 3] {
            let s: String = self
                .swizzle
                .iter()
                .map(|&c| COMPONENTS[c as usize])
                .collect();
            return format!(".{s}");
        }
        let used: String = (0..4)
            .filter(|&k| self.mask & (1 << k) != 0)
            .map(|k| COMPONENTS[k])
            .collect();
        if used.len() == 4 {
            String::new()
        } else {
            format!(".{used}")
        }
    }
}
