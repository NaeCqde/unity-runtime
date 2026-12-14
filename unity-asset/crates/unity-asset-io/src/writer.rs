//! A growable byte sink with the endianness and alignment rules Unity uses (the mirror of
//! [`crate::reader::Reader`]).

use anyhow::{anyhow, Result};

/// Appends values to a byte vector. Alignment is relative to the start of the vector, like
/// Unity's `AlignStream`, and padding is always zero.
pub struct Writer {
    buf: Vec<u8>,
    le: bool,
}

impl Default for Writer {
    fn default() -> Self {
        Writer::new()
    }
}

impl Writer {
    /// An empty little-endian writer.
    pub fn new() -> Self {
        Writer {
            buf: Vec::new(),
            le: true,
        }
    }

    /// An empty writer with room for `n` bytes.
    pub fn with_capacity(n: usize) -> Self {
        Writer {
            buf: Vec::with_capacity(n),
            le: true,
        }
    }

    /// Switch between little-endian (`true`, the default) and big-endian multi-byte writes.
    pub fn set_little_endian(&mut self, le: bool) {
        self.le = le;
    }

    /// Bytes written so far.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// `true` when nothing has been written.
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// The bytes written so far.
    pub fn as_slice(&self) -> &[u8] {
        &self.buf
    }

    /// Mutable access, used to patch size fields once the layout is known.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        &mut self.buf
    }

    /// Consume the writer and return its bytes.
    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }

    /// Append raw bytes.
    pub fn bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    /// Append `n` zero bytes.
    pub fn zeros(&mut self, n: usize) {
        self.buf.resize(self.buf.len() + n, 0);
    }

    /// Zero-pad to the next multiple of `a`.
    pub fn align(&mut self, a: usize) {
        let target = self.buf.len().div_ceil(a) * a;
        self.zeros(target - self.buf.len());
    }

    /// One byte.
    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    /// A `u16` in the writer's endianness.
    pub fn u16(&mut self, v: u16) {
        self.bytes(&if self.le {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        });
    }

    /// An `i16` in the writer's endianness.
    pub fn i16(&mut self, v: i16) {
        self.u16(v as u16);
    }

    /// A `u32` in the writer's endianness.
    pub fn u32(&mut self, v: u32) {
        self.bytes(&if self.le {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        });
    }

    /// An `i32` in the writer's endianness.
    pub fn i32(&mut self, v: i32) {
        self.u32(v as u32);
    }

    /// A `u64` in the writer's endianness.
    pub fn u64(&mut self, v: u64) {
        self.bytes(&if self.le {
            v.to_le_bytes()
        } else {
            v.to_be_bytes()
        });
    }

    /// An `i64` in the writer's endianness.
    pub fn i64(&mut self, v: i64) {
        self.u64(v as u64);
    }

    /// An `f32` (bit-exact) in the writer's endianness.
    pub fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }

    /// An `f64` (bit-exact) in the writer's endianness.
    pub fn f64(&mut self, v: f64) {
        self.u64(v.to_bits());
    }

    /// A boolean as one byte (`0` or `1`).
    pub fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }

    /// A big-endian `u16`.
    pub fn be_u16(&mut self, v: u16) {
        self.bytes(&v.to_be_bytes());
    }

    /// A big-endian `u32`.
    pub fn be_u32(&mut self, v: u32) {
        self.bytes(&v.to_be_bytes());
    }

    /// A big-endian `i32`.
    pub fn be_i32(&mut self, v: i32) {
        self.bytes(&v.to_be_bytes());
    }

    /// A big-endian `i64`.
    pub fn be_i64(&mut self, v: i64) {
        self.bytes(&v.to_be_bytes());
    }

    /// A big-endian `u64`.
    pub fn be_u64(&mut self, v: u64) {
        self.bytes(&v.to_be_bytes());
    }

    /// A NUL-terminated string.
    pub fn cstr(&mut self, s: &str) {
        self.bytes(s.as_bytes());
        self.u8(0);
    }

    /// Unity's "aligned string": `i32` length, bytes, then zero padding to 4.
    pub fn aligned_string(&mut self, s: &str) -> Result<()> {
        self.count(s.len())?;
        self.bytes(s.as_bytes());
        self.align(4);
        Ok(())
    }

    /// An `i32` count prefix; fails when `n` does not fit.
    pub fn count(&mut self, n: usize) -> Result<()> {
        let n = i32::try_from(n).map_err(|_| anyhow!("count {n} does not fit an i32"))?;
        self.i32(n);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Writer;
    use crate::reader::Reader;

    #[test]
    fn mirrors_the_reader() {
        let mut w = Writer::new();
        w.i32(-5);
        w.set_little_endian(false);
        w.u16(0x1234);
        w.set_little_endian(true);
        w.aligned_string("abc").unwrap();
        w.f32(f32::NAN);
        let bytes = w.into_vec();
        let mut r = Reader::new(&bytes);
        assert_eq!(r.i32().unwrap(), -5);
        r.set_little_endian(false);
        assert_eq!(r.u16().unwrap(), 0x1234);
        r.set_little_endian(true);
        assert_eq!(r.aligned_string().unwrap(), "abc");
        assert_eq!(r.f32().unwrap().to_bits(), f32::NAN.to_bits());
    }

    #[test]
    fn align_pads_with_zeros() {
        let mut w = Writer::new();
        w.u8(1);
        w.align(4);
        assert_eq!(w.as_slice(), [1, 0, 0, 0]);
    }
}
