//! Dynamic CPU glyph atlas, rich-text parser and text layout engine for uGUI `Text`.
//!
//! # Atlas row order and UV convention
//!
//! [`GlyphAtlas`] stores pixels **top-down**: row `0` is the visual top of each glyph (`v = 0.0`)
//! and row `height - 1` is the visual bottom (`v = 1.0`). Each pixel is white RGB
//! `(255, 255, 255)` with coverage in the alpha channel so vertex or material colour tints text
//! cleanly without premultiplied artifacts.
//!
//! - In 2D screen space (`UiDrawList`, Y-down): top-left uses `[uv_min[0], uv_min[1]]`,
//!   bottom-right uses `[uv_max[0], uv_max[1]]`.
//! - In 3D world space (`RenderMesh`, +Y-up): top (`+Y`) vertices use `v = uv_min[1]` (`y0 / h`)
//!   and bottom (`-Y`) vertices use `v = uv_max[1]` (`y1 / h`), keeping 3D text right-side-up.

use std::collections::HashMap;

use super::{UguiFont, UguiText};

// The rich-text parser and the built-in bitmap font are Unity UGUI semantics and live in
// unity-asset next to the typed `Font`; this crate only lays out and atlases the runs.
pub use unity_asset_model::classes::font::{builtin_glyph_rows, parse_rich_text, RichTextRun};

const INITIAL_ATLAS_SIZE: u32 = 512;
const MAX_ATLAS_SIZE: u32 = 2048;
const GLYPH_PADDING: u32 = 1;

/// One laid-out glyph quad relative to the top-left of the text rect (Y-down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PositionedGlyph {
    /// Left X offset from the text rect's left edge.
    pub x: f32,
    /// Top Y offset from the text rect's top edge (Y-down).
    pub y: f32,
    /// Glyph quad width.
    pub w: f32,
    /// Glyph quad height.
    pub h: f32,
    /// Top-left atlas UV `[u0, v_top]` (`v_top = y0 / atlas_h`).
    pub uv_min: [f32; 2],
    /// Bottom-right atlas UV `[u1, v_bottom]` (`v_bottom = y1 / atlas_h`).
    pub uv_max: [f32; 2],
    /// Linear RGBA tint colour for this glyph (including rich-text `<color>`).
    pub color: [f32; 4],
    /// Whether this glyph should be drawn with a slight italic shear.
    pub italic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    /// `Some(font_cache_id)` for a `fontdue` font, `None` for the built-in 8x8 bitmap font.
    font_id: Option<u64>,
    ch: char,
    px: u16,
    bold: bool,
}

#[derive(Debug, Clone, Copy)]
struct CachedGlyph {
    /// Packed pixel rect `[x0, y0, w, h]` inside the atlas.
    atlas_rect: [u32; 4],
    /// Horizontal offset from pen X to glyph left edge (in rasterized pixels).
    xmin: f32,
    /// Vertical offset from baseline (positive = up in rasterized pixels).
    ymin: f32,
    /// Horizontal pen advance (in rasterized pixels).
    advance: f32,
    /// Ascent reference used when placing glyph relative to line top.
    ascent: f32,
}

/// Dynamic CPU RGBA8 glyph atlas with built-in 8×8 ASCII fallback and optional `fontdue` TTF/OTF
/// rasterization (`fonts` feature).
pub struct GlyphAtlas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    cursor_x: u32,
    cursor_y: u32,
    shelf_height: u32,
    version: u64,
    glyphs: HashMap<GlyphKey, CachedGlyph>,
    #[cfg(feature = "fonts")]
    parsed_fonts: HashMap<u64, Option<fontdue::Font>>,
}

impl std::fmt::Debug for GlyphAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphAtlas")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("version", &self.version)
            .field("cached_glyphs", &self.glyphs.len())
            .finish()
    }
}

impl Default for GlyphAtlas {
    fn default() -> Self {
        Self::new()
    }
}

impl GlyphAtlas {
    /// Create a new empty `512 × 512` RGBA8 glyph atlas.
    pub fn new() -> Self {
        let size = INITIAL_ATLAS_SIZE;
        Self {
            width: size,
            height: size,
            pixels: vec![0u8; (size * size * 4) as usize],
            cursor_x: GLYPH_PADDING,
            cursor_y: GLYPH_PADDING,
            shelf_height: 0,
            version: 0,
            glyphs: HashMap::new(),
            #[cfg(feature = "fonts")]
            parsed_fonts: HashMap::new(),
        }
    }

    /// Monotonically increasing counter incremented whenever new glyphs are rasterized or the
    /// atlas grows. Upload the atlas texture to the GPU whenever `version()` changes.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Current atlas pixel width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Current atlas pixel height.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Raw top-down RGBA8 pixel buffer (`width * height * 4` bytes).
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Lay out `text` inside a rectangle of `rect_size` (`[width, height]`), scaling font sizes
    /// by `scale` (`canvas_scale` for screen space, `1.0` for world space).
    ///
    /// Returned glyph coordinates are relative to the top-left of the text rectangle (Y-down).
    pub fn layout_text(
        &mut self,
        text: &UguiText,
        fonts: &[UguiFont],
        rect_size: [f32; 2],
        scale: f32,
    ) -> Vec<PositionedGlyph> {
        if text.text.is_empty() {
            return Vec::new();
        }
        let scale = scale.max(1e-4);
        let base_size = (text.font_size.max(1.0)) * scale;
        let runs = if text.rich_text {
            parse_rich_text(&text.text, text.color, base_size)
        } else {
            vec![RichTextRun {
                text: text.text.clone(),
                color: text.color,
                size: base_size,
                bold: false,
                italic: false,
            }]
        };
        if runs.is_empty() {
            return Vec::new();
        }

        let font_data = text
            .font
            .and_then(|idx| fonts.get(idx))
            .map(|f| (text.font.unwrap(), f.data.as_slice()));

        // Flatten runs into per-character tokens with metrics so wrapping preserves rich-text style.
        struct ShapedChar {
            ch: char,
            glyph: CachedGlyph,
            /// Scale from rasterized pixels to layout units.
            unit_scale: f32,
            font_size: f32,
            color: [f32; 4],
            italic: bool,
        }

        let mut tokens: Vec<ShapedChar> = Vec::new();
        for run in &runs {
            let eff_size = (run.size.max(1.0) / base_size) * base_size;
            let raster_px = eff_size.clamp(6.0, 128.0).round() as u16;
            let unit_scale = eff_size / (raster_px as f32);
            for ch in run.text.chars() {
                if ch == '\r' {
                    continue;
                }
                if ch == '\n' {
                    tokens.push(ShapedChar {
                        ch: '\n',
                        glyph: CachedGlyph {
                            atlas_rect: [0; 4],
                            xmin: 0.0,
                            ymin: 0.0,
                            advance: 0.0,
                            ascent: raster_px as f32 * 0.8,
                        },
                        unit_scale,
                        font_size: eff_size,
                        color: run.color,
                        italic: run.italic,
                    });
                    continue;
                }
                let glyph = self.get_or_rasterize(font_data, ch, raster_px, run.bold);
                tokens.push(ShapedChar {
                    ch,
                    glyph,
                    unit_scale,
                    font_size: eff_size,
                    color: run.color,
                    italic: run.italic,
                });
            }
        }

        // Break tokens into lines with word wrapping when enabled.
        struct Line {
            start: usize,
            end: usize,
            width: f32,
            max_font_size: f32,
            max_ascent: f32,
        }

        let max_w = rect_size[0];
        let mut lines: Vec<Line> = Vec::new();
        let mut i = 0usize;
        while i < tokens.len() {
            if tokens[i].ch == '\n' {
                lines.push(Line {
                    start: i,
                    end: i,
                    width: 0.0,
                    max_font_size: tokens[i].font_size,
                    max_ascent: tokens[i].glyph.ascent * tokens[i].unit_scale,
                });
                i += 1;
                continue;
            }

            let line_start = i;
            let mut line_end = i;
            let mut line_w = 0.0f32;
            let mut max_fs = base_size;
            let mut max_asc = base_size * 0.8;
            let mut last_break_idx: Option<(usize, f32)> = None;
            let mut hit_newline = false;

            while i < tokens.len() {
                let tok = &tokens[i];
                if tok.ch == '\n' {
                    hit_newline = true;
                    i += 1;
                    break;
                }
                let adv = tok.glyph.advance * tok.unit_scale;
                let next_w = line_w + adv;

                if text.wrap && max_w > 0.0 && next_w > max_w && i > line_start {
                    if let Some((brk, brk_w)) = last_break_idx {
                        line_end = brk;
                        line_w = brk_w;
                        // Advance past the whitespace character that triggered the break.
                        i = brk;
                        while i < tokens.len() && tokens[i].ch == ' ' {
                            i += 1;
                        }
                    } else {
                        // Single word wider than the rect: break mid-word.
                        line_end = i;
                    }
                    break;
                }

                if tok.ch == ' ' {
                    last_break_idx = Some((i, line_w));
                }
                line_w = next_w;
                max_fs = max_fs.max(tok.font_size);
                max_asc = max_asc.max(tok.glyph.ascent * tok.unit_scale);
                i += 1;
                line_end = i;
            }

            // Trim trailing spaces from wrapped line width so center/right alignment is exact.
            while line_end > line_start && tokens[line_end - 1].ch == ' ' {
                let trimmed = &tokens[line_end - 1];
                line_w = (line_w - trimmed.glyph.advance * trimmed.unit_scale).max(0.0);
                line_end -= 1;
            }

            lines.push(Line {
                start: line_start,
                end: line_end,
                width: line_w,
                max_font_size: max_fs,
                max_ascent: max_asc,
            });

            // If the text ended with an explicit trailing newline, add an empty final line.
            if hit_newline && i == tokens.len() {
                lines.push(Line {
                    start: i,
                    end: i,
                    width: 0.0,
                    max_font_size: base_size,
                    max_ascent: base_size * 0.8,
                });
            }
        }

        if lines.is_empty() {
            return Vec::new();
        }

        let line_spacing = text.line_spacing.max(0.1);
        let line_heights: Vec<f32> = lines
            .iter()
            .map(|l| l.max_font_size * 1.2 * line_spacing)
            .collect();
        let total_height: f32 = line_heights.iter().sum();

        let start_y = match text.alignment.vertical() {
            0 => 0.0,
            1 => (rect_size[1] - total_height) * 0.5,
            _ => rect_size[1] - total_height,
        };

        let inv_w = 1.0 / self.width as f32;
        let inv_h = 1.0 / self.height as f32;

        let mut out = Vec::with_capacity(tokens.len());
        let mut cursor_y = start_y;
        for (line_idx, line) in lines.iter().enumerate() {
            let lh = line_heights[line_idx];
            if text.overflow_truncate && rect_size[1] > 0.0 {
                if cursor_y + lh < 0.0 {
                    cursor_y += lh;
                    continue;
                }
                if cursor_y > rect_size[1] {
                    break;
                }
            }

            let start_x = match text.alignment.horizontal() {
                0 => 0.0,
                1 => (rect_size[0] - line.width) * 0.5,
                _ => rect_size[0] - line.width,
            };

            let baseline_y = cursor_y + line.max_ascent;
            let mut pen_x = start_x;

            for tok in &tokens[line.start..line.end] {
                let g = tok.glyph;
                let s = tok.unit_scale;
                let [ax, ay, aw, ah] = g.atlas_rect;
                if aw > 0 && ah > 0 {
                    let gx = pen_x + g.xmin * s;
                    let gw = aw as f32 * s;
                    let gh = ah as f32 * s;
                    // ymin is distance from baseline to glyph bottom (positive = above baseline).
                    let gy = baseline_y - (g.ymin + ah as f32) * s;

                    let skip_v = text.overflow_truncate
                        && rect_size[1] > 0.0
                        && (gy + gh < 0.0 || gy > rect_size[1]);
                    let skip_h = text.overflow_truncate
                        && !text.wrap
                        && rect_size[0] > 0.0
                        && (gx + gw < 0.0 || gx > rect_size[0]);

                    if !skip_v && !skip_h {
                        out.push(PositionedGlyph {
                            x: gx,
                            y: gy,
                            w: gw,
                            h: gh,
                            uv_min: [ax as f32 * inv_w, ay as f32 * inv_h],
                            uv_max: [(ax + aw) as f32 * inv_w, (ay + ah) as f32 * inv_h],
                            color: tok.color,
                            italic: tok.italic,
                        });
                    }
                }
                pen_x += g.advance * s;
            }
            cursor_y += lh;
        }

        out
    }

    fn get_or_rasterize(
        &mut self,
        font_data: Option<(usize, &[u8])>,
        ch: char,
        px: u16,
        bold: bool,
    ) -> CachedGlyph {
        #[cfg(feature = "fonts")]
        if let Some((font_idx, bytes)) = font_data {
            if !bytes.is_empty() {
                let font_id = hash_font_key(font_idx, bytes);
                let key = GlyphKey {
                    font_id: Some(font_id),
                    ch,
                    px,
                    bold,
                };
                if let Some(&cached) = self.glyphs.get(&key) {
                    return cached;
                }
                self.parsed_fonts.entry(font_id).or_insert_with(|| {
                    fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).ok()
                });
                if let Some(Some(font)) = self.parsed_fonts.get(&font_id) {
                    if font.lookup_glyph_index(ch) != 0 {
                        let (metrics, mut bitmap) = font.rasterize(ch, px as f32);
                        let ascent = font
                            .horizontal_line_metrics(px as f32)
                            .map(|m| m.ascent)
                            .unwrap_or(px as f32 * 0.8);
                        let mut bw = metrics.width as u32;
                        let bh = metrics.height as u32;
                        if bold && bw > 0 && bh > 0 {
                            bitmap = dilate_bold(&bitmap, bw, bh);
                            bw += 1;
                        }
                        let atlas_rect = self.pack_bitmap(bw, bh, &bitmap);
                        let cached = CachedGlyph {
                            atlas_rect,
                            xmin: metrics.xmin as f32,
                            ymin: metrics.ymin as f32,
                            advance: metrics.advance_width + if bold { 1.0 } else { 0.0 },
                            ascent,
                        };
                        self.glyphs.insert(key, cached);
                        return cached;
                    }
                }
            }
        }
        #[cfg(not(feature = "fonts"))]
        let _ = font_data;

        // Fallback: built-in 8x8 ASCII bitmap font.
        let key = GlyphKey {
            font_id: None,
            ch,
            px,
            bold,
        };
        if let Some(&cached) = self.glyphs.get(&key) {
            return cached;
        }
        let cached = self.rasterize_builtin_8x8(ch, px, bold);
        self.glyphs.insert(key, cached);
        cached
    }

    fn rasterize_builtin_8x8(&mut self, ch: char, px: u16, bold: bool) -> CachedGlyph {
        let px_f = px as f32;
        let cell_h = px.max(6) as u32;
        let cell_w = ((px_f * 0.65).round() as u32).max(5);
        let spacing = ((px_f * 0.12).round()).max(1.0);
        let advance = cell_w as f32 + spacing + if bold { 1.0 } else { 0.0 };

        if ch == ' ' || ch == '\t' {
            return CachedGlyph {
                atlas_rect: [0; 4],
                xmin: 0.0,
                ymin: 0.0,
                advance: if ch == '\t' { advance * 4.0 } else { advance },
                ascent: cell_h as f32 * 0.85,
            };
        }

        let rows = builtin_glyph_rows(ch);
        let mut bitmap = vec![0u8; (cell_w * cell_h) as usize];
        for y in 0..cell_h {
            let src_y = ((y * 8) / cell_h).min(7) as usize;
            let row_bits = rows[src_y];
            for x in 0..cell_w {
                let src_x = ((x * 8) / cell_w).min(7);
                if (row_bits & (0x80 >> src_x)) != 0 {
                    bitmap[(y * cell_w + x) as usize] = 255;
                }
            }
        }
        let (bw, final_bitmap) = if bold {
            (cell_w + 1, dilate_bold(&bitmap, cell_w, cell_h))
        } else {
            (cell_w, bitmap)
        };
        let atlas_rect = self.pack_bitmap(bw, cell_h, &final_bitmap);
        CachedGlyph {
            atlas_rect,
            xmin: 0.0,
            ymin: -(cell_h as f32 * 0.15),
            advance,
            ascent: cell_h as f32 * 0.85,
        }
    }

    fn pack_bitmap(&mut self, bw: u32, bh: u32, alpha_bitmap: &[u8]) -> [u32; 4] {
        if bw == 0 || bh == 0 {
            return [0; 4];
        }

        loop {
            if self.cursor_x + bw + GLYPH_PADDING > self.width {
                self.cursor_x = GLYPH_PADDING;
                self.cursor_y += self.shelf_height + GLYPH_PADDING;
                self.shelf_height = 0;
            }
            if self.cursor_y + bh + GLYPH_PADDING <= self.height {
                break;
            }
            if !self.grow() {
                // Atlas is at MAX_ATLAS_SIZE and full; return empty rect gracefully.
                return [0; 4];
            }
        }

        let dst_x = self.cursor_x;
        let dst_y = self.cursor_y;
        for row in 0..bh {
            let src_row = (row * bw) as usize;
            let dst_row = (((dst_y + row) * self.width + dst_x) * 4) as usize;
            for col in 0..bw {
                let cov = alpha_bitmap[src_row + col as usize];
                let p = dst_row + (col * 4) as usize;
                self.pixels[p] = 255;
                self.pixels[p + 1] = 255;
                self.pixels[p + 2] = 255;
                self.pixels[p + 3] = cov;
            }
        }

        self.cursor_x += bw + GLYPH_PADDING;
        self.shelf_height = self.shelf_height.max(bh);
        self.version = self.version.wrapping_add(1);
        [dst_x, dst_y, bw, bh]
    }

    fn grow(&mut self) -> bool {
        if self.width >= MAX_ATLAS_SIZE && self.height >= MAX_ATLAS_SIZE {
            return false;
        }
        let new_w = (self.width * 2).min(MAX_ATLAS_SIZE);
        let new_h = (self.height * 2).min(MAX_ATLAS_SIZE);
        let mut new_pixels = vec![0u8; (new_w * new_h * 4) as usize];
        let old_row_bytes = (self.width * 4) as usize;
        let new_row_bytes = (new_w * 4) as usize;
        for row in 0..self.height as usize {
            let src_start = row * old_row_bytes;
            let dst_start = row * new_row_bytes;
            new_pixels[dst_start..dst_start + old_row_bytes]
                .copy_from_slice(&self.pixels[src_start..src_start + old_row_bytes]);
        }
        self.width = new_w;
        self.height = new_h;
        self.pixels = new_pixels;
        self.version = self.version.wrapping_add(1);
        true
    }
}

fn dilate_bold(src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let nw = w + 1;
    let mut out = vec![0u8; (nw * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let v = src[(y * w + x) as usize];
            let i0 = (y * nw + x) as usize;
            let i1 = (y * nw + x + 1) as usize;
            out[i0] = out[i0].max(v);
            out[i1] = out[i1].max(v);
        }
    }
    out
}

#[cfg(feature = "fonts")]
fn hash_font_key(font_idx: usize, bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (font_idx as u64);
    let mix = |h: &mut u64, v: u64| {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    };
    mix(&mut h, bytes.len() as u64);
    let step = (bytes.len() / 64).max(1);
    let mut i = 0;
    while i < bytes.len() {
        mix(&mut h, u64::from(bytes[i]));
        i += step;
    }
    h
}
