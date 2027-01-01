/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Text layout and font rasterization abstraction.
//!
//! This is implemented using the [rusttype] library. All usage of that library
//! should be confined to this module.
//!
//! TODO: Less terrible text layout. RustType doesn't do text layout so this
//! code has its own, not particularly good implementation. We might want to
//! switch to something like cosmic-text in future, but that has a _lot_ more
//! dependencies.

use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use crate::paths;
use rusttype::{vector, GlyphId, Point, Scale};
use std::io::Read;

mod arabic;

/// Cloning is cheap: the parsed font and its file data are shared.
#[derive(Clone)]
pub struct Font {
    /// `None` only for the phantom-default `Font` returned via
    /// [`Default`] when the objc runtime needs a placeholder for a
    /// missing/wrong-typed host object. Real `Font`s constructed via
    /// the `mono_regular()` / `from_file()` / etc. helpers always set
    /// this to `Some(...)`.
    font: Option<rusttype::Font<'static>>,
    /// Raw font file bytes — needed for TrueType table access (CGFontCopyTableForTag).
    raw_data: Option<std::sync::Arc<Vec<u8>>>,
}

impl Default for Font {
    fn default() -> Self {
        Font {
            font: None,
            raw_data: None,
        }
    }
}

/// Characters that take no space and have no glyph. UIKit draws strings with
/// WebKit, which calls them zero-width spaces:
/// https://github.com/apple-oss-distributions/WebKit/blob/main/Source/WebCore/platform/graphics/FontCascade.h
pub(crate) fn is_invisible_char(c: char) -> bool {
    matches!(
        c,
        '\0'..='\x08'
            | '\x0b'..='\x1f'
            | '\x7f'..='\u{9f}'
            | '\u{ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{feff}'
            | '\u{fffc}'
    )
}

/// The characters to draw for a line of text, from left to right. Our fonts
/// would show a box for control characters.
fn displayed_line(line: &str) -> std::borrow::Cow<'_, str> {
    // This needs the zero-width joiners.
    let shaped = arabic::shape_line_for_display(line);
    if !shaped.contains(|c| matches!(c, '\t' | '\n') || is_invisible_char(c)) {
        return shaped;
    }
    shaped
        .chars()
        .filter(|&c| !is_invisible_char(c))
        .map(|c| if matches!(c, '\t' | '\n') { ' ' } else { c })
        .collect()
}

/// The dimensions of a glyph's bitmap, if there is something to draw. Fonts
/// with a negative size have inverted bounds.
fn bitmap_size(bounds: rusttype::Rect<i32>) -> Option<(usize, usize)> {
    let width = usize::try_from(bounds.max.x.checked_sub(bounds.min.x)?).ok()?;
    let height = usize::try_from(bounds.max.y.checked_sub(bounds.min.y)?).ok()?;
    // Much larger than any screen: the size of the font isn't sensible.
    (width > 0 && height > 0 && width.checked_mul(height)? <= 1 << 26).then_some((width, height))
}

impl Font {
    /// Panic with a clear message if someone tries to use a phantom/default
    /// `Font` (one without an actual `rusttype::Font` loaded) — this
    /// indicates a programming bug elsewhere, since the only path that
    /// produces such a `Font` is the `objc::ObjC::borrow` fallback used
    /// for missing/wrong-typed host objects.
    fn rt(&self) -> &rusttype::Font<'static> {
        self.font.as_ref().expect(
            "tried to use methods on an uninitialised Font \
             (likely a phantom-fallback host object)",
        )
    }

    /// As [displayed_line], with the characters this font has in place of
    /// some it lacks. Helvetica had the arrowheads that are common on buttons.
    fn displayed_line<'a>(&self, line: &'a str) -> std::borrow::Cow<'a, str> {
        let line = displayed_line(line);
        let replacement = |c| match c {
            '\u{25c0}' | '\u{25c2}' => Some('\u{25c4}'),
            '\u{25b6}' | '\u{25b8}' => Some('\u{25ba}'),
            _ => None,
        };
        if !line.contains(|c| replacement(c).is_some()) {
            return line;
        }
        let has_glyph = |c| self.glyph_id_for_unicode(c).0 != 0;
        line.chars()
            .map(|c| match replacement(c) {
                Some(other) if !has_glyph(c) && has_glyph(other) => other,
                _ => c,
            })
            .collect()
    }
}

pub enum TextAlignment {
    Left,
    Center,
    Right,
}

#[derive(Copy, Clone, PartialEq, Eq)]
pub enum WrapMode {
    Word,
    Char,
}

fn scale(font_size: f32) -> Scale {
    // A font size is the size of the em square, but rusttype's scale is the
    // distance from the ascent to the descent. That's 2288 of the 2048 units
    // of an em in Liberation Sans, which has the widths of Helvetica.
    uniform_scale(font_size * (2288.0 / 2048.0))
}

/// The scale for a size, or zero (nothing is drawn) if it is so absurd that
/// rusttype's calculations would overflow.
fn uniform_scale(size: f32) -> Scale {
    Scale::uniform(if size.abs() < 1e6 { size } else { 0.0 })
}

/// A position that rusttype can add the size of a glyph to without overflow.
/// It does so as soon as a glyph gets a position.
fn glyph_position(x: f32, y: f32) -> Point<f32> {
    let limit = |value: f32| {
        if value.is_nan() {
            0.0
        } else {
            value.clamp(-1e8, 1e8)
        }
    };
    Point {
        x: limit(x),
        y: limit(y),
    }
}

/// Helper for [Font::draw], used for the `draw_glyph` callback.
pub struct RasterGlyph<'a> {
    origin: (f32, f32),
    dimensions: (i32, i32),
    pixels: &'a [f32],
    /// How many glyph bitmap pixels one user-space unit covers. 1.0 for text
    /// rasterised at its nominal size; 2.0 when the glyph was rasterised for a
    /// context that is scaled up (e.g. touchHLE's `ui_scale` back buffer), so
    /// small text stays sharp instead of being blown up pixel-by-pixel.
    raster_scale: f32,
}
impl RasterGlyph<'_> {
    /// Get the x and y co-ordinates the glyph should be drawn at.
    pub fn origin(&self) -> (f32, f32) {
        self.origin
    }
    /// Get the dimensions, in pixels, of the glyph.
    pub fn dimensions(&self) -> (i32, i32) {
        self.dimensions
    }
    /// Get the rasterisation scale: glyph pixels per user-space unit.
    pub fn raster_scale(&self) -> f32 {
        self.raster_scale
    }
    /// Get the coverage at the given co-ordinates within the glyph.
    pub fn pixel_at(&self, coords: (i32, i32)) -> f32 {
        let (width, height) = self.dimensions;
        if (0..width).contains(&coords.0) && (0..height).contains(&coords.1) {
            self.pixels[coords.1 as usize * width as usize + coords.0 as usize]
        } else {
            0.0 // safety in case of rounding errors
        }
    }
}

impl Font {
    pub fn glyph_id_for_char(&self, c: u16) -> GlyphId {
        self.glyph_id_for_unicode(char::from_u32(c as u32).unwrap())
    }

    /// Look up a glyph using the font's Unicode cmap for a full codepoint.
    /// Unlike `glyph_id_for_char`, this also supports supplementary-plane
    /// characters that cannot be represented by a single UTF-16 code unit.
    pub fn glyph_id_for_unicode(&self, c: char) -> GlyphId {
        self.rt().glyph(c).id()
    }

    /// Guest-provided glyph IDs may belong to another font (for example,
    /// when a requested font was substituted). RustType panics on IDs outside
    /// this font's glyph range, so use the missing-glyph outline instead.
    fn glyph(&self, glyph_id: GlyphId) -> rusttype::Glyph<'_> {
        let font = self.rt();
        let glyph_id = if (glyph_id.0 as usize) < font.glyph_count() {
            glyph_id
        } else {
            GlyphId(0)
        };
        font.glyph(glyph_id)
    }

    /// OpenType name record: 1=family, 2=style, 4=full, 6=PostScript.
    /// Keep the identity of application fonts through Core Text and UIKit.
    pub fn name(&self, name_id: u16) -> Option<String> {
        self.table_data(0x6e616d65)
            .and_then(|table| name_from_table(&table, name_id))
    }

    /// Core Text's symbolic traits from the actual font data.
    pub fn symbolic_traits(&self) -> u32 {
        let mut traits = 0;
        if let Some(head) = self.table_data(0x68656164) {
            if let Some(bytes) = head.get(44..46) {
                let style = u16::from_be_bytes([bytes[0], bytes[1]]);
                if style & 1 != 0 {
                    traits |= 1 << 1;
                } // bold
                if style & 2 != 0 {
                    traits |= 1;
                } // italic
            }
        }
        if let Some(post) = self.table_data(0x706f7374) {
            if let Some(bytes) = post.get(12..16) {
                if u32::from_be_bytes(bytes.try_into().unwrap()) != 0 {
                    traits |= 1 << 10;
                }
            }
        }
        // OpenType OS/2: width class, family class and selection flags.
        // https://learn.microsoft.com/en-us/typography/opentype/spec/os2
        if let Some(os2) = self.table_data(0x4f532f32) {
            if let Some(width) = os2.get(6..8) {
                let width = u16::from_be_bytes(width.try_into().unwrap());
                if (1..5).contains(&width) {
                    traits |= 1 << 6;
                }
                if (6..=9).contains(&width) {
                    traits |= 1 << 5;
                }
            }
            if let Some(selection) = os2.get(62..64) {
                let selection = u16::from_be_bytes(selection.try_into().unwrap());
                if selection & 1 != 0 {
                    traits |= 1;
                }
                if selection & (1 << 5) != 0 {
                    traits |= 1 << 1;
                }
            }
            if let Some(class) = os2.get(30..32) {
                let class = u16::from_be_bytes(class.try_into().unwrap()) >> 8;
                traits |= u32::from(class) << 28;
            }
        }
        traits
    }

    /// Returns the total number of glyphs in the font.
    pub fn glyph_count(&self) -> u32 {
        self.rt().glyph_count() as u32
    }

    /// Returns the units-per-em value from the font. rusttype normalizes to
    /// 1.0 scale = 1 em, so we read it from the raw 'head' table if available,
    /// otherwise default to 2048.
    pub fn units_per_em(&self) -> u16 {
        if let Some(data) = self.table_data(0x68656164 /* 'head' */) {
            if data.len() >= 20 {
                // unitsPerEm is at offset 18 in the 'head' table (big-endian u16)
                let upm = u16::from_be_bytes([data[18], data[19]]);
                if upm > 0 {
                    return upm;
                }
            }
        }
        2048
    }

    /// The rusttype [Scale] at which one em is `font_size` pixels, which is
    /// what Core Graphics means by a font size. rusttype's scale is the
    /// height from descent to ascent instead, so the two differ by a factor
    /// that depends on the font: about 1.12 for the bundled fonts (hence the
    /// UIKit fudge factor in [scale]), but over 1.5 for e.g. Papyrus.
    fn em_scale(&self, font_size: f32) -> Scale {
        let v_metrics = self.rt().v_metrics_unscaled();
        let height_per_em = (v_metrics.ascent - v_metrics.descent) / self.units_per_em() as f32;
        uniform_scale(font_size * height_per_em)
    }

    /// Returns the ascent, descent and line gap in design units.
    pub fn design_v_metrics(&self) -> (f32, f32, f32) {
        let v_metrics = self.rt().v_metrics_unscaled();
        (v_metrics.ascent, v_metrics.descent, v_metrics.line_gap)
    }

    /// Returns the advance width (in design units) for a glyph.
    pub fn glyph_advance(&self, glyph_id: GlyphId) -> i32 {
        let upm = self.units_per_em() as f32;
        let g = self.glyph(glyph_id).scaled(self.em_scale(upm));
        g.h_metrics().advance_width.round() as i32
    }

    /// The scale used for glyph metrics. `em_metrics` follows Core Text,
    /// where a font size is a number of points per em (the `--fix-text`
    /// behavior); otherwise the factor for Liberation Sans is used for all fonts, so
    /// apps that were laid out against it do not move or disappear.
    fn metrics_scale(&self, font_size: f32, em_metrics: bool) -> Scale {
        if em_metrics {
            self.em_scale(font_size)
        } else {
            scale(font_size)
        }
    }

    pub(crate) fn glyph_advance_at_size(
        &self,
        glyph_id: GlyphId,
        font_size: f32,
        em_metrics: bool,
    ) -> f32 {
        self.glyph(glyph_id)
            .scaled(self.metrics_scale(font_size, em_metrics))
            .h_metrics()
            .advance_width
    }

    pub(crate) fn glyph_positions_at_size(
        &self,
        font_size: f32,
        glyphs: &[GlyphId],
        em_metrics: bool,
    ) -> Vec<f32> {
        let font_scale = self.metrics_scale(font_size, em_metrics);
        let mut previous: Option<GlyphId> = None;
        let mut x = 0.0;
        glyphs
            .iter()
            .map(|glyph_id| {
                let glyph = self.glyph(*glyph_id);
                let glyph_id = glyph.id();
                if let Some(previous) = previous {
                    x += self.rt().pair_kerning(font_scale, previous, glyph_id);
                }
                let position = x;
                x += glyph.scaled(font_scale).h_metrics().advance_width;
                previous = Some(glyph_id);
                position
            })
            .collect()
    }

    pub(crate) fn glyph_bbox_at_size(
        &self,
        glyph_id: GlyphId,
        font_size: f32,
        em_metrics: bool,
    ) -> (f32, f32, f32, f32) {
        let glyph = self
            .glyph(glyph_id)
            .scaled(self.metrics_scale(font_size, em_metrics))
            .positioned(Point { x: 0.0, y: 0.0 });
        match glyph.pixel_bounding_box() {
            Some(bb) => (
                bb.min.x as f32,
                // As in `glyph_bbox`, CoreText returns a baseline-relative
                // rect in a y-up coordinate system, while rusttype's raster
                // bounds have y increasing downwards.
                -(bb.max.y as f32),
                (bb.max.x - bb.min.x) as f32,
                (bb.max.y - bb.min.y) as f32,
            ),
            None => (0.0, 0.0, 0.0, 0.0),
        }
    }

    /// Advance of a simple, horizontal glyph sequence in Core Text points.
    /// With `em_metrics` it measures the way Core Text does; otherwise the
    /// historical scale is used (see [Self::metrics_scale]).
    pub(crate) fn text_advance_at_size(&self, font_size: f32, text: &str, em_metrics: bool) -> f32 {
        let glyphs: Vec<_> = self
            .displayed_line(text)
            .chars()
            .map(|ch| self.glyph_id_for_unicode(ch))
            .collect();
        let positions = self.glyph_positions_at_size(font_size, &glyphs, em_metrics);
        positions
            .last()
            .zip(glyphs.last())
            .map_or(0.0, |(x, glyph)| {
                x + self.glyph_advance_at_size(*glyph, font_size, em_metrics)
            })
    }

    /// Returns the left side bearing (in design units) for a glyph.
    pub fn glyph_left_side_bearing(&self, glyph_id: GlyphId) -> i32 {
        let upm = self.units_per_em() as f32;
        let g = self.glyph(glyph_id).scaled(self.em_scale(upm));
        g.h_metrics().left_side_bearing.round() as i32
    }

    /// Returns the bounding box of a glyph in design units.
    /// Returns (x_min, y_min, width, height). If the glyph has no outline,
    /// returns a zero rect.
    pub fn glyph_bbox(&self, glyph_id: GlyphId) -> (f32, f32, f32, f32) {
        let upm = self.units_per_em() as f32;
        let g = self
            .glyph(glyph_id)
            .scaled(self.em_scale(upm))
            .positioned(Point { x: 0.0, y: 0.0 });
        match g.pixel_bounding_box() {
            Some(bb) => {
                let x = bb.min.x as f32;
                // rusttype's raster bounds use a top-left origin with y
                // increasing downwards. CGFont glyph bounds are in the
                // Core Graphics font coordinate system (baseline origin,
                // y increasing upwards), so the lower edge is -bb.max.y.
                let y = -(bb.max.y as f32);
                let w = (bb.max.x - bb.min.x) as f32;
                let h = (bb.max.y - bb.min.y) as f32;
                (x, y, w, h)
            }
            None => (0.0, 0.0, 0.0, 0.0),
        }
    }

    /// Returns raw bytes of the font data (for table access).
    pub fn raw_data(&self) -> Option<&[u8]> {
        self.raw_data.as_deref().map(Vec::as_slice)
    }

    /// Parse and return the raw data for a specific TrueType/OpenType table
    /// identified by its 4-byte tag (e.g. b"head" → 0x68656164).
    pub fn table_data(&self, tag: u32) -> Option<Vec<u8>> {
        let data = self.raw_data.as_ref()?;
        parse_table_from_raw(data, tag)
    }

    /// Returns a list of all table tags present in the font file.
    pub fn table_tags(&self) -> Vec<u32> {
        let Some(data) = self.raw_data.as_ref() else {
            return Vec::new();
        };
        parse_table_tags_from_raw(data)
    }

    /// Look up a glyph by its PostScript name. Returns `None` if the 'post'
    /// table is unavailable or the name is not found.
    pub fn glyph_for_name(&self, name: &str) -> Option<GlyphId> {
        // Parse the 'post' table to build a name→glyph mapping.
        let post_data = self.table_data(0x706F7374 /* 'post' */)?;
        glyph_id_from_post_table(&post_data, name, self.glyph_count())
    }

    /// Returns the PostScript name for a glyph index, or None.
    pub fn glyph_name(&self, glyph_id: GlyphId) -> Option<String> {
        let post_data = self.table_data(0x706F7374 /* 'post' */)?;
        glyph_name_from_post_table(&post_data, glyph_id.0 as u32, self.glyph_count())
    }

    fn from_resource_file(filename: &str) -> Font {
        let mut bytes = Vec::new();
        let path = format!("{}/{}", paths::FONTS_DIR, filename);
        if let Err(e) = paths::ResourceFile::open(&path)
            .and_then(|mut f| f.get().read_to_end(&mut bytes).map_err(|e| e.to_string()))
        {
            panic!(
                "Couldn't read bundled font file {path:?}: {e}. Perhaps the directory is missing?"
            );
        }

        let raw_copy = bytes.clone();
        let Some(font) = rusttype::Font::try_from_vec(bytes) else {
            panic!("Couldn't parse bundled font file {path:?}. This probably means the file is corrupt. Try re-downloading it.");
        };

        Font {
            font: Some(font),
            raw_data: Some(std::sync::Arc::new(raw_copy)),
        }
    }

    pub fn from_vec(bytes: Vec<u8>) -> Option<Font> {
        let raw_copy = bytes.clone();
        let Some(font) = rusttype::Font::try_from_vec(bytes) else {
            log!(
                "Warning: Font::from_vec: couldn't parse {} bytes of font data; \
                 returning None (the data is likely not a supported font format).",
                raw_copy.len()
            );
            return None;
        };

        Some(Font {
            font: Some(font),
            raw_data: Some(std::sync::Arc::new(raw_copy)),
        })
    }

    pub fn mono_regular() -> Font {
        Self::from_resource_file("LiberationMono-Regular.ttf")
    }
    pub fn mono_bold() -> Font {
        Self::from_resource_file("LiberationMono-Bold.ttf")
    }
    pub fn mono_bold_italic() -> Font {
        Self::from_resource_file("LiberationMono-BoldItalic.ttf")
    }
    pub fn mono_italic() -> Font {
        Self::from_resource_file("LiberationMono-Italic.ttf")
    }
    pub fn sans_regular() -> Font {
        Self::from_resource_file("LiberationSans-Regular.ttf")
    }
    pub fn sans_bold() -> Font {
        Self::from_resource_file("LiberationSans-Bold.ttf")
    }
    pub fn sans_bold_italic() -> Font {
        Self::from_resource_file("LiberationSans-BoldItalic.ttf")
    }
    pub fn sans_italic() -> Font {
        Self::from_resource_file("LiberationSans-Italic.ttf")
    }
    pub fn serif_regular() -> Font {
        Self::from_resource_file("LiberationSerif-Regular.ttf")
    }
    pub fn serif_bold() -> Font {
        Self::from_resource_file("LiberationSerif-Bold.ttf")
    }
    pub fn serif_bold_italic() -> Font {
        Self::from_resource_file("LiberationSerif-BoldItalic.ttf")
    }
    pub fn serif_italic() -> Font {
        Self::from_resource_file("LiberationSerif-Italic.ttf")
    }
    pub fn sans_regular_ja() -> Font {
        Self::from_resource_file("NotoSansJP-Regular.otf")
    }
    pub fn sans_bold_ja() -> Font {
        Self::from_resource_file("NotoSansJP-Bold.otf")
    }
    pub fn sans_regular_ar() -> Font {
        Self::from_resource_file("NotoSansArabic-Regular.ttf")
    }
    pub fn sans_bold_ar() -> Font {
        Self::from_resource_file("NotoSansArabic-Bold.ttf")
    }
    pub fn sans_regular_zh() -> Font {
        Self::from_resource_file("NotoSansSC-Regular.otf")
    }

    pub fn sans_bold_zh() -> Font {
        Self::from_resource_file("NotoSansSC-Bold.otf")
    }
    pub fn sans_regular_ko() -> Font {
        Self::from_resource_file("NotoSansKR-Regular.ttf")
    }
    pub fn sans_bold_ko() -> Font {
        Self::from_resource_file("NotoSansKR-Bold.ttf")
    }

    pub fn ascent(&self, font_size: f32) -> f32 {
        let v_metrics = self.rt().v_metrics(scale(font_size));
        v_metrics.ascent
    }
    pub fn descent(&self, font_size: f32) -> f32 {
        let v_metrics = self.rt().v_metrics(scale(font_size));
        v_metrics.descent
    }

    pub fn line_gap(&self, font_size: f32) -> f32 {
        let v_metrics = self.rt().v_metrics(scale(font_size));
        v_metrics.line_gap
    }

    fn line_height_and_gap(&self, font_size: f32) -> (f32, f32) {
        let v_metrics = self.rt().v_metrics(scale(font_size));
        (v_metrics.ascent - v_metrics.descent, v_metrics.line_gap)
    }

    /// Calculate the width of a line. This does not handle newlines!
    fn calculate_line_width(&self, font_size: f32, line: &str) -> f32 {
        let mut line_x_min: f32 = 0.0;
        let mut line_x_max: f32 = 0.0;

        // Apply Arabic shaping/reordering so the measured width matches what
        // will actually be drawn (see [displayed_line]).
        let line = self.displayed_line(line);

        for glyph in self
            .rt()
            .layout(&line, scale(font_size), Default::default())
        {
            let position = glyph.position();
            let h_metrics = glyph.unpositioned().h_metrics();

            // This method used to use pixel_bounding_box() for metrics, but
            // now uses h_metrics() in order to support whitespace characters.
            // This definition of character width was chosen because it gave
            // similar results to the old implementation, not because it's
            // optimal; maybe it could be improved.
            let glyph_x_min = position.x.min(position.x + h_metrics.left_side_bearing);
            let glyph_x_max = position.x + h_metrics.advance_width;

            line_x_min = line_x_min.min(glyph_x_min);
            line_x_min = line_x_min.min(glyph_x_max);
            line_x_max = line_x_max.max(glyph_x_min);
            line_x_max = line_x_max.max(glyph_x_max);
        }

        // This rounding is also to emulate pixel_bounding_box(), same caveat
        // applies.
        line_x_max.ceil() - line_x_min.floor()
    }

    /// Break text into lines with known widths.
    pub fn break_lines<'a>(
        &self,
        font_size: f32,
        text: &'a str,
        wrap: Option<(f32, WrapMode)>,
    ) -> Vec<(f32, &'a str)> {
        let mut lines = Vec::new();

        for line in text.lines() {
            let Some((wrap_width, wrap_mode)) = wrap else {
                lines.push((self.calculate_line_width(font_size, line), line));
                continue;
            };

            let unwrapped_line = line;

            // Find points at which the line could be wrapped
            let mut wrap_points = Vec::new();
            match wrap_mode {
                WrapMode::Word => {
                    let mut word_start = 0;

                    loop {
                        let Some(i) = line[word_start..].find(|c: char| c.is_whitespace()) else {
                            break;
                        };
                        let word_end = word_start + i;
                        // Include any additional whitespace in the word,
                        // so that the next word begins with non-whitespace.
                        let Some(i) = line[word_end..].find(|c: char| !c.is_whitespace()) else {
                            break;
                        };
                        wrap_points.push(word_end + i);
                        word_start = word_end + i;
                    }
                }
                WrapMode::Char => {
                    let mut char_end = 1;
                    while char_end < line.len() {
                        if line.is_char_boundary(char_end) {
                            wrap_points.push(char_end);
                        }
                        char_end += 1;
                    }
                }
            };
            wrap_points.push(line.len());

            let mut next_wrap_point_idx = 0;
            let mut line_start = 0;

            fn trim_wrapped_line(wrap_mode: WrapMode, line: &str) -> &str {
                // Spaces before a word wrap point are ignored for
                // wrapping purposes.
                if wrap_mode == WrapMode::Word {
                    line.trim_end()
                } else {
                    line
                }
            }

            while next_wrap_point_idx < wrap_points.len() {
                // Find optimal line wrapping by binary search.
                // `binary_search_by` returns Err when there's no exactly
                // matching line length, which is usually going to be the case.
                let wrap_search_result =
                    wrap_points[next_wrap_point_idx..].binary_search_by(|&wrap_point| {
                        let line = &line[line_start..wrap_point];
                        let line_width = self
                            .calculate_line_width(font_size, trim_wrapped_line(wrap_mode, line));
                        line_width.partial_cmp(&wrap_width).unwrap()
                    });
                let wrap_point_idx = match wrap_search_result {
                    Ok(i) => next_wrap_point_idx + i,
                    Err(i @ 1..) => next_wrap_point_idx + (i - 1),
                    _ => {
                        // The span between the current wrap point and the next
                        // wrap point is wider than the wrap width. In practice,
                        // this means a word too big to fit on-screen.
                        if matches!(wrap_mode, WrapMode::Word) {
                            // Try to break the word.
                            let word_end = wrap_points[next_wrap_point_idx];
                            let word = &line[line_start..word_end];
                            let broken_words = self.break_lines(
                                font_size,
                                word,
                                Some((wrap_width, WrapMode::Char)),
                            );
                            lines.extend(broken_words);
                            next_wrap_point_idx += 1;
                            line_start = word_end;
                            continue;
                        }
                        // It can't be helped: truncate.
                        next_wrap_point_idx
                    }
                };
                let line_end = wrap_points[wrap_point_idx];
                let line = &line[line_start..line_end];

                let trimmed_line = if line_end != unwrapped_line.len() {
                    // Whitespace at the end of a line must only be ignored if
                    // that line break came from word wrapping.
                    trim_wrapped_line(wrap_mode, line)
                } else {
                    line
                };

                lines.push((
                    self.calculate_line_width(font_size, trimmed_line),
                    trimmed_line,
                ));

                next_wrap_point_idx = wrap_point_idx + 1;
                line_start = line_end;
            }
        }

        lines
    }

    /// Calculate the on-screen width and height of text with a given font size.
    pub fn calculate_text_size(
        &self,
        font_size: f32,
        text: &str,
        wrap: Option<(f32, WrapMode)>,
    ) -> (f32, f32) {
        let lines = self.break_lines(font_size, text, wrap);

        let width = lines
            .iter()
            .fold(0f32, |widest, &(line_width, _line)| widest.max(line_width));
        let (line_height, line_gap) = self.line_height_and_gap(font_size);
        let height =
            line_height * (lines.len() as f32) + line_gap * (lines.len().saturating_sub(1) as f32);

        (width, height)
    }

    /// Draw text. Calls the provided callback for each glyph that is to be
    /// drawn. Assumes y starts at the top-left corner and points downwards.
    /// Used by UIKit for font rendering.
    pub fn draw<F: FnMut(RasterGlyph)>(
        &self,
        font_size: f32,
        text: &str,
        origin: (f32, f32),
        wrap: Option<(f32, WrapMode)>,
        alignment: TextAlignment,
        draw_glyph: F,
    ) {
        self.draw_with_scale(font_size, text, origin, wrap, alignment, 1.0, draw_glyph);
    }

    /// Like [Self::draw], but rasterises each glyph at `raster_scale` times
    /// its nominal size.
    ///
    /// Small text drawn into a context that is scaled up (touchHLE renders
    /// every layer at [crate::Options::ui_scale] times the point size) would
    /// otherwise be rasterised at one glyph pixel per point and then blown up,
    /// which looks blocky. Rasterising at the target resolution and reporting
    /// the glyph in user-space units keeps the text sharp.
    ///
    /// The reported [RasterGlyph] then has `raster_scale > 1`: `dimensions()`
    /// is still in bitmap pixels while `origin()` is in user-space units, so
    /// callers must divide the size by `raster_scale()` before drawing.
    pub fn draw_with_scale<F: FnMut(RasterGlyph)>(
        &self,
        font_size: f32,
        text: &str,
        origin: (f32, f32),
        wrap: Option<(f32, WrapMode)>,
        alignment: TextAlignment,
        raster_scale: f32,
        mut draw_glyph: F,
    ) {
        let raster_scale = if raster_scale.is_finite() && raster_scale > 0.0 {
            raster_scale
        } else {
            1.0
        };
        let lines = self.break_lines(font_size, text, wrap);

        // Layout happens in bitmap pixels so that glyphs are rasterised at the
        // full resolution they will occupy on screen; the resulting positions
        // are converted back to user-space units (by dividing by
        // `raster_scale`) when the glyph is reported. With `raster_scale` of
        // 1.0 this is exactly the old behaviour.
        let layout_font_size = font_size * raster_scale;
        let layout_ascent = self.rt().v_metrics(scale(layout_font_size)).ascent;
        let (line_height, line_gap) = self.line_height_and_gap(font_size);

        // RustType requires a "draw pixel" callback that will be called for
        // each pixel in the glyph's bounding box, in left-to-right
        // top-to-bottom order. This is unfortunately incompatible with
        // touchHLE's code which needs to be able to sample the pixels in any
        // order in order to support rotation. This is worked around by creating
        // a temporary bitmap for the glyph, and then the caller of this
        // function can provide a "draw glyph" callback that can do whatever it
        // wants with this bitmap.
        let mut glyph_bitmap: Vec<f32> = Vec::new();

        for (line_idx, (line_width, line_text)) in lines.iter().enumerate() {
            let line_x_offset = match alignment {
                TextAlignment::Left => 0.0,
                TextAlignment::Center => -line_width / 2.0,
                TextAlignment::Right => -line_width,
            };

            let baseline = (origin.1 + line_idx as f32 * (line_gap + line_height)) * raster_scale
                + layout_ascent;

            // Reshape/reorder Arabic text into visual order before layout.
            let shaped_line = self.displayed_line(line_text);

            for glyph in self.rt().layout(
                &shaped_line,
                scale(layout_font_size),
                glyph_position((origin.0 + line_x_offset) * raster_scale, baseline),
            ) {
                let Some(glyph_bounds) = glyph.pixel_bounding_box() else {
                    continue;
                };

                // TODO: Refactor this method to support y clipping too.
                // It's not mandatory since the caller can do it, but it would
                // be more efficient.
                if let Some((wrap_width, _)) = wrap {
                    if glyph_bounds.min.x as f32 / raster_scale > origin.0 + wrap_width {
                        // Avoid wasting effort on glyphs that are entirely
                        // clipped. Partial clipping is the responsibility of
                        // the draw_glyph implementation.
                        continue;
                    }
                }

                let Some(glyph_bitmap_bounds) = bitmap_size(glyph_bounds) else {
                    continue;
                };
                glyph_bitmap.clear();
                glyph_bitmap.resize(glyph_bitmap_bounds.0 * glyph_bitmap_bounds.1, 0.0);

                glyph.draw(|x, y, coverage| {
                    glyph_bitmap[y as usize * glyph_bitmap_bounds.0 + x as usize] = coverage;
                });

                let raster_glyph = RasterGlyph {
                    origin: (
                        glyph_bounds.min.x as f32 / raster_scale,
                        glyph_bounds.min.y as f32 / raster_scale,
                    ),
                    dimensions: (glyph_bitmap_bounds.0 as i32, glyph_bitmap_bounds.1 as i32),
                    pixels: &glyph_bitmap,
                    raster_scale,
                };

                draw_glyph(raster_glyph);
            }
        }
    }

    /// Draw glyphs. Similar to [Self::draw], but uses raw glyph ids instead of
    /// text and doesn't account for line breaks or text alignment (those
    /// should be handled by the caller). Used by CoreGraphics for font
    /// rendering.
    /// TODO: unify with [Self::draw]. Note: y sense is different! If you
    /// plan to do that refactoring, make sure that there are no visual
    /// regressions in the GUI tests for CGFont/CGGlyph!
    pub fn draw_glyphs<I, F>(
        &self,
        font_size: f32,
        glyphs: I,
        origin: (f32, f32),
        text_transform: CGAffineTransform,
        mut draw_glyph: F,
    ) where
        I: IntoIterator<Item = GlyphId>,
        F: FnMut(RasterGlyph),
    {
        // TODO: avoid creating a tmp bitmap
        let mut tmp_glyph_bitmap: Vec<f32> = Vec::new();
        // Cf. comment in the [Self::draw] function.
        let mut glyph_bitmap: Vec<f32> = Vec::new();

        let inverted_text_transform = text_transform.invert();

        // rusttype only supports scaling, so we render each glyph at a
        // resolution matched to the effective scale of the text
        // transform and then resample to apply rotation/mirror/etc.
        // TODO: apply x and y scales independently?
        let unit_x = text_transform.apply_to_size(CGSize {
            width: 1.0,
            height: 0.0,
        });
        let unit_y = text_transform.apply_to_size(CGSize {
            width: 0.0,
            height: 1.0,
        });
        let tmp_font_scale = unit_x
            .width
            .hypot(unit_x.height)
            .max(unit_y.width.hypot(unit_y.height))
            .max(1.0);

        let start = Point { x: 0.0, y: 0.0 };
        let glyph_scale = self.em_scale(font_size * tmp_font_scale);
        // This code is adapted from documentation of [rusttype::Font::layout].
        let iter = glyphs
            .into_iter()
            .map(|glyph_id| self.glyph(glyph_id))
            .scan((None, 0.0), |(last, x), g| {
                let g = g.scaled(glyph_scale);
                if let Some(last) = last {
                    *x += self.rt().pair_kerning(glyph_scale, *last, g.id());
                }
                let w = g.h_metrics().advance_width;
                let next = g.positioned(start + vector(*x, 0.0));
                *last = Some(next.id());
                *x += w;
                Some(next)
            });
        for glyph in iter {
            let Some(glyph_bounds) = glyph.pixel_bounding_box() else {
                continue;
            };
            let Some(tmp_glyph_bitmap_bounds) = bitmap_size(glyph_bounds) else {
                continue;
            };
            let rect = CGRect {
                origin: CGPoint {
                    x: glyph_bounds.min.x as f32 / tmp_font_scale,
                    // Note: this is because y is inverted!
                    y: -glyph_bounds.max.y as f32 / tmp_font_scale,
                },
                size: CGSize {
                    width: glyph_bounds.width() as f32 / tmp_font_scale,
                    height: glyph_bounds.height() as f32 / tmp_font_scale,
                },
            };

            let transformed = text_transform.apply_to_rect(rect);
            assert!(rect.size.width >= 0.0 && rect.size.height >= 0.0);
            log_dbg!(
                "draw_glyphs: glyph {:?}, bounds {:?}, rect {:?}, transformed {:?}",
                glyph,
                glyph_bounds,
                rect,
                transformed
            );

            let x_offset = (origin.0 + transformed.origin.x).round() as i32;
            let y_offset = (origin.1 + transformed.origin.y).round() as i32;

            log_dbg!("tmp_glyph_bitmap_bounds {:?}", tmp_glyph_bitmap_bounds);
            tmp_glyph_bitmap.clear();
            tmp_glyph_bitmap.resize(tmp_glyph_bitmap_bounds.0 * tmp_glyph_bitmap_bounds.1, 0.0);

            glyph.draw(|x, y, coverage| {
                // Note: need to fill the bitmap in the reverse y order to
                // account for y sense
                tmp_glyph_bitmap[(tmp_glyph_bitmap_bounds.1 - 1 - y as usize)
                    * tmp_glyph_bitmap_bounds.0
                    + x as usize] = coverage;
            });

            // Ceil so fractional pixels at the right/bottom edge aren't
            // clipped.
            let glyph_bitmap_bounds = (
                transformed.size.width.ceil() as usize,
                transformed.size.height.ceil() as usize,
            );
            log_dbg!(
                "x_offset {}, y_offset {}, size {:?}",
                x_offset,
                y_offset,
                glyph_bitmap_bounds
            );
            glyph_bitmap.clear();
            glyph_bitmap.resize(glyph_bitmap_bounds.0 * glyph_bitmap_bounds.1, 0.0);

            for y in 0..glyph_bitmap_bounds.1 {
                for x in 0..glyph_bitmap_bounds.0 {
                    let point = CGPoint {
                        x: transformed.origin.x + x as f32 + 0.5,
                        y: transformed.origin.y + y as f32 + 0.5,
                    };
                    let orig = inverted_text_transform.apply_to_point(point);
                    let orig_x = (orig.x * tmp_font_scale - glyph_bounds.min.x as f32) as i32;
                    let orig_y = (orig.y * tmp_font_scale + glyph_bounds.max.y as f32) as i32;
                    log_dbg!("({}, {}) -> ({}, {})", x, y, orig_x, orig_y);
                    if orig_x >= 0
                        && orig_y >= 0
                        && orig_x < tmp_glyph_bitmap_bounds.0 as i32
                        && orig_y < tmp_glyph_bitmap_bounds.1 as i32
                    {
                        let idx_orig =
                            (orig_y * tmp_glyph_bitmap_bounds.0 as i32 + orig_x) as usize;
                        glyph_bitmap[y * glyph_bitmap_bounds.0 + x] = tmp_glyph_bitmap[idx_orig];
                    }
                }
            }

            let raster_glyph = RasterGlyph {
                origin: (x_offset as f32, y_offset as f32),
                dimensions: (glyph_bitmap_bounds.0 as _, glyph_bitmap_bounds.1 as _),
                pixels: &glyph_bitmap,
                raster_scale: 1.0,
            };

            draw_glyph(raster_glyph);
        }
    }

    /// Draw glyphs at specified positions. Each glyph is placed at its
    /// corresponding position (x, y). Used by CGContextShowGlyphsAtPositions.
    /// The y sense matches CoreGraphics (y growing upward in user space).
    pub fn draw_glyphs_at_positions<F>(
        &self,
        font_size: f32,
        glyphs: &[GlyphId],
        positions: &[(f32, f32)],
        origin: (f32, f32),
        mut draw_glyph: F,
    ) where
        F: FnMut(RasterGlyph),
    {
        let mut glyph_bitmap: Vec<f32> = Vec::new();

        for (glyph_id, pos) in glyphs.iter().zip(positions.iter()) {
            let x = origin.0 + pos.0;
            let y = origin.1 + pos.1;

            let g = self
                .glyph(*glyph_id)
                .scaled(self.em_scale(font_size))
                .positioned(glyph_position(x, 0.0));

            let Some(glyph_bounds) = g.pixel_bounding_box() else {
                continue;
            };

            let x_offset = glyph_bounds.min.x;
            let y_offset = (y.round() as i32) - glyph_bounds.max.y;

            let Some(glyph_bitmap_bounds) = bitmap_size(glyph_bounds) else {
                continue;
            };
            glyph_bitmap.clear();
            glyph_bitmap.resize(glyph_bitmap_bounds.0 * glyph_bitmap_bounds.1, 0.0);

            g.draw(|x, y, coverage| {
                glyph_bitmap[(glyph_bitmap_bounds.1 - 1 - y as usize) * glyph_bitmap_bounds.0
                    + x as usize] = coverage;
            });

            let raster_glyph = RasterGlyph {
                origin: (x_offset as f32, y_offset as f32),
                dimensions: (glyph_bitmap_bounds.0 as _, glyph_bitmap_bounds.1 as _),
                pixels: &glyph_bitmap,
                raster_scale: 1.0,
            };

            draw_glyph(raster_glyph);
        }
    }

    /// Draw glyphs with explicit advances. Each glyph is placed sequentially
    /// with the given advance (dx, dy) offsets. Used by
    /// CGContextShowGlyphsWithAdvances.
    pub fn draw_glyphs_with_advances<F>(
        &self,
        font_size: f32,
        glyphs: &[GlyphId],
        advances: &[(f32, f32)],
        origin: (f32, f32),
        mut draw_glyph: F,
    ) where
        F: FnMut(RasterGlyph),
    {
        let mut glyph_bitmap: Vec<f32> = Vec::new();
        let mut current_x = origin.0;
        let mut current_y = origin.1;

        for (i, glyph_id) in glyphs.iter().enumerate() {
            let g = self
                .glyph(*glyph_id)
                .scaled(self.em_scale(font_size))
                .positioned(glyph_position(current_x, 0.0));

            let Some(glyph_bounds) = g.pixel_bounding_box() else {
                // Even if the glyph has no outline, advance the pen.
                if i < advances.len() {
                    current_x += advances[i].0;
                    current_y += advances[i].1;
                }
                continue;
            };

            let x_offset = glyph_bounds.min.x;
            let y_offset = (current_y.round() as i32) - glyph_bounds.max.y;

            let Some(glyph_bitmap_bounds) = bitmap_size(glyph_bounds) else {
                continue;
            };
            glyph_bitmap.clear();
            glyph_bitmap.resize(glyph_bitmap_bounds.0 * glyph_bitmap_bounds.1, 0.0);

            g.draw(|x, y, coverage| {
                glyph_bitmap[(glyph_bitmap_bounds.1 - 1 - y as usize) * glyph_bitmap_bounds.0
                    + x as usize] = coverage;
            });

            let raster_glyph = RasterGlyph {
                origin: (x_offset as f32, y_offset as f32),
                dimensions: (glyph_bitmap_bounds.0 as _, glyph_bitmap_bounds.1 as _),
                pixels: &glyph_bitmap,
                raster_scale: 1.0,
            };

            draw_glyph(raster_glyph);

            if i < advances.len() {
                current_x += advances[i].0;
                current_y += advances[i].1;
            }
        }
    }
}

// =============================================================================
// MARK: - TrueType/OpenType table parsing helpers
// =============================================================================

/// Parse the table directory from raw font file bytes and return all table tags.
fn parse_table_tags_from_raw(data: &[u8]) -> Vec<u32> {
    if data.len() < 12 {
        return Vec::new();
    }

    // Check for TTC (TrueType Collection) — we only handle the first font.
    let offset_to_dir = if &data[0..4] == b"ttcf" {
        if data.len() < 16 {
            return Vec::new();
        }
        // offsetTable[0] is at byte 12 in TTC header
        u32::from_be_bytes([data[12], data[13], data[14], data[15]]) as usize
    } else {
        0
    };

    if data.len() < offset_to_dir + 12 {
        return Vec::new();
    }

    let num_tables =
        u16::from_be_bytes([data[offset_to_dir + 4], data[offset_to_dir + 5]]) as usize;

    let table_dir_start = offset_to_dir + 12;
    let mut tags = Vec::with_capacity(num_tables);

    for i in 0..num_tables {
        let entry_offset = table_dir_start + i * 16;
        if data.len() < entry_offset + 4 {
            break;
        }
        let tag = u32::from_be_bytes([
            data[entry_offset],
            data[entry_offset + 1],
            data[entry_offset + 2],
            data[entry_offset + 3],
        ]);
        tags.push(tag);
    }

    tags
}

/// Parse a specific table from raw font file bytes by its 4-byte tag.
fn parse_table_from_raw(data: &[u8], tag: u32) -> Option<Vec<u8>> {
    if data.len() < 12 {
        return None;
    }

    let offset_to_dir = if &data[0..4] == b"ttcf" {
        if data.len() < 16 {
            return None;
        }
        u32::from_be_bytes([data[12], data[13], data[14], data[15]]) as usize
    } else {
        0
    };

    if data.len() < offset_to_dir + 12 {
        return None;
    }

    let num_tables =
        u16::from_be_bytes([data[offset_to_dir + 4], data[offset_to_dir + 5]]) as usize;

    let table_dir_start = offset_to_dir + 12;

    for i in 0..num_tables {
        let entry_offset = table_dir_start + i * 16;
        if data.len() < entry_offset + 16 {
            break;
        }
        let entry_tag = u32::from_be_bytes([
            data[entry_offset],
            data[entry_offset + 1],
            data[entry_offset + 2],
            data[entry_offset + 3],
        ]);
        if entry_tag == tag {
            let offset = u32::from_be_bytes([
                data[entry_offset + 8],
                data[entry_offset + 9],
                data[entry_offset + 10],
                data[entry_offset + 11],
            ]) as usize;
            let length = u32::from_be_bytes([
                data[entry_offset + 12],
                data[entry_offset + 13],
                data[entry_offset + 14],
                data[entry_offset + 15],
            ]) as usize;
            if offset + length <= data.len() {
                return Some(data[offset..offset + length].to_vec());
            }
            return None;
        }
    }

    None
}

// Standard PostScript glyph names for glyph indices 0..257 (Macintosh
// standard ordering) used by 'post' table format 1.0 and 2.0.
const STANDARD_MAC_GLYPH_NAMES: &[&str] = &[
    ".notdef",
    ".null",
    "nonmarkingreturn",
    "space",
    "exclam",
    "quotedbl",
    "numbersign",
    "dollar",
    "percent",
    "ampersand",
    "quotesingle",
    "parenleft",
    "parenright",
    "asterisk",
    "plus",
    "comma",
    "hyphen",
    "period",
    "slash",
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "colon",
    "semicolon",
    "less",
    "equal",
    "greater",
    "question",
    "at",
    "A",
    "B",
    "C",
    "D",
    "E",
    "F",
    "G",
    "H",
    "I",
    "J",
    "K",
    "L",
    "M",
    "N",
    "O",
    "P",
    "Q",
    "R",
    "S",
    "T",
    "U",
    "V",
    "W",
    "X",
    "Y",
    "Z",
    "bracketleft",
    "backslash",
    "bracketright",
    "asciicircum",
    "underscore",
    "grave",
    "a",
    "b",
    "c",
    "d",
    "e",
    "f",
    "g",
    "h",
    "i",
    "j",
    "k",
    "l",
    "m",
    "n",
    "o",
    "p",
    "q",
    "r",
    "s",
    "t",
    "u",
    "v",
    "w",
    "x",
    "y",
    "z",
    "braceleft",
    "bar",
    "braceright",
    "asciitilde",
    "Adieresis",
    "Aring",
    "Ccedilla",
    "Eacute",
    "Ntilde",
    "Odieresis",
    "Udieresis",
    "aacute",
    "agrave",
    "acircumflex",
    "adieresis",
    "atilde",
    "aring",
    "ccedilla",
    "eacute",
    "egrave",
    "ecircumflex",
    "edieresis",
    "iacute",
    "igrave",
    "icircumflex",
    "idieresis",
    "ntilde",
    "oacute",
    "ograve",
    "ocircumflex",
    "odieresis",
    "otilde",
    "uacute",
    "ugrave",
    "ucircumflex",
    "udieresis",
    "dagger",
    "degree",
    "cent",
    "sterling",
    "section",
    "bullet",
    "paragraph",
    "germandbls",
    "registered",
    "copyright",
    "trademark",
    "acute",
    "dieresis",
    "notequal",
    "AE",
    "Oslash",
    "infinity",
    "plusminus",
    "lessequal",
    "greaterequal",
    "yen",
    "mu",
    "partialdiff",
    "summation",
    "product",
    "pi",
    "integral",
    "ordfeminine",
    "ordmasculine",
    "Omega",
    "ae",
    "oslash",
    "questiondown",
    "exclamdown",
    "logicalnot",
    "radical",
    "florin",
    "approxequal",
    "Delta",
    "guillemotleft",
    "guillemotright",
    "ellipsis",
    "nonbreakingspace",
    "Agrave",
    "Atilde",
    "Otilde",
    "OE",
    "oe",
    "endash",
    "emdash",
    "quotedblleft",
    "quotedblright",
    "quoteleft",
    "quoteright",
    "divide",
    "lozenge",
    "ydieresis",
    "Ydieresis",
    "fraction",
    "currency",
    "guilsinglleft",
    "guilsinglright",
    "fi",
    "fl",
    "daggerdbl",
    "periodcentered",
    "quotesinglbase",
    "quotedblbase",
    "perthousand",
    "Acircumflex",
    "Ecircumflex",
    "Aacute",
    "Edieresis",
    "Egrave",
    "Iacute",
    "Icircumflex",
    "Idieresis",
    "Igrave",
    "Oacute",
    "Ocircumflex",
    "apple",
    "Ograve",
    "Uacute",
    "Ucircumflex",
    "Ugrave",
    "dotlessi",
    "circumflex",
    "tilde",
    "macron",
    "breve",
    "dotaccent",
    "ring",
    "cedilla",
    "hungarumlaut",
    "ogonek",
    "caron",
    "Lslash",
    "lslash",
    "Scaron",
    "scaron",
    "Zcaron",
    "zcaron",
    "brokenbar",
    "Eth",
    "eth",
    "Yacute",
    "yacute",
    "Thorn",
    "thorn",
    "minus",
    "multiply",
    "onesuperior",
    "twosuperior",
    "threesuperior",
    "onehalf",
    "onequarter",
    "threequarters",
    "franc",
    "Gbreve",
    "gbreve",
    "Idotaccent",
    "Scedilla",
    "scedilla",
    "Cacute",
    "cacute",
    "Ccaron",
    "ccaron",
    "dcroat",
];

/// Look up a glyph index from a 'post' table by PostScript name.
fn glyph_id_from_post_table(post_data: &[u8], name: &str, _glyph_count: u32) -> Option<GlyphId> {
    if post_data.len() < 32 {
        return None;
    }

    let format = u32::from_be_bytes([post_data[0], post_data[1], post_data[2], post_data[3]]);

    match format {
        // Format 1.0: standard 258 Macintosh glyphs
        0x00010000 => {
            for (i, &std_name) in STANDARD_MAC_GLYPH_NAMES.iter().enumerate() {
                if std_name == name {
                    return Some(GlyphId(i as u16));
                }
            }
            None
        }
        // Format 2.0: custom glyph names
        0x00020000 => {
            if post_data.len() < 34 {
                return None;
            }
            let num_glyphs = u16::from_be_bytes([post_data[32], post_data[33]]) as usize;
            let indices_start = 34;
            let indices_end = indices_start + num_glyphs * 2;
            if post_data.len() < indices_end {
                return None;
            }

            // Parse the string table (Pascal strings after the index array)
            let mut extra_names: Vec<&str> = Vec::new();
            let mut pos = indices_end;
            while pos < post_data.len() {
                let len = post_data[pos] as usize;
                pos += 1;
                if pos + len > post_data.len() {
                    break;
                }
                let s = std::str::from_utf8(&post_data[pos..pos + len]).unwrap_or("");
                extra_names.push(s);
                pos += len;
            }

            for glyph_idx in 0..num_glyphs {
                let idx_offset = indices_start + glyph_idx * 2;
                let name_index =
                    u16::from_be_bytes([post_data[idx_offset], post_data[idx_offset + 1]]) as usize;

                let glyph_name = if name_index < 258 {
                    STANDARD_MAC_GLYPH_NAMES
                        .get(name_index)
                        .copied()
                        .unwrap_or("")
                } else {
                    let extra_idx = name_index - 258;
                    extra_names.get(extra_idx).copied().unwrap_or("")
                };

                if glyph_name == name {
                    return Some(GlyphId(glyph_idx as u16));
                }
            }
            None
        }
        _ => None,
    }
}

/// Extract a name record from a TrueType 'name' table.
/// `name_id`: 1=family, 2=subfamily, 4=full name, 6=PostScript name
fn name_from_table(data: &[u8], name_id: u16) -> Option<String> {
    if data.len() < 6 {
        return None;
    }
    let count = u16::from_be_bytes([data[2], data[3]]) as usize;
    let string_offset = u16::from_be_bytes([data[4], data[5]]) as usize;

    let mut best: Option<((u8, u8), String)> = None;
    for i in 0..count {
        let record_offset = 6 + i * 12;
        if data.len() < record_offset + 12 {
            break;
        }
        let platform_id = u16::from_be_bytes([data[record_offset], data[record_offset + 1]]);
        let encoding_id = u16::from_be_bytes([data[record_offset + 2], data[record_offset + 3]]);
        let language_id = u16::from_be_bytes([data[record_offset + 4], data[record_offset + 5]]);
        let nid = u16::from_be_bytes([data[record_offset + 6], data[record_offset + 7]]);
        let length =
            u16::from_be_bytes([data[record_offset + 8], data[record_offset + 9]]) as usize;
        let offset =
            u16::from_be_bytes([data[record_offset + 10], data[record_offset + 11]]) as usize;

        if nid != name_id {
            continue;
        }

        let str_start = string_offset + offset;
        if str_start + length > data.len() {
            continue;
        }

        let raw = &data[str_start..str_start + length];

        // OpenType Unicode and Windows names are UTF-16BE, including
        // Windows full-repertoire (10) and symbol (0) encodings.
        // https://learn.microsoft.com/en-us/typography/opentype/spec/name
        let (decoded, unicode) =
            if platform_id == 0 || (platform_id == 3 && matches!(encoding_id, 0 | 1 | 10)) {
                if raw.len() % 2 != 0 {
                    continue;
                }
                let chars: Vec<u16> = raw
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                (String::from_utf16(&chars).ok(), true)
            } else if platform_id == 1 && encoding_id == 0 {
                (
                    Some(encoding_rs::MACINTOSH.decode(raw).0.into_owned()),
                    false,
                )
            } else {
                continue;
            };
        let Some(decoded) = decoded.filter(|name| !name.is_empty()) else {
            continue;
        };
        let rank = (
            u8::from(!matches!(language_id, 0 | 0x0409)),
            u8::from(!unicode),
        );
        if best.as_ref().is_none_or(|(previous, _)| rank < *previous) {
            best = Some((rank, decoded));
        }
    }
    best.map(|(_, name)| name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn korean_text_has_glyphs() {
        // From a message of Cookie Run for Kakao, with a Chinese character.
        for font in [Font::sans_regular_ko(), Font::sans_bold_ko()] {
            for c in "정말로 게스트 로그인을 하시겠습니까? 大 ㅋ ABC".chars() {
                assert_ne!(font.glyph_id_for_unicode(c).0, 0, "{c}");
            }
        }
    }

    #[test]
    fn arrowheads_of_buttons_are_not_boxes() {
        for font in [Font::sans_regular(), Font::sans_bold()] {
            let line = font.displayed_line("\u{25c0} Previous Next \u{25b6}");
            assert!(line.chars().all(|c| font.glyph_id_for_unicode(c).0 != 0));
        }
        // This font has them.
        let text = "\u{25b6}";
        assert_eq!(Font::sans_regular_ko().displayed_line(text), text);
    }

    #[test]
    fn fonts_of_a_size_that_makes_no_sense_draw_nothing() {
        let font = Font::sans_regular();
        for size in [-35.0, 0.0, 1e9, f32::NAN] {
            let left = TextAlignment::Left;
            font.draw(size, "Loading", (0.0, 0.0), None, left, |_| {
                panic!("{size}")
            });
        }
    }

    #[test]
    fn control_characters_are_invisible() {
        let font = Font::sans_regular();
        let glyphs = |text: &str| {
            let mut glyphs = Vec::new();
            let left = TextAlignment::Left;
            font.draw(20.0, text, (0.0, 0.0), None, left, |glyph| {
                glyphs.push((glyph.origin(), glyph.dimensions()));
            });
            glyphs
        };
        // Sword & Poker splits its texts at "\n", but they end with "\r\n".
        for (text, same) in [
            ("a village. \r", "a village. "),
            ("\u{feff}a\u{200b}b\u{ad}\x03", "ab"),
            ("a\tb", "a b"),
        ] {
            assert_eq!(glyphs(text), glyphs(same));
            assert_eq!(
                font.calculate_text_size(20.0, text, None),
                font.calculate_text_size(20.0, same, None)
            );
            assert_eq!(
                font.text_advance_at_size(20.0, text, true),
                font.text_advance_at_size(20.0, same, true)
            );
        }
        assert_eq!(glyphs("\r"), []);
    }

    #[test]
    fn invalid_glyph_metrics_use_notdef() {
        let font = Font::sans_regular();
        let count = font.glyph_count();
        assert!(count > 0 && count < u16::MAX as u32);
        for id in [0, 1, count as u16 - 1] {
            assert_eq!(font.glyph(GlyphId(id)).id(), GlyphId(id));
        }

        let missing = GlyphId(0);
        let valid = font.glyph_id_for_unicode('A');
        for invalid in [GlyphId(count as u16), GlyphId(u16::MAX)] {
            assert_eq!(font.glyph(invalid).id(), missing);
            assert_eq!(font.glyph_advance(invalid), font.glyph_advance(missing));
            assert_eq!(
                font.glyph_left_side_bearing(invalid),
                font.glyph_left_side_bearing(missing)
            );
            assert_eq!(font.glyph_bbox(invalid), font.glyph_bbox(missing));
            assert_eq!(
                font.glyph_advance_at_size(invalid, 20.0, true),
                font.glyph_advance_at_size(missing, 20.0, true)
            );
            assert_eq!(
                font.glyph_bbox_at_size(invalid, 20.0, true),
                font.glyph_bbox_at_size(missing, 20.0, true)
            );
            // Exercise invalid IDs as both sides of a kerning pair.
            assert_eq!(
                font.glyph_positions_at_size(20.0, &[valid, invalid, invalid, valid], true),
                font.glyph_positions_at_size(20.0, &[valid, missing, missing, valid], true)
            );
        }
    }

    #[test]
    fn invalid_glyph_rendering_matches_notdef_in_all_draw_paths() {
        let font = Font::sans_regular();
        let valid = font.glyph_id_for_unicode('A');
        let render = |mode, glyphs: &[GlyphId]| {
            let mut rasters = Vec::new();
            let capture = |glyph: RasterGlyph<'_>| {
                rasters.push((glyph.origin, glyph.dimensions, glyph.pixels.to_vec()));
            };
            match mode {
                0 => font.draw_glyphs(
                    20.0,
                    glyphs.iter().copied(),
                    (0.0, 0.0),
                    CGAffineTransform {
                        a: 1.0,
                        d: 1.0,
                        ..Default::default()
                    },
                    capture,
                ),
                1 => font.draw_glyphs_at_positions(
                    20.0,
                    glyphs,
                    &[(0.0, 0.0), (20.0, 0.0), (40.0, 0.0), (60.0, 0.0)],
                    (0.0, 0.0),
                    capture,
                ),
                _ => font.draw_glyphs_with_advances(
                    20.0,
                    glyphs,
                    &[(20.0, 0.0); 4],
                    (0.0, 0.0),
                    capture,
                ),
            }
            rasters
        };
        for mode in 0..3 {
            let expected = render(mode, &[valid, GlyphId(0), GlyphId(0), valid]);
            assert!(!expected.is_empty());
            for invalid in [GlyphId(font.glyph_count() as u16), GlyphId(u16::MAX)] {
                assert_eq!(render(mode, &[valid, invalid, invalid, valid]), expected);
            }
        }
    }

    #[test]
    fn core_text_glyph_positions_match_raster_scale_and_kerning() {
        let font = Font::sans_regular();
        let font_size = 20.0;
        let glyphs = [
            font.glyph_id_for_char('A' as u16),
            font.glyph_id_for_char('V' as u16),
        ];
        // Core Text uses the same em-based size as CGFont glyph drawing.
        let font_scale = font.em_scale(font_size);
        let first_advance = font
            .rt()
            .glyph(glyphs[0])
            .scaled(font_scale)
            .h_metrics()
            .advance_width;
        let kerning = font.rt().pair_kerning(font_scale, glyphs[0], glyphs[1]);
        let positions = font.glyph_positions_at_size(font_size, &glyphs, true);
        let legacy_positions = font.glyph_positions_at_size(font_size, &glyphs, false);

        assert_eq!(positions[0], 0.0);
        assert!(kerning < 0.0);
        assert!((positions[1] - (first_advance + kerning)).abs() < 0.001);
        // Text without these metrics has Helvetica's em too.
        assert!((legacy_positions[1] - positions[1]).abs() < 0.01);
    }
}

/// Get the PostScript name of a glyph from the 'post' table.
fn glyph_name_from_post_table(
    post_data: &[u8],
    glyph_index: u32,
    _glyph_count: u32,
) -> Option<String> {
    if post_data.len() < 32 {
        return None;
    }

    let format = u32::from_be_bytes([post_data[0], post_data[1], post_data[2], post_data[3]]);

    match format {
        // Format 1.0
        0x00010000 => STANDARD_MAC_GLYPH_NAMES
            .get(glyph_index as usize)
            .map(|s| s.to_string()),
        // Format 2.0
        0x00020000 => {
            if post_data.len() < 34 {
                return None;
            }
            let num_glyphs = u16::from_be_bytes([post_data[32], post_data[33]]) as usize;
            if glyph_index as usize >= num_glyphs {
                return None;
            }
            let indices_start = 34;
            let indices_end = indices_start + num_glyphs * 2;
            if post_data.len() < indices_end {
                return None;
            }

            let idx_offset = indices_start + glyph_index as usize * 2;
            let name_index =
                u16::from_be_bytes([post_data[idx_offset], post_data[idx_offset + 1]]) as usize;

            if name_index < 258 {
                return STANDARD_MAC_GLYPH_NAMES
                    .get(name_index)
                    .map(|s| s.to_string());
            }

            // Parse extra names
            let extra_idx = name_index - 258;
            let mut pos = indices_end;
            let mut current_extra = 0usize;
            while pos < post_data.len() {
                let len = post_data[pos] as usize;
                pos += 1;
                if pos + len > post_data.len() {
                    break;
                }
                if current_extra == extra_idx {
                    return std::str::from_utf8(&post_data[pos..pos + len])
                        .ok()
                        .map(|s| s.to_string());
                }
                pos += len;
                current_extra += 1;
            }
            None
        }
        _ => None,
    }
}
