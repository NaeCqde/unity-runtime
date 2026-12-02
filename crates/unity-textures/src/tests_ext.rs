//! Tests for review fixes: limits, new formats, flipping.

use crate::{Format, decode, flip_rows};

#[test]
fn astc_cannot_be_constructed_with_zero_footprint() {
    // Closed enum: every variant has a non-zero footprint, nothing panics.
    for f in [
        Format::Astc4x4,
        Format::Astc5x5,
        Format::Astc6x6,
        Format::Astc8x8,
        Format::Astc10x10,
        Format::Astc12x12,
    ] {
        let n = f.astc_footprint().unwrap();
        assert!(n >= 4);
        assert!(f.data_len(1, 1).is_ok());
    }
}

#[test]
fn oversized_dimensions_rejected_before_allocating() {
    assert!(decode(Format::Rgba32, 16385, 1, &[]).is_err());
    assert!(decode(Format::Bc1, 1, 16385, &[]).is_err());
    assert!(decode(Format::Bc7, u32::MAX, u32::MAX, &[]).is_err());
    assert!(decode(Format::Astc4x4, u32::MAX, 4, &[]).is_err());
    // 16384 x 16384 = 2^28 passes the dimension check; fails only on missing data.
    let e = decode(Format::Bc1, 16384, 16384, &[])
        .unwrap_err()
        .to_string();
    assert!(e.contains("needs"), "{e}");
}

#[test]
fn output_orientation_flip() {
    // 1x2 R8: Unity row 0 (bottom) = 10, row 1 (top) = 20.
    let mut img = decode(Format::R8, 1, 2, &[10, 20]).unwrap();
    assert_eq!(img[0], 10);
    flip_rows(&mut img, 1, 2).unwrap();
    assert_eq!(img[0], 20);
    assert_eq!(img[4], 10);
}

#[test]
fn two_channel_and_float_formats() {
    assert_eq!(decode(Format::Rg16, 1, 1, &[7, 9]).unwrap(), [7, 9, 0, 255]);
    // half: 1.0 = 0x3c00, 0.5 = 0x3800
    assert_eq!(
        decode(Format::RHalf, 1, 1, &[0x00, 0x3c]).unwrap(),
        [255, 0, 0, 255]
    );
    assert_eq!(
        decode(Format::RgHalf, 1, 1, &[0x00, 0x3c, 0x00, 0x38]).unwrap(),
        [255, 128, 0, 255]
    );
    let f = |v: f32| v.to_le_bytes();
    assert_eq!(
        decode(Format::RFloat, 1, 1, &f(2.0)).unwrap(),
        [255, 0, 0, 255]
    );
    let rg = [f(0.5), f(-1.0)].concat();
    assert_eq!(
        decode(Format::RgFloat, 1, 1, &rg).unwrap(),
        [128, 0, 0, 255]
    );
    let rgba = [f(1.0), f(0.0), f(0.5), f(f32::NAN)].concat();
    assert_eq!(
        decode(Format::RgbaFloat, 1, 1, &rgba).unwrap(),
        [255, 0, 128, 0]
    );
}

#[test]
fn etc1_matches_etc2_rgb_on_same_block() {
    let blk = [0x80, 0x80, 0x80, 0x02, 0, 0, 0, 0];
    let img = decode(Format::Etc1, 4, 4, &blk).unwrap();
    assert!(img.chunks(4).all(|p| p == [134, 134, 134, 255]));
}

#[test]
fn eac_channels() {
    // Same alpha-style block as the ETC2 RGBA8 test. The crate's EAC decoder
    // returns values near 102 that vary a little per texel, so check ranges.
    let alpha = [100u8, 0x10, 0x92, 0x49, 0x24, 0x92, 0x49, 0x24];
    let r = decode(Format::EacR, 4, 4, &alpha).unwrap();
    assert!(
        r.chunks(4)
            .all(|q| (85..=115).contains(&q[0]) && q[1] == 0 && q[2] == 0 && q[3] == 255)
    );
    let rg = decode(Format::EacRg, 4, 4, &[alpha, alpha].concat()).unwrap();
    for (a, b) in rg.chunks(4).zip(r.chunks(4)) {
        assert_eq!((a[0], a[1], a[2]), (b[0], b[0], 0));
    }
}

#[test]
fn atc_decodes_solid_block() {
    // ATC RGB4: block of zeros decodes to a uniform opaque colour.
    let img = decode(Format::AtcRgb4, 4, 4, &[0; 8]).unwrap();
    assert_eq!(img.len(), 64);
    assert!(img.chunks(4).all(|q| q[3] == 255 && q == &img[..4]));
    assert_eq!(decode(Format::AtcRgba8, 4, 4, &[0; 16]).unwrap().len(), 64);
}

#[test]
fn pvrtc_sizes_and_grid() {
    let img = decode(Format::Pvrtc4bpp, 8, 8, &[0; 32]).unwrap();
    assert_eq!(img.len(), 8 * 8 * 4);
    assert_eq!(
        decode(Format::Pvrtc2bpp, 16, 8, &[0; 32]).unwrap().len(),
        16 * 8 * 4
    );
    // 12 px wide -> 3 blocks: not a power of two, must be an error not a panic.
    assert!(decode(Format::Pvrtc4bpp, 12, 4, &[0; 24]).is_err());
}

#[test]
fn crunch_garbage_is_a_named_error() {
    let e = decode(Format::Dxt5Crunched, 4, 4, &[1, 2, 3, 4])
        .unwrap_err()
        .to_string();
    assert!(e.contains("Dxt5Crunched"), "{e}");
    assert!(decode(Format::Dxt1Crunched, 4, 4, &[]).is_err());
}
