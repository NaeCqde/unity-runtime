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

const INITIAL_ATLAS_SIZE: u32 = 512;
const MAX_ATLAS_SIZE: u32 = 2048;
const GLYPH_PADDING: u32 = 1;

/// One styled run produced by [`parse_rich_text`].
#[derive(Debug, Clone, PartialEq)]
pub struct RichTextRun {
    pub text: String,
    pub color: [f32; 4],
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
}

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
fn builtin_glyph_rows(ch: char) -> [u8; 8] {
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
