//! Bounds-checked byte reader with the endianness and alignment rules Unity uses.

use anyhow::{anyhow, bail, Result};

/// A cursor over a byte slice. Every read is bounds-checked and returns an error instead
/// of panicking, so malformed input can never crash the caller.
pub struct Reader<'a> {
    d: &'a [u8],
    p: usize,
    le: bool,
}

impl<'a> Reader<'a> {
    /// A little-endian reader at offset 0.
    pub fn new(d: &'a [u8]) -> Self {
        Reader { d, p: 0, le: true }
    }

    /// Switch between little-endian (`true`, the default) and big-endian multi-byte reads.
    pub fn set_little_endian(&mut self, le: bool) {
        self.le = le;
    }

    /// Current offset from the start of the slice.
    pub fn pos(&self) -> usize {
        self.p
    }

    /// Total length of the underlying slice.
    pub fn len(&self) -> usize {
        self.d.len()
    }

    /// Bytes left after the cursor.
    pub fn remaining(&self) -> usize {
        self.d.len().saturating_sub(self.p)
    }

    /// `true` when the underlying slice is empty.
    pub fn is_empty(&self) -> bool {
        self.d.is_empty()
    }

    /// Take the next `n` bytes.
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .p
            .checked_add(n)
            .filter(|&e| e <= self.d.len())
            .ok_or_else(|| anyhow!("read past end ({} + {n} > {})", self.p, self.d.len()))?;
        let s = &self.d[self.p..end];
        self.p = end;
        Ok(s)
    }

    /// The bytes between two absolute offsets of the underlying slice.
    pub fn slice(&self, from: usize, to: usize) -> Option<&'a [u8]> {
        self.d.get(from..to)
    }

    /// Skip `n` bytes.
    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }

    /// Unity's `AlignStream`: advance to the next multiple of `a` (clamped to the end).
    pub fn align(&mut self, a: usize) {
        self.p = (self.p.div_ceil(a) * a).min(self.d.len());
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let s = self.take(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(s);
        Ok(a)
    }

    /// One byte.
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// One signed byte.
    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }

    /// A `u16` in the reader's endianness.
    pub fn u16(&mut self) -> Result<u16> {
        let b = self.array::<2>()?;
        Ok(if self.le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    }

    /// An `i16` in the reader's endianness.
    pub fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }

    /// A `u32` in the reader's endianness.
    pub fn u32(&mut self) -> Result<u32> {
        let b = self.array::<4>()?;
        Ok(if self.le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    }

    /// An `i32` in the reader's endianness.
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    /// A `u64` in the reader's endianness.
    pub fn u64(&mut self) -> Result<u64> {
        let b = self.array::<8>()?;
        Ok(if self.le {
            u64::from_le_bytes(b)
        } else {
            u64::from_be_bytes(b)
        })
    }

    /// An `i64` in the reader's endianness.
    pub fn i64(&mut self) -> Result<i64> {
        Ok(self.u64()? as i64)
    }

    /// An `f32` in the reader's endianness.
    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    /// An `f64` in the reader's endianness.
    pub fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_bits(self.u64()?))
    }

    /// A boolean stored as one byte.
    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }

    /// A big-endian `u16` (bundle headers are always big-endian).
    pub fn be_u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(self.array::<2>()?))
    }

    /// A big-endian `u32`.
    pub fn be_u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.array::<4>()?))
    }

    /// A big-endian `i32`.
    pub fn be_i32(&mut self) -> Result<i32> {
        Ok(i32::from_be_bytes(self.array::<4>()?))
    }

    /// A big-endian `i64`.
    pub fn be_i64(&mut self) -> Result<i64> {
        Ok(i64::from_be_bytes(self.array::<8>()?))
    }

    /// A big-endian `u64`.
    pub fn be_u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.array::<8>()?))
    }

    /// A NUL-terminated string (lossy UTF-8), without alignment.
    pub fn cstr(&mut self) -> Result<String> {
        let rest = &self.d[self.p.min(self.d.len())..];
        let n = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| anyhow!("unterminated string at {}", self.p))?;
        self.p += n + 1;
        Ok(String::from_utf8_lossy(&rest[..n]).into_owned())
    }

    /// Unity's "aligned string": `i32` length, bytes, then align to 4.
    pub fn aligned_string(&mut self) -> Result<String> {
        let n = self.count()?;
        let s = String::from_utf8_lossy(self.take(n)?).into_owned();
        self.align(4);
        Ok(s)
    }

    /// A little/big-endian `i32` count prefix, rejected when negative or larger than the
    /// whole slice (every counted element takes at least one byte).
    pub fn count(&mut self) -> Result<usize> {
        let n = self.i32()?;
        if n < 0 || n as usize > self.d.len() {
            bail!("implausible length {n} at {}", self.p);
        }
        Ok(n as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::Reader;

    #[test]
    fn reads_both_endians() {
        let mut r = Reader::new(&[1, 0, 0, 0, 0, 0, 0, 2]);
        assert_eq!(r.i32().unwrap(), 1);
        assert_eq!(r.be_i32().unwrap(), 2);
        assert!(r.u8().is_err());
    }

    #[test]
    fn aligned_string_pads_to_four() {
        let mut r = Reader::new(&[3, 0, 0, 0, b'a', b'b', b'c', 0, 9, 9, 9, 9]);
        assert_eq!(r.aligned_string().unwrap(), "abc");
        assert_eq!(r.pos(), 8);
    }

    #[test]
    fn rejects_runaway_counts() {
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0x7f]);
        assert!(r.count().is_err());
    }
}
