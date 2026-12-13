//! `Font` (class 128): font metrics, atlas texture and embedded TTF/OTF bytes.

use super::ids;
use crate::fields::{get_string, i, opt_bytes, opt_f32, opt_i32, opt_model, Model, Residual};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `Font` (class 128).
#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    /// `m_Name`.
    pub name: String,
    /// `m_FontSize` (default `16`).
    pub font_size: i32,
    /// `m_LineSpacing` (default `0.0`).
    pub line_spacing: f32,
    /// `m_Texture`: glyph atlas `Texture2D` reference (default null).
    pub texture: PPtr,
    /// `m_FontData`: embedded TrueType/OpenType bytes (default empty).
    pub font_data: Vec<u8>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_Name",
    "m_FontSize",
    "m_LineSpacing",
    "m_Texture",
    "m_FontData",
];

impl Model for Font {
    fn from_val(v: &Val) -> Result<Font> {
        Ok(Font {
            name: get_string(v, "m_Name")?,
            font_size: opt_i32(v, "m_FontSize")?.unwrap_or(16),
            line_spacing: opt_f32(v, "m_LineSpacing")?.unwrap_or(0.0),
            texture: opt_model(v, "m_Texture")?.unwrap_or_default(),
            font_data: opt_bytes(v, "m_FontData")?.unwrap_or_default(),
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![("m_Name", Val::Str(self.name.clone()))];
        if self.rest.should_emit("m_FontSize") {
            f.push(("m_FontSize", i(self.font_size)));
        }
        if self.rest.should_emit("m_LineSpacing") {
            f.push(("m_LineSpacing", Val::F32(self.line_spacing)));
        }
        if self.rest.should_emit("m_Texture") {
            f.push(("m_Texture", self.texture.to_val()));
        }
        if self.rest.should_emit("m_FontData") {
            f.push(("m_FontData", Val::Bytes(self.font_data.clone())));
        }
        self.rest.assemble(f)
    }
}

impl Class for Font {
    const CLASS_ID: i32 = ids::FONT;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    #[test]
    fn font_round_trip() {
        let v = obj(vec![
            ("m_Name", Val::Str("Arial".into())),
            ("m_LineSpacing", Val::F32(18.5)),
            ("m_FontSize", i(24)),
            (
                "m_Texture",
                PPtr {
                    file_id: 0,
                    path_id: 300,
                }
                .to_val(),
            ),
            ("m_FontData", Val::Bytes(vec![0x00, 0x01, 0x00, 0x00])),
            ("m_Ascent", Val::F32(14.0)),
        ]);
        let font = Font::from_val(&v).expect("parse Font");
        assert_eq!(font.name, "Arial");
        assert_eq!(font.font_size, 24);
        assert_eq!(font.line_spacing, 18.5);
        assert_eq!(font.texture.path_id, 300);
        assert_eq!(font.font_data, vec![0x00, 0x01, 0x00, 0x00]);
        assert!(v.identical(&font.to_val()));
    }

    #[test]
    fn font_optional_defaults() {
        let v = obj(vec![("m_Name", Val::Str("MinimalFont".into()))]);
        let font = Font::from_val(&v).expect("parse minimal Font");
        assert_eq!(font.font_size, 16);
        assert_eq!(font.line_spacing, 0.0);
        assert!(font.texture.is_null());
        assert!(font.font_data.is_empty());
        assert!(v.identical(&font.to_val()));
    }
}

// ---------------------------------------------------------------------------
// Unity rich text and the built-in bitmap font
// ---------------------------------------------------------------------------
/// One styled run produced by [`parse_rich_text`].
#[derive(Debug, Clone, PartialEq)]
pub struct RichTextRun {
    pub text: String,
    pub color: [f32; 4],
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
}
// ---------------------------------------------------------------------------
// Unity Rich Text parser
// ---------------------------------------------------------------------------

/// Parse Unity rich-text tags (`<b>`, `<i>`, `<color=...>`, `<size=...>`) into styled runs.
pub fn parse_rich_text(input: &str, base_color: [f32; 4], base_size: f32) -> Vec<RichTextRun> {
    let mut runs: Vec<RichTextRun> = Vec::new();
    let mut color_stack = vec![base_color];
    let mut size_stack = vec![base_size];
    let mut bold_depth: usize = 0;
    let mut italic_depth: usize = 0;

    let mut buf = String::new();
    let flush = |buf: &mut String,
                 runs: &mut Vec<RichTextRun>,
                 color: [f32; 4],
                 size: f32,
                 bold: bool,
                 italic: bool| {
        if !buf.is_empty() {
            runs.push(RichTextRun {
                text: std::mem::take(buf),
                color,
                size,
                bold,
                italic,
            });
        }
    };

    let bytes = input.as_bytes();
    let mut pos = 0usize;
    while pos < input.len() {
        if bytes[pos] == b'<' {
            if let Some(rel_end) = input[pos + 1..].find('>') {
                let tag_end = pos + 1 + rel_end;
                let inner = input[pos + 1..tag_end].trim();
                let handled = apply_rich_tag(
                    inner,
                    &mut color_stack,
                    &mut size_stack,
                    &mut bold_depth,
                    &mut italic_depth,
                    &mut buf,
                    &mut runs,
                    base_color,
                    base_size,
                );
                if handled {
                    pos = tag_end + 1;
                    continue;
                }
            }
        }
        let ch = input[pos..].chars().next().unwrap();
        buf.push(ch);
        pos += ch.len_utf8();
    }

    flush(
        &mut buf,
        &mut runs,
        *color_stack.last().unwrap_or(&base_color),
        *size_stack.last().unwrap_or(&base_size),
        bold_depth > 0,
        italic_depth > 0,
    );
    runs
}

#[allow(clippy::too_many_arguments)]
fn apply_rich_tag(
    inner: &str,
    color_stack: &mut Vec<[f32; 4]>,
    size_stack: &mut Vec<f32>,
    bold_depth: &mut usize,
    italic_depth: &mut usize,
    buf: &mut String,
    runs: &mut Vec<RichTextRun>,
    base_color: [f32; 4],
    base_size: f32,
) -> bool {
    let flush_current = |buf: &mut String,
                         runs: &mut Vec<RichTextRun>,
                         color_stack: &[[f32; 4]],
                         size_stack: &[f32],
                         bold_depth: usize,
                         italic_depth: usize| {
        if !buf.is_empty() {
            runs.push(RichTextRun {
                text: std::mem::take(buf),
                color: *color_stack.last().unwrap_or(&base_color),
                size: *size_stack.last().unwrap_or(&base_size),
                bold: bold_depth > 0,
                italic: italic_depth > 0,
            });
        }
    };

    if inner.eq_ignore_ascii_case("b") {
        flush_current(
            buf,
            runs,
            color_stack,
            size_stack,
            *bold_depth,
            *italic_depth,
        );
        *bold_depth += 1;
        return true;
    }
    if inner.eq_ignore_ascii_case("/b") {
        flush_current(
            buf,
            runs,
            color_stack,
            size_stack,
            *bold_depth,
            *italic_depth,
        );
        *bold_depth = bold_depth.saturating_sub(1);
        return true;
    }
    if inner.eq_ignore_ascii_case("i") {
        flush_current(
            buf,
            runs,
            color_stack,
            size_stack,
            *bold_depth,
            *italic_depth,
        );
        *italic_depth += 1;
        return true;
    }
    if inner.eq_ignore_ascii_case("/i") {
        flush_current(
            buf,
            runs,
            color_stack,
            size_stack,
            *bold_depth,
            *italic_depth,
        );
        *italic_depth = italic_depth.saturating_sub(1);
        return true;
    }
    if inner.eq_ignore_ascii_case("/color") {
        flush_current(
            buf,
            runs,
            color_stack,
            size_stack,
            *bold_depth,
            *italic_depth,
        );
        if color_stack.len() > 1 {
            color_stack.pop();
        }
        return true;
    }
    if inner.eq_ignore_ascii_case("/size") {
        flush_current(
            buf,
            runs,
            color_stack,
            size_stack,
            *bold_depth,
            *italic_depth,
        );
        if size_stack.len() > 1 {
            size_stack.pop();
        }
        return true;
    }

    if let Some((tag, val)) = inner.split_once('=') {
        let tag = tag.trim();
        let val = val.trim().trim_matches('"').trim_matches('\'');
        if tag.eq_ignore_ascii_case("color") {
            if let Some(c) = parse_color_value(val, base_color[3]) {
                flush_current(
                    buf,
                    runs,
                    color_stack,
                    size_stack,
                    *bold_depth,
                    *italic_depth,
                );
                color_stack.push(c);
                return true;
            }
        } else if tag.eq_ignore_ascii_case("size") {
            if let Ok(sz) = val.parse::<f32>() {
                if sz.is_finite() && sz > 0.0 {
                    flush_current(
                        buf,
                        runs,
                        color_stack,
                        size_stack,
                        *bold_depth,
                        *italic_depth,
                    );
                    size_stack.push(sz);
                    return true;
                }
            }
        }
    }
    false
}

fn parse_color_value(val: &str, default_alpha: f32) -> Option<[f32; 4]> {
    if let Some(hex) = val.strip_prefix('#') {
        let bytes = hex.as_bytes();
        let hex_digit = |b: u8| -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        };
        let pair = |hi: u8, lo: u8| -> Option<f32> {
            Some(((hex_digit(hi)? << 4) | hex_digit(lo)?) as f32 / 255.0)
        };
        let nibble = |n: u8| -> Option<f32> {
            let v = hex_digit(n)?;
            Some(((v << 4) | v) as f32 / 255.0)
        };
        return match bytes.len() {
            3 => Some([
                nibble(bytes[0])?,
                nibble(bytes[1])?,
                nibble(bytes[2])?,
                default_alpha,
            ]),
            4 => Some([
                nibble(bytes[0])?,
                nibble(bytes[1])?,
                nibble(bytes[2])?,
                nibble(bytes[3])?,
            ]),
            6 => Some([
                pair(bytes[0], bytes[1])?,
                pair(bytes[2], bytes[3])?,
                pair(bytes[4], bytes[5])?,
                default_alpha,
            ]),
            8 => Some([
                pair(bytes[0], bytes[1])?,
                pair(bytes[2], bytes[3])?,
                pair(bytes[4], bytes[5])?,
                pair(bytes[6], bytes[7])?,
            ]),
            _ => None,
        };
    }

    let c = match val.to_ascii_lowercase().as_str() {
        "red" => [1.0, 0.0, 0.0, default_alpha],
        "green" => [0.0, 0.5019608, 0.0, default_alpha],
        "lime" => [0.0, 1.0, 0.0, default_alpha],
        "blue" => [0.0, 0.0, 1.0, default_alpha],
        "white" => [1.0, 1.0, 1.0, default_alpha],
        "black" => [0.0, 0.0, 0.0, default_alpha],
        "yellow" => [1.0, 1.0, 0.0, default_alpha],
        "cyan" | "aqua" => [0.0, 1.0, 1.0, default_alpha],
        "magenta" | "fuchsia" => [1.0, 0.0, 1.0, default_alpha],
        "orange" => [1.0, 0.64705884, 0.0, default_alpha],
        "grey" | "gray" => [0.5019608, 0.5019608, 0.5019608, default_alpha],
        "silver" => [0.7529412, 0.7529412, 0.7529412, default_alpha],
        "maroon" => [0.5019608, 0.0, 0.0, default_alpha],
        "olive" => [0.5019608, 0.5019608, 0.0, default_alpha],
        "navy" => [0.0, 0.0, 0.5019608, default_alpha],
        "teal" => [0.0, 0.5019608, 0.5019608, default_alpha],
        "purple" => [0.5019608, 0.0, 0.5019608, default_alpha],
        "brown" => [0.64705884, 0.16470589, 0.16470589, default_alpha],
        "darkblue" => [0.0, 0.0, 0.627451, default_alpha],
        "lightblue" => [0.6784314, 0.84705883, 0.9019608, default_alpha],
        _ => return None,
    };
    Some(c)
}
// ---------------------------------------------------------------------------
// Built-in 8x8 ASCII bitmap font (0x20..=0x7E)
// ---------------------------------------------------------------------------

/// Return the 8-row MSB-first bitmap for `ch`, or a hollow box for non-ASCII glyphs.
pub fn builtin_glyph_rows(ch: char) -> [u8; 8] {
    let code = ch as u32;
    if (0x20..=0x7E).contains(&code) {
        FONT_8X8[(code - 0x20) as usize]
    } else {
        // Fallback replacement box for unknown glyphs when no TTF font covers them.
        [0x7E, 0x42, 0x42, 0x42, 0x42, 0x42, 0x7E, 0x00]
    }
}

/// Crisp 8x8 monochrome ASCII bitmap font covering 0x20 (' ') through 0x7E ('~').
/// Bit 7 (0x80) is the leftmost pixel; row 0 is the top row.
const FONT_8X8: [[u8; 8]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x20 ' '
    [0x18, 0x3C, 0x3C, 0x18, 0x18, 0x00, 0x18, 0x00], // 0x21 '!'
    [0x66, 0x66, 0x24, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x22 '"'
    [0x6C, 0x6C, 0xFE, 0x6C, 0xFE, 0x6C, 0x6C, 0x00], // 0x23 '#'
    [0x18, 0x3E, 0x60, 0x3C, 0x06, 0x7C, 0x18, 0x00], // 0x24 '$'
    [0x00, 0xC6, 0xCC, 0x18, 0x30, 0x66, 0xC6, 0x00], // 0x25 '%'
    [0x38, 0x6C, 0x38, 0x76, 0xDC, 0xCC, 0x76, 0x00], // 0x26 '&'
    [0x18, 0x18, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x27 '\''
    [0x0C, 0x18, 0x30, 0x30, 0x30, 0x18, 0x0C, 0x00], // 0x28 '('
    [0x30, 0x18, 0x0C, 0x0C, 0x0C, 0x18, 0x30, 0x00], // 0x29 ')'
    [0x00, 0x66, 0x3C, 0xFF, 0x3C, 0x66, 0x00, 0x00], // 0x2A '*'
    [0x00, 0x18, 0x18, 0x7E, 0x18, 0x18, 0x00, 0x00], // 0x2B '+'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x30], // 0x2C ','
    [0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00], // 0x2D '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x18, 0x18, 0x00], // 0x2E '.'
    [0x06, 0x0C, 0x18, 0x30, 0x60, 0xC0, 0x80, 0x00], // 0x2F '/'
    [0x7C, 0xC6, 0xCE, 0xDE, 0xF6, 0xE6, 0x7C, 0x00], // 0x30 '0'
    [0x18, 0x38, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x00], // 0x31 '1'
    [0x7C, 0xC6, 0x06, 0x1C, 0x30, 0x66, 0xFE, 0x00], // 0x32 '2'
    [0x7C, 0xC6, 0x06, 0x3C, 0x06, 0xC6, 0x7C, 0x00], // 0x33 '3'
    [0x1C, 0x3C, 0x6C, 0xCC, 0xFE, 0x0C, 0x1E, 0x00], // 0x34 '4'
    [0xFE, 0xC0, 0xFC, 0x06, 0x06, 0xC6, 0x7C, 0x00], // 0x35 '5'
    [0x38, 0x60, 0xC0, 0xFC, 0xC6, 0xC6, 0x7C, 0x00], // 0x36 '6'
    [0xFE, 0xC6, 0x0C, 0x18, 0x30, 0x30, 0x30, 0x00], // 0x37 '7'
    [0x7C, 0xC6, 0xC6, 0x7C, 0xC6, 0xC6, 0x7C, 0x00], // 0x38 '8'
    [0x7C, 0xC6, 0xC6, 0x7E, 0x06, 0x0C, 0x78, 0x00], // 0x39 '9'
    [0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x00], // 0x3A ':'
    [0x00, 0x18, 0x18, 0x00, 0x00, 0x18, 0x18, 0x30], // 0x3B ';'
    [0x0C, 0x18, 0x30, 0x60, 0x30, 0x18, 0x0C, 0x00], // 0x3C '<'
    [0x00, 0x00, 0x7E, 0x00, 0x00, 0x7E, 0x00, 0x00], // 0x3D '='
    [0x60, 0x30, 0x18, 0x0C, 0x18, 0x30, 0x60, 0x00], // 0x3E '>'
    [0x7C, 0xC6, 0x0C, 0x18, 0x18, 0x00, 0x18, 0x00], // 0x3F '?'
    [0x7C, 0xC6, 0xDE, 0xDE, 0xDE, 0xC0, 0x78, 0x00], // 0x40 '@'
    [0x38, 0x6C, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0x00], // 0x41 'A'
    [0xFC, 0x66, 0x66, 0x7C, 0x66, 0x66, 0xFC, 0x00], // 0x42 'B'
    [0x3C, 0x66, 0xC0, 0xC0, 0xC0, 0x66, 0x3C, 0x00], // 0x43 'C'
    [0xF8, 0x6C, 0x66, 0x66, 0x66, 0x6C, 0xF8, 0x00], // 0x44 'D'
    [0xFE, 0x62, 0x68, 0x78, 0x68, 0x62, 0xFE, 0x00], // 0x45 'E'
    [0xFE, 0x62, 0x68, 0x78, 0x68, 0x60, 0xF0, 0x00], // 0x46 'F'
    [0x3C, 0x66, 0xC0, 0xC0, 0xCE, 0x66, 0x3E, 0x00], // 0x47 'G'
    [0xC6, 0xC6, 0xC6, 0xFE, 0xC6, 0xC6, 0xC6, 0x00], // 0x48 'H'
    [0x3C, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 0x49 'I'
    [0x1E, 0x0C, 0x0C, 0x0C, 0xCC, 0xCC, 0x78, 0x00], // 0x4A 'J'
    [0xE6, 0x66, 0x6C, 0x78, 0x6C, 0x66, 0xE6, 0x00], // 0x4B 'K'
    [0xF0, 0x60, 0x60, 0x60, 0x62, 0x66, 0xFE, 0x00], // 0x4C 'L'
    [0xC6, 0xEE, 0xFE, 0xFE, 0xD6, 0xC6, 0xC6, 0x00], // 0x4D 'M'
    [0xC6, 0xE6, 0xF6, 0xDE, 0xCE, 0xC6, 0xC6, 0x00], // 0x4E 'N'
    [0x7C, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00], // 0x4F 'O'
    [0xFC, 0x66, 0x66, 0x7C, 0x60, 0x60, 0xF0, 0x00], // 0x50 'P'
    [0x7C, 0xC6, 0xC6, 0xC6, 0xD6, 0xDE, 0x7C, 0x0E], // 0x51 'Q'
    [0xFC, 0x66, 0x66, 0x7C, 0x6C, 0x66, 0xE6, 0x00], // 0x52 'R'
    [0x7C, 0xC6, 0x60, 0x38, 0x0C, 0xC6, 0x7C, 0x00], // 0x53 'S'
    [0x7E, 0x5A, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 0x54 'T'
    [0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0xC6, 0x7C, 0x00], // 0x55 'U'
    [0xC6, 0xC6, 0xC6, 0xC6, 0x6C, 0x38, 0x10, 0x00], // 0x56 'V'
    [0xC6, 0xC6, 0xD6, 0xFE, 0xFE, 0xEE, 0xC6, 0x00], // 0x57 'W'
    [0xC6, 0x6C, 0x38, 0x38, 0x6C, 0xC6, 0xC6, 0x00], // 0x58 'X'
    [0x66, 0x66, 0x66, 0x3C, 0x18, 0x18, 0x3C, 0x00], // 0x59 'Y'
    [0xFE, 0xC6, 0x8C, 0x18, 0x32, 0x66, 0xFE, 0x00], // 0x5A 'Z'
    [0x3C, 0x30, 0x30, 0x30, 0x30, 0x30, 0x3C, 0x00], // 0x5B '['
    [0xC0, 0x60, 0x30, 0x18, 0x0C, 0x06, 0x02, 0x00], // 0x5C '\\'
    [0x3C, 0x0C, 0x0C, 0x0C, 0x0C, 0x0C, 0x3C, 0x00], // 0x5D ']'
    [0x10, 0x38, 0x6C, 0xC6, 0x00, 0x00, 0x00, 0x00], // 0x5E '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF], // 0x5F '_'
    [0x30, 0x18, 0x0C, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x60 '`'
    [0x00, 0x00, 0x78, 0x0C, 0x7C, 0xCC, 0x76, 0x00], // 0x61 'a'
    [0xE0, 0x60, 0x7C, 0x66, 0x66, 0x66, 0xDC, 0x00], // 0x62 'b'
    [0x00, 0x00, 0x7C, 0xC6, 0xC0, 0xC6, 0x7C, 0x00], // 0x63 'c'
    [0x1C, 0x0C, 0x7C, 0xCC, 0xCC, 0xCC, 0x76, 0x00], // 0x64 'd'
    [0x00, 0x00, 0x7C, 0xC6, 0xFE, 0xC0, 0x7C, 0x00], // 0x65 'e'
    [0x38, 0x6C, 0x60, 0xF8, 0x60, 0x60, 0xF0, 0x00], // 0x66 'f'
    [0x00, 0x00, 0x76, 0xCC, 0xCC, 0x7C, 0x0C, 0xF8], // 0x67 'g'
    [0xE0, 0x60, 0x6C, 0x76, 0x66, 0x66, 0xE6, 0x00], // 0x68 'h'
    [0x18, 0x00, 0x38, 0x18, 0x18, 0x18, 0x3C, 0x00], // 0x69 'i'
    [0x06, 0x00, 0x0E, 0x06, 0x06, 0x66, 0x66, 0x3C], // 0x6A 'j'
    [0xE0, 0x60, 0x66, 0x6C, 0x78, 0x6C, 0xE6, 0x00], // 0x6B 'k'
    [0x38, 0x18, 0x18, 0x18, 0x18, 0x18, 0x3C, 0x00], // 0x6C 'l'
    [0x00, 0x00, 0xEC, 0xFE, 0xD6, 0xD6, 0xC6, 0x00], // 0x6D 'm'
    [0x00, 0x00, 0xDC, 0x66, 0x66, 0x66, 0x66, 0x00], // 0x6E 'n'
    [0x00, 0x00, 0x7C, 0xC6, 0xC6, 0xC6, 0x7C, 0x00], // 0x6F 'o'
    [0x00, 0x00, 0xDC, 0x66, 0x66, 0x7C, 0x60, 0xF0], // 0x70 'p'
    [0x00, 0x00, 0x76, 0xCC, 0xCC, 0x7C, 0x0C, 0x1E], // 0x71 'q'
    [0x00, 0x00, 0xDC, 0x76, 0x60, 0x60, 0xF0, 0x00], // 0x72 'r'
    [0x00, 0x00, 0x7C, 0xC0, 0x7C, 0x06, 0xFC, 0x00], // 0x73 's'
    [0x30, 0x30, 0x7C, 0x30, 0x30, 0x36, 0x1C, 0x00], // 0x74 't'
    [0x00, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0x76, 0x00], // 0x75 'u'
    [0x00, 0x00, 0xC6, 0xC6, 0x6C, 0x38, 0x10, 0x00], // 0x76 'v'
    [0x00, 0x00, 0xC6, 0xD6, 0xFE, 0xFE, 0x6C, 0x00], // 0x77 'w'
    [0x00, 0x00, 0xC6, 0x6C, 0x38, 0x6C, 0xC6, 0x00], // 0x78 'x'
    [0x00, 0x00, 0xC6, 0xC6, 0xC6, 0x7E, 0x06, 0xFC], // 0x79 'y'
    [0x00, 0x00, 0xFE, 0x8C, 0x18, 0x32, 0xFE, 0x00], // 0x7A 'z'
    [0x0E, 0x18, 0x18, 0x70, 0x18, 0x18, 0x0E, 0x00], // 0x7B '{'
    [0x18, 0x18, 0x18, 0x00, 0x18, 0x18, 0x18, 0x00], // 0x7C '|'
    [0x70, 0x18, 0x18, 0x0E, 0x18, 0x18, 0x70, 0x00], // 0x7D '}'
    [0x76, 0xDC, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // 0x7E '~'
];

#[cfg(test)]
mod rich_text_tests {
    use super::*;

    #[test]
    fn plain_text_is_one_run() {
        let runs = parse_rich_text("hello", [1.0, 1.0, 1.0, 1.0], 16.0);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].text, "hello");
        assert!(!runs[0].bold && !runs[0].italic);
    }

    #[test]
    fn tags_split_runs_and_stack_styles() {
        let runs = parse_rich_text(
            "<b><color=#ff0000>red bold</color></b> tail",
            [1.0; 4],
            12.0,
        );
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].text, "red bold");
        assert_eq!(runs[0].color, [1.0, 0.0, 0.0, 1.0]);
        assert!(runs[0].bold);
        assert_eq!(runs[1].text, " tail");
        assert_eq!(runs[1].color, [1.0; 4]);
        assert!(!runs[1].bold);
    }

    #[test]
    fn size_tag_changes_the_run_size() {
        let runs = parse_rich_text("<size=32>big</size>x", [1.0; 4], 14.0);
        assert_eq!(runs[0].size, 32.0);
        assert_eq!(runs[1].size, 14.0);
    }

    #[test]
    fn color_values_accept_hex_and_names() {
        assert_eq!(parse_color_value("#f00", 1.0), Some([1.0, 0.0, 0.0, 1.0]));
        assert_eq!(
            parse_color_value("#ffff0000", 1.0),
            Some([1.0, 1.0, 0.0, 0.0])
        );
        assert_eq!(parse_color_value("lime", 0.5), Some([0.0, 1.0, 0.0, 0.5]));
        assert_eq!(parse_color_value("not-a-color", 1.0), None);
    }

    #[test]
    fn builtin_font_covers_ascii_and_falls_back() {
        assert_ne!(builtin_glyph_rows('A'), builtin_glyph_rows('\u{e000}'));
        assert_eq!(
            builtin_glyph_rows('\u{e000}'),
            [0x7E, 0x42, 0x42, 0x42, 0x42, 0x42, 0x7E, 0x00]
        );
    }
}
