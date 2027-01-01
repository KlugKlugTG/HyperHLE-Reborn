/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The banner that slides in when an achievement is unlocked: a plate that
//! rises in the corner, or a glossy one in the style of iOS 4 to 6.
//!
//! It's drawn on top of the finished frame, like the performance display. The
//! game doesn't know of it, isn't paused by it and still gets all touches
//! beside it. A tap on it opens the dashboard.

use super::canvas::{font_for, mix, rounded_rect, star, Canvas, Color, Picture};
use super::dashboard::{self, Page};
use super::store::Store;
use super::{metadata, Achievement, State};
use crate::environment::app_picker::localization::Text;
use crate::gles::GLES;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SLIDE: Duration = Duration::from_millis(300);
/// In points.
const WIDTH: f32 = 272.0;
const HEIGHT: f32 = 64.0;
const CLASSIC_WIDTH: f32 = 300.0;
const CLASSIC_HEIGHT: f32 = 52.0;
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
    /// Also show who wrote something on the server, and the like.
    pub posts: bool,
    /// Like those of old versions of iOS.
    pub classic: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            sound: true,
            at_bottom: true,
            seconds: 4,
            posts: true,
            classic: false,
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
            posts: flag("posts", default.posts)?,
            classic: flag("classic", default.classic)?,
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
            ("posts", u64::from(self.posts)),
            ("classic", u64::from(self.classic)),
        ] {
            store.set_meta(&format!("banner_{name}"), &value.to_string())?;
        }
        Ok(())
    }
}

struct Banner {
    heading: String,
    title: String,
    /// How it was earned. May be empty.
    text: String,
    points: i64,
    /// What a tap opens. Only the first one does.
    page: Option<Page>,
}

struct Current {
    banner: Banner,
    /// Where it was drawn last, in pixels of the window.
    frame: (f32, f32, f32, f32),
    started: Instant,
    image: Option<Picture>,
    textures: Vec<(usize, u32)>,
}

impl Current {
    fn is_hit(&self, (x, y): (f32, f32)) -> bool {
        let (left, top, width, height) = self.frame;
        self.banner.page.is_some() && x >= left && y >= top && x < left + width && y < top + height
    }
}

struct Banners {
    settings: Settings,
    waiting: VecDeque<Banner>,
    current: Option<Current>,
}

static BANNERS: Mutex<Banners> = Mutex::new(Banners {
    settings: Settings {
        enabled: true,
        sound: true,
        at_bottom: true,
        seconds: 4,
        posts: true,
        classic: false,
    },
    waiting: VecDeque::new(),
    current: None,
});
/// Whether there is anything to do for [draw], which is called every frame.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SOUND: AtomicBool = AtomicBool::new(false);

fn banners() -> std::sync::MutexGuard<'static, Banners> {
    BANNERS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Loads the settings, when a game starts.
pub(super) fn configure(state: &mut State) {
    let settings = state.with_store(|store| Settings::load(store));
    let mut banners = banners();
    banners.settings = settings.unwrap_or_default();
    banners.waiting.clear();
    banners.current = None;
    ACTIVE.store(false, Ordering::Relaxed);
}

/// Uses other settings from now on.
pub(super) fn change(settings: Settings) {
    banners().settings = settings;
}

/// Something new on the server. See its `src/social.ts` for the kinds.
pub(super) fn show_notification(kind: &str, who: &str, what: &str, page: Page) {
    if !banners().settings.posts {
        return;
    }
    let language = super::language();
    let (heading, title) = match kind {
        "follower" => (language.text(Text::NewFollower).to_string(), who),
        "post" => (language.format(Text::NewPostFrom, &[who]), what),
        "comment" | "answer" => (language.format(Text::NewCommentFrom, &[who]), what),
        _ if what.is_empty() => return,
        _ => (language.text(Text::PlayerNotifications).to_string(), what),
    };
    show(&heading, title, "", 0, page);
}

pub fn show_achievement(achievement: &Achievement) {
    let heading = super::language().text(Text::AchievementUnlocked);
    let definition = &achievement.definition;
    let title = metadata::title_or_id(&definition.title, &definition.id);
    let page = Page::Game(super::current_game());
    let text = &definition.unlocked_text;
    show(heading, &title, text, definition.points, page);
}

/// Shows a banner after those that are waiting.
pub fn show(heading: &str, title: &str, text: &str, points: i64, page: Page) {
    let mut banners = banners();
    if !banners.settings.enabled || banners.waiting.len() >= MAX_WAITING {
        return;
    }
    banners.waiting.push_back(Banner {
        heading: heading.to_string(),
        title: title.to_string(),
        text: text.to_string(),
        points,
        page: Some(page),
    });
    ACTIVE.store(true, Ordering::Relaxed);
}

/// Whether a touch begins on the banner. It's then for [tap] and not for the
/// game.
pub fn touch_down(point: (f32, f32)) -> bool {
    if !is_active() {
        return false;
    }
    banners()
        .current
        .as_ref()
        .is_some_and(|current| current.is_hit(point))
}

/// Opens what the banner tells of, when the finger is lifted there.
pub fn tap(point: (f32, f32)) {
    if !touch_down(point) {
        return;
    }
    let page = {
        let mut banners = banners();
        let visible = Duration::from_secs(banners.settings.seconds);
        let Some(current) = &mut banners.current else {
            return;
        };
        let Some(page) = current.banner.page.take() else {
            return;
        };
        // It slides out at once.
        let end = SLIDE + visible;
        if let Some(started) = Instant::now().checked_sub(end) {
            current.started = current.started.min(started);
        }
        page
    };
    dashboard::show(page);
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
    let linear = (elapsed / slide)
        .min((end - elapsed) / slide)
        .clamp(0.0, 1.0);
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
            frame: Default::default(),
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
    let plate_width = if settings.classic {
        CLASSIC_WIDTH
    } else {
        WIDTH
    };
    let scale = scale.min(view_width / (plate_width + 2.0 * MARGIN));
    if current.image.is_none() {
        current.image = Some(if settings.classic {
            render_classic(&current.banner, scale)
        } else {
            render(&current.banner, scale)
        });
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
    let x = if settings.classic {
        ((view_width - width) / 2.0).round()
    } else {
        (view_width - width - MARGIN * scale).round()
    };
    let hidden = height + MARGIN * scale;
    let y = if settings.at_bottom {
        view_height - hidden * position
    } else {
        MARGIN * scale - hidden * (1.0 - position)
    };
    let origin = (viewport.0 as f32, viewport.1 as f32);
    current.frame = (origin.0 + x, origin.1 + y, width, height);
    f(gles, texture, (x, y, width, height));
}

/// Draws the banner on a fixed-function (GLES 1.x) present path.
pub unsafe fn draw(gles: &mut dyn GLES, viewport: (u32, u32, u32, u32), context_token: usize) {
    with_quad(gles, viewport, context_token, |gles, texture, frame| {
        crate::trainer_ui::draw_texture(gles, viewport, texture, frame)
    });
}

/// Draws the banner on a native OpenGL ES 2.0 present path.
pub unsafe fn draw_es2(gles: &mut dyn GLES, viewport: (u32, u32, u32, u32), context_token: usize) {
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

/// A medal with a star: golden, or gray for what isn't unlocked.
pub(super) fn draw_medal(canvas: &mut Canvas, center: (f32, f32), radius: f32, golden: bool) {
    let tint = |color: Color| {
        if golden {
            return color;
        }
        let gray = 0.3 * color[0] + 0.5 * color[1] + 0.2 * color[2];
        [gray * 0.8, gray * 0.82, gray * 0.86]
    };
    let unit = radius / 17.5;
    let circle =
        |radius: f32| move |x: f32, y: f32| (x - center.0).hypot(y - center.1) - radius * unit;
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

/// Draws them at the right edge, and returns the width that they take.
fn draw_points(canvas: &mut Canvas, points: i64, right: f32, y: f32, scale: f32) -> f32 {
    if points <= 0 {
        return 0.0;
    }
    let points = points.to_string();
    let size = 17.0;
    let measured = font_for(&points, true).calculate_text_size(size * scale, &points, None);
    let width = measured.0 / scale;
    let at = (right - 12.0 - width, y);
    canvas.text(&points, at, size, right, [1.0, 0.86, 0.42]);
    width + 10.0
}

/// A flat dark plate with the medal in a golden frame.
fn render(banner: &Banner, scale: f32) -> Picture {
    let mut canvas = Canvas::new((WIDTH, HEIGHT), scale);
    let plate =
        |inset: f32| move |x: f32, y: f32| rounded_rect((x, y), (WIDTH, HEIGHT), inset, 3.0);
    canvas.fill(plate(0.0), |_, _| ([0.0, 0.0, 0.0], 0.8));
    canvas.fill(plate(1.0), |_, _| ([0.27, 0.32, 0.38], 0.97));
    canvas.fill(plate(2.0), |x, y| {
        let t = (0.6 * x / WIDTH + 0.4 * y / HEIGHT).clamp(0.0, 1.0);
        (mix([0.15, 0.19, 0.25], [0.07, 0.09, 0.12], t), 0.97)
    });
    // A square of 48 points, like a picture for the achievement.
    let frame = |inset: f32| {
        move |x: f32, y: f32| rounded_rect((x - 8.0, y - 8.0), (48.0, 48.0), inset, 3.0)
    };
    canvas.fill(frame(0.0), |_, y| {
        let t = (y - 8.0) / 48.0;
        (mix([1.0, 0.85, 0.42], [0.72, 0.47, 0.1], t), 1.0)
    });
    canvas.fill(frame(1.5), |_, y| {
        let t = (y - 8.0) / 48.0;
        (mix([0.2, 0.25, 0.33], [0.1, 0.13, 0.18], t), 1.0)
    });
    draw_medal(&mut canvas, (32.0, 32.0), 19.0, true);

    let left = 66.0;
    let taken = draw_points(&mut canvas, banner.points, WIDTH, 22.0, scale);
    let width = WIDTH - left - 10.0 - taken;
    let blue = [0.45, 0.73, 0.93];
    let white = [1.0, 1.0, 1.0];
    let gray = [0.62, 0.68, 0.75];
    if banner.text.is_empty() {
        canvas.text(&banner.heading, (left, 14.0), 12.0, width, blue);
        canvas.text(&banner.title, (left, 30.0), 16.0, width, white);
    } else {
        canvas.text(&banner.heading, (left, 7.0), 11.0, width, blue);
        canvas.text(&banner.title, (left, 21.0), 15.0, width, white);
        canvas.text(&banner.text, (left, 41.0), 11.0, width, gray);
    }
    canvas.picture()
}

fn render_classic(banner: &Banner, scale: f32) -> Picture {
    let mut canvas = Canvas::new((CLASSIC_WIDTH, CLASSIC_HEIGHT), scale);
    let white = [1.0, 1.0, 1.0];
    // A glossy dark plate with a light rim.
    canvas.fill(
        |x, y| rounded_rect((x, y), (CLASSIC_WIDTH, CLASSIC_HEIGHT), 0.0, RADIUS),
        |_, _| ([0.0, 0.0, 0.0], 0.65),
    );
    canvas.fill(
        |x, y| rounded_rect((x, y), (CLASSIC_WIDTH, CLASSIC_HEIGHT), 1.0, RADIUS),
        |_, y| {
            (
                mix([0.62, 0.66, 0.72], [0.28, 0.31, 0.36], y / CLASSIC_HEIGHT),
                0.95,
            )
        },
    );
    canvas.fill(
        |x, y| rounded_rect((x, y), (CLASSIC_WIDTH, CLASSIC_HEIGHT), 2.0, RADIUS),
        |_, y| {
            let half = CLASSIC_HEIGHT / 2.0;
            let color = if y < half {
                mix([0.36, 0.41, 0.49], [0.18, 0.22, 0.29], y / half)
            } else {
                mix([0.09, 0.12, 0.18], [0.14, 0.18, 0.25], (y - half) / half)
            };
            (color, 0.96)
        },
    );
    draw_medal(&mut canvas, (28.0, CLASSIC_HEIGHT / 2.0), 17.5, true);

    let mut width = CLASSIC_WIDTH - 54.0 - 10.0;
    width -= draw_points(&mut canvas, banner.points, CLASSIC_WIDTH, 17.0, scale);
    let gray = [0.78, 0.83, 0.9];
    canvas.text(&banner.heading, (54.0, 9.0), 12.0, width, gray);
    let shadow = [0.0, 0.0, 0.0];
    canvas.text(&banner.title, (54.0, 23.0), 16.0, width, shadow);
    canvas.text(&banner.title, (54.0, 24.0), 16.0, width, white);
    canvas.picture()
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
            posts: false,
            classic: true,
        };
        changed.save(&store).unwrap();
        assert_eq!(Settings::load(&store).unwrap(), changed);
    }

    #[test]
    fn only_a_tap_on_the_banner_opens_something() {
        let current = Current {
            banner: Banner {
                heading: String::new(),
                title: String::new(),
                text: String::new(),
                points: 0,
                page: Some(Page::Post(3)),
            },
            frame: (100.0, 500.0, 200.0, 50.0),
            started: Instant::now(),
            image: None,
            textures: Vec::new(),
        };
        assert!(current.is_hit((100.0, 549.0)));
        assert!(!current.is_hit((99.0, 510.0)));
        assert!(!current.is_hit((150.0, 550.0)));
        let mut opened = current;
        opened.banner.page = None;
        assert!(!opened.is_hit((150.0, 510.0)));
    }

    #[test]
    fn the_pictures_have_rounded_corners_and_text() {
        let banner = |title: &str, text: &str| Banner {
            heading: "Achievement unlocked".to_string(),
            title: title.to_string(),
            text: text.to_string(),
            points: 25,
            page: None,
        };
        let long = "Very long title ".repeat(9);
        let looks: [(fn(&Banner, f32) -> Picture, f32, f32); 2] = [
            (render, WIDTH, HEIGHT),
            (render_classic, CLASSIC_WIDTH, CLASSIC_HEIGHT),
        ];
        for (render, width, height) in looks {
            let (width, height) = (2 * width as usize, 2 * height as usize);
            let short = render(&banner("First", "Win a game"), 2.0);
            let size = (short.width as usize, short.height as usize);
            assert_eq!(size, (width, height));
            assert!(short.pixels[3] < 40);
            let middle = (height / 2 * width + width / 2) * 4;
            assert!(short.pixels[middle + 3] > 240);
            // A long title isn't drawn over the points.
            let long = render(&banner(&long, &long), 2.0);
            let points = |picture: &Picture| {
                (0..height)
                    .flat_map(|y| {
                        let end = (y + 1) * width * 4;
                        picture.pixels[end - 50 * 4..end].to_vec()
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(points(&short), points(&long));
            if let Some(path) = std::env::var_os("HYPERHLE_TEST_BANNER") {
                let path = std::path::PathBuf::from(path).join(width.to_string());
                std::fs::write(path, short.pixels).unwrap();
            }
        }
    }
}
