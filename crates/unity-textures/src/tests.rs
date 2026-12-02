//! Hand-computed block tests for the compressed formats.
//! Expected values are derived from the format specs, not from the decoder.

use crate::{Format, decode};

fn px(img: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    let i = (y * w + x) * 4;
    [img[i], img[i + 1], img[i + 2], img[i + 3]]
}

/// BC1 block with endpoints `c0` (RGB565), `c1 = 0`, all texels using `idx`.
fn bc1_block(c0: u16, idx: u8) -> [u8; 8] {
    let [a, b] = c0.to_le_bytes();
    let row = idx * 0b0101_0101;
    [a, b, 0, 0, row, row, row, row]
}

#[test]
fn bc1_single_colour() {
    let img = decode(Format::Bc1, 4, 4, &bc1_block(0xf800, 0)).unwrap();
    assert_eq!(img.len(), 64);
    assert!(img.chunks(4).all(|p| p == [255, 0, 0, 255]));
}

#[test]
fn bc1_palette_indices() {
    // c0 = red, c1 = black, c0 > c1 => 4-colour mode.
    // Row of indices 0,1,2,3 (2 bits each, LSB first) = 0b11_10_01_00.
    let mut blk = bc1_block(0xf800, 0);
    blk[4..].fill(0b1110_0100);
    let img = decode(Format::Bc1, 4, 4, &blk).unwrap();
    for y in 0..4 {
        assert_eq!(px(&img, 4, 0, y), [255, 0, 0, 255]); // c0
        assert_eq!(px(&img, 4, 1, y), [0, 0, 0, 255]); // c1
        assert_eq!(px(&img, 4, 2, y), [170, 0, 0, 255]); // (2*c0 + c1) / 3
        assert_eq!(px(&img, 4, 3, y), [85, 0, 0, 255]); // (c0 + 2*c1) / 3
    }
}

#[test]
fn bc1_block_order_8x8() {
    let mut data = Vec::new();
    for c in [0xf800, 0x07e0, 0x001f, 0xffff] {
        data.extend_from_slice(&bc1_block(c, 0));
    }
    let img = decode(Format::Bc1, 8, 8, &data).unwrap();
    assert_eq!(px(&img, 8, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&img, 8, 4, 0), [0, 255, 0, 255]);
    assert_eq!(px(&img, 8, 0, 4), [0, 0, 255, 255]);
    assert_eq!(px(&img, 8, 7, 7), [255, 255, 255, 255]);
}

#[test]
fn bc3_alpha_and_colour() {
    let mut data = vec![77, 0, 0, 0, 0, 0, 0, 0]; // a0 = 77, all indices 0
    data.extend_from_slice(&bc1_block(0xf800, 0));
    let img = decode(Format::Bc3, 4, 4, &data).unwrap();
    assert!(img.chunks(4).all(|p| p == [255, 0, 0, 77]));
}

/// 8-byte BC4 block: endpoints and every texel using 3-bit index `idx`.
fn bc4_block(r0: u8, r1: u8, idx: u8) -> [u8; 8] {
    let mut bits = 0u64;
    for i in 0..16 {
        bits |= u64::from(idx) << (3 * i);
    }
    let b = bits.to_le_bytes();
    [r0, r1, b[0], b[1], b[2], b[3], b[4], b[5]]
}

#[test]
fn bc4_endpoints() {
    // r0 > r1: index 0 -> r0, index 1 -> r1.
    let a = decode(Format::Bc4, 4, 4, &bc4_block(200, 10, 0)).unwrap();
    let b = decode(Format::Bc4, 4, 4, &bc4_block(200, 10, 1)).unwrap();
    assert_eq!(a[0], 200);
    assert_eq!(b[0], 10);
    // r0 <= r1: index 6 -> 0, index 7 -> 255.
    let lo = decode(Format::Bc4, 4, 4, &bc4_block(10, 200, 6)).unwrap();
    let hi = decode(Format::Bc4, 4, 4, &bc4_block(10, 200, 7)).unwrap();
    assert_eq!(lo[0], 0);
    assert_eq!(hi[0], 255);
}

#[test]
fn bc5_two_channels() {
    let mut data = bc4_block(200, 10, 0).to_vec(); // R = 200
    data.extend_from_slice(&bc4_block(10, 200, 7)); // G = 255
    let img = decode(Format::Bc5, 4, 4, &data).unwrap();
    assert_eq!(&px(&img, 4, 0, 0)[..2], &[200, 255]);
    assert_eq!(&px(&img, 4, 3, 3)[..2], &[200, 255]);
}

/// LSB-first bit writer for building BC7 blocks.
struct Bits(u128, u32);
impl Bits {
    fn put(&mut self, v: u32, n: u32) {
        self.0 |= u128::from(v) << self.1;
        self.1 += n;
    }
}

/// BC7 mode 6: ep0 = (1,1,1,255) via 7-bit 0 + p-bit 1 (alpha 127+p),
/// ep1 = (255,255,255,255). Texel 1 uses index 15 (-> ep1), others index 0.
fn bc7_mode6() -> [u8; 16] {
    let mut b = Bits(0, 0);
    b.put(0b100_0000, 7); // mode 6
    for (e0, e1) in [(0, 127), (0, 127), (0, 127), (127, 127)] {
        b.put(e0, 7);
        b.put(e1, 7);
    }
    b.put(1, 1); // p-bit ep0
    b.put(1, 1); // p-bit ep1
    b.put(0, 3); // texel 0 (anchor, 3 bits)
    b.put(15, 4); // texel 1
    assert!(b.1 <= 128);
    b.0.to_le_bytes()
}

#[test]
fn bc7_mode6_endpoints() {
    let img = decode(Format::Bc7, 4, 4, &bc7_mode6()).unwrap();
    assert_eq!(px(&img, 4, 0, 0), [1, 1, 1, 255]);
    assert_eq!(px(&img, 4, 1, 0), [255, 255, 255, 255]);
    assert_eq!(px(&img, 4, 2, 0), [1, 1, 1, 255]);
    assert_eq!(px(&img, 4, 3, 3), [1, 1, 1, 255]);
}

#[test]
fn astc_void_extent_all_sizes() {
    // Void-extent block (LDR): 0x1FC, D=0, reserved=11, all-ones extent,
    // then R,G,B,A as 16-bit values.
    let mut blk = vec![0xfc, 0xfd, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
    for c in [0xffffu16, 0x8000, 0x0000, 0xffff] {
        blk.extend_from_slice(&c.to_le_bytes());
    }
    let sizes = [
        (4u32, Format::Astc4x4),
        (5, Format::Astc5x5),
        (6, Format::Astc6x6),
        (8, Format::Astc8x8),
    ];
    for (n32, f) in sizes {
        let n = n32;
        let img = decode(f, n32, n32, &blk).unwrap();
        assert!(
            img.chunks(4).all(|p| p == [255, 128, 0, 255]),
            "ASTC {n}x{n}"
        );
    }
}

#[test]
fn etc2_rgb_differential() {
    // base RGB555 = (16,16,16), diff 0, table 0, diff bit set, indices 0.
    // 5->8 bit: (16<<3)|(16>>2) = 132; table 0 modifier for index 0 is +2.
    let blk = [0x80, 0x80, 0x80, 0x02, 0, 0, 0, 0];
    let img = decode(Format::Etc2Rgb, 4, 4, &blk).unwrap();
    assert!(img.chunks(4).all(|p| p == [134, 134, 134, 255]));
}

#[test]
fn etc2_rgba8_alpha_block() {
    // alpha: base 100, multiplier 1, table 0, every index 4 (modifier +2).
    let mut blk = vec![100, 0x10, 0x92, 0x49, 0x24, 0x92, 0x49, 0x24];
    blk.extend_from_slice(&[0x80, 0x80, 0x80, 0x02, 0, 0, 0, 0]);
    let img = decode(Format::Etc2Rgba8, 4, 4, &blk).unwrap();
    assert!(img.chunks(4).all(|p| p == [134, 134, 134, 102]));
}

#[test]
fn bc6h_decodes_without_error() {
    // Mode 1 header bits only; just checks the path returns 4x4 RGBA.
    let img = decode(Format::Bc6h, 4, 4, &[0u8; 16]).unwrap();
    assert_eq!(img.len(), 64);
}

#[test]
fn errors() {
    assert!(decode(Format::Bc1, 4, 4, &[0; 7]).is_err()); // too short
    assert!(decode(Format::Rgba32, 0, 4, &[]).is_err()); // zero size
}

#[test]
fn non_multiple_of_four_dimensions() {
    let img = decode(
        Format::Bc1,
        5,
        3,
        &[bc1_block(0xf800, 0), bc1_block(0xf800, 0)].concat(),
    );
    // 5x3 needs 2x1 blocks = 16 bytes.
    let img = img.unwrap();
    assert_eq!(img.len(), 5 * 3 * 4);
    assert_eq!(px(&img, 5, 4, 2), [255, 0, 0, 255]);
}

#[path = "tests_ext.rs"]
mod ext;
