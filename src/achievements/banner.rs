/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The banner that slides in when an achievement is unlocked, in the style of
//! those of iOS 4 to 6.
//!
//! It's drawn on top of the finished frame, like the performance display. The
//! game doesn't know of it, isn't paused by it and still gets all touches.

use super::store::Store;
use super::{Achievement, State};
use crate::font::{Font, TextAlignment};
use crate::gles::GLES;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SLIDE: Duration = Duration::from_millis(300);
/// In points.
const WIDTH: f32 = 300.0;
const HEIGHT: f32 = 52.0;
const MARGIN: f32 = 6.0;
const RADIUS: f32 = 9.0;
/// Don't keep the player busy for minutes when a game reports what they earned
/// long ago.
const MAX_WAITING: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub enabled: bool,
    pub sound: bool,
    pub at_bottom: bool,
    pub seconds: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            sound: true,
            at_bottom: false,
            seconds: 4,
        }
    }
}

impl Settings {
    pub fn load(store: &Store) -> super::store::Result<Self> {
        let default = Settings::default();
        let get = |name: &str| store.meta(&format!("banner_{name}"));
        let flag = |name: &str, default: bool| {
            Ok::<_, rusqlite::Error>(get(name)?.map_or(default, |value| value == "1"))
        };
        Ok(Settings {
            enabled: flag("enabled", default.enabled)?,
            sound: flag("sound", default.sound)?,
            at_bottom: flag("at_bottom", default.at_bottom)?,
            seconds: get("seconds")?
                .and_then(|value| value.parse().ok())
                .map_or(default.seconds, |seconds: u64| seconds.clamp(1, 30)),
        })
    }

    pub fn save(&self, store: &Store) -> super::store::Result<()> {
        for (name, value) in [
            ("enabled", u64::from(self.enabled)),
            ("sound", u64::from(self.sound)),
            ("at_bottom", u64::from(self.at_bottom)),
            ("seconds", self.seconds),
        ] {
            store.set_meta(&format!("banner_{name}"), &value.to_string())?;
        }
        Ok(())
    }
}

struct Banner {
    heading: String,
    title: String,
    points: i64,
}

struct Current {
    banner: Banner,
    started: Instant,
    image: Option<Picture>,
    textures: Vec<(usize, u32)>,
}

struct Picture {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

struct Banners {
    settings: Settings,
    heading: String,
    waiting: VecDeque<Banner>,
    current: Option<Current>,
}

static BANNERS: Mutex<Banners> = Mutex::new(Banners {
    settings: Settings {
        enabled: true,
        sound: true,
        at_bottom: false,
        seconds: 4,
    },
    heading: String::new(),
    waiting: VecDeque::new(),
    current: None,
});
/// Whether there is anything to do for [draw], which is called every frame.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SOUND: AtomicBool = AtomicBool::new(false);

fn banners() -> std::sync::MutexGuard<'static, Banners> {
    BANNERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Loads the settings, when a game starts.
pub(super) fn configure(state: &mut State) {
    let loaded = state.with_store(|store| {
        let heading = store.meta("banner_heading")?;
        Ok((Settings::load(store)?, heading))
    });
    let (settings, heading) = loaded.unwrap_or_default();
    let mut banners = banners();
    banners.settings = settings;
    banners.heading = heading.unwrap_or_else(|| "Achievement unlocked".to_string());
    banners.waiting.clear();
    banners.current = None;
    ACTIVE.store(false, Ordering::Relaxed);
}

pub fn show_achievement(achievement: &Achievement) {
    let heading = banners().heading.clone();
    let definition = &achievement.definition;
    let title = match definition.title.as_str() {
        "" => &definition.id,
        title => title,
    };
    show(&heading, title, definition.points);
}

/// Shows a banner after those that are waiting.
pub fn show(heading: &str, title: &str, points: i64) {
    let mut banners = banners();
    if !banners.settings.enabled || banners.waiting.len() >= MAX_WAITING {
        return;
    }
    banners.waiting.push_back(Banner {
        heading: heading.to_string(),
        title: title.to_string(),
        points,
    });
    ACTIVE.store(true, Ordering::Relaxed);
}

/// Whether the sound should be played now.
pub fn take_sound_request() -> bool {
    SOUND.swap(false, Ordering::Relaxed)
}

/// Whether the screen has to be redrawn although the game doesn't do it.
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// How far the banner has slid in, or `None` at the end.
fn position(elapsed: Duration, visible: Duration) -> Option<f32> {
    let slide = SLIDE.as_secs_f32();
    let elapsed = elapsed.as_secs_f32();
    let end = 2.0 * slide + visible.as_secs_f32();
    if elapsed >= end {
        return None;
    }
    let linear = (elapsed / slide).min((end - elapsed) / slide).clamp(0.0, 1.0);
    // UIViewAnimationCurveEaseInOut
    Some(linear * linear * (3.0 - 2.0 * linear))
}

/// Calls `f` with the texture and the frame of the banner.
unsafe fn with_quad(
    gles: &mut dyn GLES,
    viewport: (u32, u32, u32, u32),
    context_token: usize,
    f: impl FnOnce(&mut dyn GLES, u32, (f32, f32, f32, f32)),
) {
    if !is_active() {
        return;
    }
    let mut banners = banners();
    let settings = banners.settings;
    if banners.current.is_none() {
        let Some(banner) = banners.waiting.pop_front() else {
            ACTIVE.store(false, Ordering::Relaxed);
            return;
        };
        if settings.sound {
            SOUND.store(true, Ordering::Relaxed);
        }
        banners.current = Some(Current {
            banner,
            started: Instant::now(),
            image: None,
            textures: Vec::new(),
        });
    }
    let current = banners.current.as_mut().unwrap();
    let visible = Duration::from_secs(settings.seconds);
    let Some(position) = position(current.started.elapsed(), visible) else {
        // Textures belong to the context they were made in.
        for (token, texture) in &current.textures {
            if *token == context_token {
                gles.DeleteTextures(1, texture);
            }
        }
        banners.current = None;
        return;
    };

    let (view_width, view_height) = (viewport.2 as f32, viewport.3 as f32);
    // The same size as on an iPhone, but not huge on an iPad or a monitor.
    let scale = (view_width.min(view_height) / 320.0).clamp(0.5, 4.0);
    let scale = scale.min(view_width / (WIDTH + 2.0 * MARGIN));
    if current.image.is_none() {
        current.image = Some(render(&current.banner, scale));
    }
    let image = current.image.as_ref().unwrap();
    let texture = match current
        .textures
        .iter()
        .find(|(token, _)| *token == context_token)
    {
        Some(&(_, texture)) => texture,
        None => {
            let texture = crate::trainer_ui::upload_texture(
                gles,
                &image.pixels,
                image.width as usize,
                image.height as usize,
            );
            current.textures.push((context_token, texture));
            texture
        }
    };
    let (width, height) = (image.width as f32, image.height as f32);
    let x = ((view_width - width) / 2.0).round();
    let hidden = height + MARGIN * scale;
    let y = if settings.at_bottom {
        view_height - hidden * position
    } else {
        MARGIN * scale - hidden * (1.0 - position)
    };
    f(gles, texture, (x, y, width, height));
}

/// Draws the banner on a fixed-function (GLES 1.x) present path.
pub unsafe fn draw(
    gles: &mut dyn GLES,
    viewport: (u32, u32, u32, u32),
    context_token: usize,
) {
    with_quad(gles, viewport, context_token, |gles, texture, frame| {
        crate::trainer_ui::draw_texture(gles, viewport, texture, frame)
    });
}

/// Draws the banner on a native OpenGL ES 2.0 present path.
pub unsafe fn draw_es2(
    gles: &mut dyn GLES,
    viewport: (u32, u32, u32, u32),
    context_token: usize,
) {
    with_quad(gles, viewport, context_token, |gles, texture, frame| {
        crate::trainer_ui::draw_texture_es2(
            gles,
            viewport,
            context_token,
            texture,
            frame,
            (1.0, 1.0),
        )
    });
}

// Drawing

type Color = [f32; 3];

struct Canvas {
    width: u32,
    height: u32,
    scale: f32,
    /// Straight alpha, from 0 to 1.
    pixels: Vec<[f32; 4]>,
}

impl Canvas {
    fn new(size: (f32, f32), scale: f32) -> Self {
        let width = (size.0 * scale).round() as u32;
        let height = (size.1 * scale).round() as u32;
        Canvas {
            width,
            height,
            scale,
            pixels: vec![[0.0; 4]; (width * height) as usize],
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
    fn fill(
        &mut self,
        distance: impl Fn(f32, f32) -> f32,
        color: impl Fn(f32, f32) -> (Color, f32),
    ) {
        for y in 0..self.height {
            for x in 0..self.width {
                let at = (
                    (x as f32 + 0.5) / self.scale,
                    (y as f32 + 0.5) / self.scale,
                );
                let coverage = (0.5 - distance(at.0, at.1) * self.scale).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    let (color, opacity) = color(at.0, at.1);
                    self.blend(x, y, color, coverage * opacity);
                }
            }
        }
    }

    /// Draws a line of text, shortened to fit into `width`.
    fn text(&mut self, text: &str, at: (f32, f32), size: f32, width: f32, color: Color) {
        let font = font_for(text);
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

fn font_for(text: &str) -> Font {
    use crate::frameworks::uikit::ui_font::{is_arabic_char, is_cjk_char};
    if text.chars().any(|c| is_cjk_char(c as u32)) {
        Font::sans_bold_zh()
    } else if text.chars().any(|c| is_arabic_char(c as u32)) {
        Font::sans_bold_ar()
    } else {
        Font::sans_bold()
    }
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t.clamp(0.0, 1.0))
}

fn rounded_rect(x: f32, y: f32, inset: f32, radius: f32) -> f32 {
    let half = (WIDTH / 2.0 - inset, HEIGHT / 2.0 - inset);
    let radius = radius - inset;
    let dx = (x - WIDTH / 2.0).abs() - half.0 + radius;
    let dy = (y - HEIGHT / 2.0).abs() - half.1 + radius;
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

fn star(x: f32, y: f32, center: (f32, f32), outer: f32) -> f32 {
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

/// A medal with a star: golden, or gray for what isn't unlocked.
fn draw_medal(canvas: &mut Canvas, center: (f32, f32), radius: f32, golden: bool) {
    let tint = |color: Color| {
        if golden {
            return color;
        }
        let gray = 0.3 * color[0] + 0.5 * color[1] + 0.2 * color[2];
        [gray * 0.8, gray * 0.82, gray * 0.86]
    };
    let unit = radius / 17.5;
    let circle = |radius: f32| {
        move |x: f32, y: f32| (x - center.0).hypot(y - center.1) - radius * unit
    };
    // From the top to the bottom of the medal.
    let shade = |from: Color, to: Color| {
        move |_x: f32, y: f32| {
            let t = (y - center.1 + radius) / (2.0 * radius);
            (tint(mix(from, to, t)), 1.0)
        }
    };
    canvas.fill(circle(17.5), shade([0.35, 0.22, 0.02], [0.35, 0.22, 0.02]));
    canvas.fill(circle(16.5), shade([1.0, 0.93, 0.6], [0.8, 0.52, 0.08]));
    canvas.fill(circle(13.0), shade([0.86, 0.6, 0.12], [0.98, 0.83, 0.38]));
    let size = 10.5 * unit;
    canvas.fill(
        |x, y| star(x, y - unit, center, size),
        shade([0.55, 0.35, 0.04], [0.55, 0.35, 0.04]),
    );
    canvas.fill(
        |x, y| star(x, y, center, size),
        shade([1.0, 1.0, 0.92], [1.0, 0.92, 0.62]),
    );
}

/// The medal as a picture with premultiplied alpha.
pub fn medal_image(golden: bool, side: u32) -> crate::image::Image {
    let mut canvas = Canvas::new((side as f32, side as f32), 1.0);
    let half = side as f32 / 2.0;
    draw_medal(&mut canvas, (half, half), half, golden);
    let pixels = canvas.pixels.iter().flat_map(|&[r, g, b, a]| {
        [r * a, g * a, b * a, a].map(|value| (value * 255.0).round() as u8)
    });
    crate::image::Image::from_pixels(side, side, pixels.collect())
}

fn render(banner: &Banner, scale: f32) -> Picture {
    let mut canvas = Canvas::new((WIDTH, HEIGHT), scale);
    let white = [1.0, 1.0, 1.0];
    // A glossy dark plate with a light rim.
    canvas.fill(
        |x, y| rounded_rect(x, y, 0.0, RADIUS),
        |_, _| ([0.0, 0.0, 0.0], 0.65),
    );
    canvas.fill(
        |x, y| rounded_rect(x, y, 1.0, RADIUS),
        |_, y| (mix([0.62, 0.66, 0.72], [0.28, 0.31, 0.36], y / HEIGHT), 0.95),
    );
    canvas.fill(
        |x, y| rounded_rect(x, y, 2.0, RADIUS),
        |_, y| {
            let half = HEIGHT / 2.0;
            let color = if y < half {
                mix([0.36, 0.41, 0.49], [0.18, 0.22, 0.29], y / half)
            } else {
                mix([0.09, 0.12, 0.18], [0.14, 0.18, 0.25], (y - half) / half)
            };
            (color, 0.96)
        },
    );
    draw_medal(&mut canvas, (28.0, HEIGHT / 2.0), 17.5, true);

    let mut width = WIDTH - 54.0 - 10.0;
    if banner.points > 0 {
        let points = banner.points.to_string();
        let size = 17.0;
        let measured = font_for(&points).calculate_text_size(size * scale, &points, None);
        let points_width = measured.0 / scale;
        width -= points_width + 10.0;
        let at = (WIDTH - 12.0 - points_width, 17.0);
        canvas.text(&points, at, size, WIDTH, [1.0, 0.86, 0.42]);
    }
    let gray = [0.78, 0.83, 0.9];
    canvas.text(&banner.heading, (54.0, 9.0), 12.0, width, gray);
    let shadow = [0.0, 0.0, 0.0];
    canvas.text(&banner.title, (54.0, 23.0), 16.0, width, shadow);
    canvas.text(&banner.title, (54.0, 24.0), 16.0, width, white);
    Picture {
        width: canvas.width,
        height: canvas.height,
        pixels: canvas
            .pixels
            .iter()
            .flat_map(|pixel| pixel.map(|value| (value * 255.0).round() as u8))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_slides_in_and_out() {
        let visible = Duration::from_secs(4);
        let at = |milliseconds| position(Duration::from_millis(milliseconds), visible);
        assert_eq!(at(0), Some(0.0));
        assert!((at(150).unwrap() - 0.5).abs() < 0.01);
        assert_eq!(at(1000), Some(1.0));
        assert!(at(4500).unwrap() < 0.5);
        assert_eq!(at(4700), None);
    }

    #[test]
    fn settings_are_kept() {
        let store = Store::in_memory().unwrap();
        assert_eq!(Settings::load(&store).unwrap(), Settings::default());
        let changed = Settings {
            enabled: false,
            sound: false,
            at_bottom: true,
            seconds: 8,
        };
        changed.save(&store).unwrap();
        assert_eq!(Settings::load(&store).unwrap(), changed);
    }

    #[test]
    fn the_picture_has_rounded_corners_and_text() {
        let banner = |title: &str| Banner {
            heading: "Achievement unlocked".to_string(),
            title: title.to_string(),
            points: 25,
        };
        let short = render(&banner("First"), 2.0);
        assert_eq!((short.width, short.height), (600, 104));
        assert_eq!(short.pixels[3], 0);
        let middle = (52 * 600 + 300) * 4;
        assert!(short.pixels[middle + 3] > 240);
        // A long title isn't drawn over the points.
        let long = render(&banner(&"Very long title ".repeat(9)), 2.0);
        let points = |picture: &Picture| {
            (0..104)
                .flat_map(|y| picture.pixels[(y * 600 + 550) * 4..(y * 600 + 600) * 4].to_vec())
                .collect::<Vec<_>>()
        };
        assert_eq!(points(&short), points(&long));
        if let Some(path) = std::env::var_os("HYPERHLE_TEST_BANNER") {
            std::fs::write(path, short.pixels).unwrap();
        }
    }
}
