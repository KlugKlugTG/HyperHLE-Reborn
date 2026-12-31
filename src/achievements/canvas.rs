/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Pictures for what is drawn on top of games: [super::banner] and
//! [super::dashboard].

use crate::font::{Font, TextAlignment};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub(super) struct Picture {
    pub(super) width: u32,
    pub(super) height: u32,
    /// RGBA, with straight alpha.
    pub(super) pixels: Vec<u8>,
}

pub(super) type Color = [f32; 3];

pub(super) struct Canvas {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) scale: f32,
    /// Straight alpha, from 0 to 1.
    pub(super) pixels: Vec<[f32; 4]>,
}

impl Canvas {
    pub(super) fn new(size: (f32, f32), scale: f32) -> Self {
        let width = (size.0 * scale).round() as u32;
        let height = (size.1 * scale).round() as u32;
        Canvas {
            width,
            height,
            scale,
            pixels: vec![[0.0; 4]; (width * height) as usize],
        }
    }

    pub(super) fn picture(&self) -> Picture {
        let bytes = |pixel: &[f32; 4]| pixel.map(|value| (value * 255.0).round() as u8);
        Picture {
            width: self.width,
            height: self.height,
            pixels: self.pixels.iter().flat_map(bytes).collect(),
        }
    }

    fn blend(&mut self, x: u32, y: u32, color: Color, alpha: f32) {
        let pixel = &mut self.pixels[(y * self.width + x) as usize];
        let result = alpha + pixel[3] * (1.0 - alpha);
        if result <= 0.0 {
            return;
        }
        for (channel, value) in color.iter().enumerate() {
            let below = pixel[channel] * pixel[3] * (1.0 - alpha);
            pixel[channel] = (value * alpha + below) / result;
        }
        pixel[3] = result;
    }

    /// Fills a shape. `distance` is how far a point is outside of it, and
    /// `color` gives a color and the opacity. All are in points.
    pub(super) fn fill(
        &mut self,
        distance: impl Fn(f32, f32) -> f32,
        color: impl Fn(f32, f32) -> (Color, f32),
    ) {
        for y in 0..self.height {
            for x in 0..self.width {
                let at = ((x as f32 + 0.5) / self.scale, (y as f32 + 0.5) / self.scale);
                let coverage = (0.5 - distance(at.0, at.1) * self.scale).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let (color, opacity) = color(at.0, at.1);
                    self.blend(x, y, color, coverage * opacity);
                }
            }
        }
    }

    /// Draws a line of bold text, shortened to fit into `width`.
    pub(super) fn text(&mut self, text: &str, at: (f32, f32), size: f32, width: f32, color: Color) {
        self.draw_text(&font_for(text, true), text, at, size, width, color);
    }

    pub(super) fn plain_text(
        &mut self,
        text: &str,
        at: (f32, f32),
        size: f32,
        width: f32,
        color: Color,
    ) {
        self.draw_text(&font_for(text, false), text, at, size, width, color);
    }

    fn draw_text(
        &mut self,
        font: &Font,
        text: &str,
        at: (f32, f32),
        size: f32,
        width: f32,
        color: Color,
    ) {
        let (size, width) = (size * self.scale, width * self.scale);
        let mut text = text.to_string();
        let measure = |text: &str| font.calculate_text_size(size, text, None).0;
        if measure(&text) > width {
            while !text.is_empty() && measure(&format!("{text}…")) > width {
                text.pop();
            }
            text = format!("{}…", text.trim_end());
        }
        let (left, top) = (at.0 * self.scale, at.1 * self.scale);
        let mut covered = Vec::new();
        font.draw(
            size,
            &text,
            (left, top),
            None,
            TextAlignment::Left,
            |glyph| {
                let (origin, (columns, rows)) = (glyph.origin(), glyph.dimensions());
                for row in 0..rows {
                    for column in 0..columns {
                        let x = origin.0.round() as i32 + column;
                        let y = origin.1.round() as i32 + row;
                        covered.push((x, y, glyph.pixel_at((column, row))));
                    }
                }
            },
        );
        for (x, y, coverage) in covered {
            if (0..self.width as i32).contains(&x) && (0..self.height as i32).contains(&y) {
                self.blend(x as u32, y as u32, color, coverage.clamp(0.0, 1.0));
            }
        }
    }
}

/// Loading a font takes longer than drawing with it.
pub(super) fn font_for(text: &str, bold: bool) -> Rc<Font> {
    use crate::frameworks::uikit::ui_font::{is_arabic_char, is_cjk_char};
    thread_local! {
        static FONTS: RefCell<HashMap<(u8, bool), Rc<Font>>> = RefCell::default();
    }
    let (script, load): (u8, fn() -> Font) = if text.chars().any(|c| is_cjk_char(c as u32)) {
        (
            0,
            if bold {
                Font::sans_bold_zh
            } else {
                Font::sans_regular_zh
            },
        )
    } else if text.chars().any(|c| is_arabic_char(c as u32)) {
        (
            1,
            if bold {
                Font::sans_bold_ar
            } else {
                Font::sans_regular_ar
            },
        )
    } else {
        (
            2,
            if bold {
                Font::sans_bold
            } else {
                Font::sans_regular
            },
        )
    };
    FONTS.with(|fonts| {
        let mut fonts = fonts.borrow_mut();
        fonts
            .entry((script, bold))
            .or_insert_with(|| Rc::new(load()))
            .clone()
    })
}

/// The width of a line in points.
pub(super) fn text_width(text: &str, size: f32, bold: bool) -> f32 {
    // Measured larger, because fonts round.
    font_for(text, bold)
        .calculate_text_size(size * 4.0, text, None)
        .0
        / 4.0
}

/// Breaks a text into lines of plain text, at most `maximum`.
pub(super) fn wrap(text: &str, size: f32, width: f32, maximum: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let longer = match line.as_str() {
                "" => word.to_string(),
                line => format!("{line} {word}"),
            };
            if line.is_empty() || text_width(&longer, size, false) <= width {
                line = longer;
            } else {
                lines.push(std::mem::replace(&mut line, word.to_string()));
            }
        }
        lines.push(line);
    }
    if lines.len() > maximum {
        lines.truncate(maximum);
        if let Some(last) = lines.last_mut() {
            last.push('…');
        }
    }
    lines
}

pub(super) fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

/// How far a point is outside of a rectangle with round corners, which begins
/// at the origin. `inset` makes it smaller on all sides.
pub(super) fn rounded_rect(
    (x, y): (f32, f32),
    (width, height): (f32, f32),
    inset: f32,
    radius: f32,
) -> f32 {
    let radius = (radius - inset).max(0.0);
    let dx = (x - width / 2.0).abs() - width / 2.0 + inset + radius;
    let dy = (y - height / 2.0).abs() - height / 2.0 + inset + radius;
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

pub(super) fn star(x: f32, y: f32, center: (f32, f32), outer: f32) -> f32 {
    let (dx, dy) = (x - center.0, y - center.1);
    let sector = std::f32::consts::PI / 5.0;
    let angle = dx.atan2(-dy).rem_euclid(2.0 * sector);
    let angle = angle.min(2.0 * sector - angle);
    let length = dx.hypot(dy);
    let (px, py) = (length * angle.cos(), length * angle.sin());
    // The edge from a tip to the corner between two tips.
    let inner = outer * 0.42;
    let (ex, ey) = (inner * sector.cos() - outer, inner * sector.sin());
    ((px - outer) * -ey + py * ex) / -ex.hypot(ey)
}
