/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Appearance of UIKit controls before the iOS 7 redesign.
//! https://developer.apple.com/library/archive/documentation/UserExperience/Conceptual/TransitionGuide/Bars.html

use super::ui_application::{
    UIInterfaceOrientation, UIInterfaceOrientationLandscapeLeft,
    UIInterfaceOrientationLandscapeRight, UIInterfaceOrientationPortraitUpsideDown,
};
use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{cg_image, CGPoint, CGRect, CGSize};
use crate::image::Image;
use crate::libc::time::current_minute;
use crate::objc::{id, msg, msg_class, nil};
use crate::Environment;

const STATUS_HEIGHT: f32 = 20.0;

pub(super) fn enabled(env: &Environment) -> bool {
    env.options.ios_version.is_some_and(|(major, _, _)| major < 7)
        || env.bins.first().is_some_and(|app| {
            app.linked_before_ios_4
                || app.ios_sdk_major.or_else(|| env.bundle.build_sdk_major())
                    .is_some_and(|major| major < 7)
        })
}

#[derive(Clone, Copy)]
pub(super) enum Surface {
    Bar,
    /// A bar at the bottom has its dark line above, not below.
    Toolbar,
    Button { back: bool, done: bool },
    Row { first: bool, last: bool, selected: bool, separator: bool },
    Progress(bool),
    Status { dark: bool, wifi: Option<i32>, battery: i32 },
    PickerFrame,
    PickerWheel,
    /// Marks the selected row. iOS 7 has two lines instead of a tinted bar.
    PickerSelection { classic: bool },
    /// The background of an alert, or of an action sheet along the bottom.
    AlertCard { sheet: bool },
    AlertButton { sheet: bool, cancel: bool, red: bool, pressed: bool },
    /// A button of an alert since iOS 7.
    Flat { pressed: bool },
}

// Measured on an iPod touch with iOS 3.
const BAR_COLORS: [u32; 4] = [0xb3bfcf, 0x8ea0b6, 0x8195af, 0x7288a5];

/// Premultiplied alpha.
fn translucent(rgba: [u8; 4], alpha: f32) -> [u8; 4] {
    let [r, g, b, _] = rgba.map(|part| (part as f32 * alpha) as u8);
    [r, g, b, (255.0 * alpha) as u8]
}

fn blend(a: u32, b: u32, t: f32) -> [u8; 4] {
    let mut rgba = [255; 4];
    for (i, shift) in [16, 8, 0].into_iter().enumerate() {
        let start = ((a >> shift) & 255) as f32;
        let end = ((b >> shift) & 255) as f32;
        rgba[i] = (start + (end - start) * t) as u8;
    }
    rgba
}

impl Surface {
    fn pixel(self, x: i32, y: i32, w: i32, h: i32) -> [u8; 4] {
        let t = y as f32 / (h - 1).max(1) as f32;
        let bottom = h - 1 - y;
        let mut dx = x.min(w - 1 - x);
        let mut dy = y.min(bottom);
        let (radius, border, colors) = match self {
            Self::Bar => {
                if y == 0 { return [197, 206, 218, 255]; }
                if bottom == 0 { return [54, 65, 90, 255]; }
                (0, 0, BAR_COLORS)
            }
            Self::Toolbar => {
                if y == 0 { return [45, 48, 51, 255]; }
                if y == 1 { return [216, 222, 230, 255]; }
                (0, 0, BAR_COLORS)
            }
            Self::Button { back, done } => {
                if back {
                    let inset = ((y * 2 - h + 1).abs() * 3 + 4) / 8;
                    dx = (x - inset).min(w - 1 - x);
                    if dx < 0 { return [0; 4]; }
                }
                if done {
                    (5, 0x1846b2, [0x7a9dea, 0x4175e2, 0x215fdd, 0x2463de])
                } else {
                    (5, 0x375073, [0x8da3c0, 0x5e7da6, 0x456898, 0x4a6c9b])
                }
            }
            Self::Row { first, last, selected, separator } => {
                if !first && y < 10 { dy = bottom; }
                if !last && bottom < 10 {
                    dy = y;
                    if separator && bottom == 0 { return [168, 171, 173, 255]; }
                }
                let colors = if selected {
                    [0x0586fa, 0x0263f0, 0x0263f0, 0x0145e0]
                } else {
                    [0xffffff; 4]
                };
                (10, 0xa8abad, colors)
            }
            Self::Progress(true) => (h / 2, 0x1b56af, [0x91caff, 0x69aafb, 0x1475ef, 0x0461e6]),
            Self::Progress(false) => (h / 2, 0x999999, [0xbcbcbc, 0xeaeaea, 0xeaeaea, 0xffffff]),
            Self::Status { dark, wifi, battery } => {
                if let Some(rgb) = status_symbol(x, y, w, dark, wifi, battery) {
                    return rgb;
                }
                if dark { return [0, 0, 0, 255]; }
                if bottom == 0 { return [92, 99, 104, 255]; }
                (0, 0, [0xeff6f9, 0xd5dde0, 0xd3dcdf, 0xbdc5c9])
            }
            Self::PickerFrame => (0, 0, [0x8b8c97, 0x4b4c5b, 0x33343f, 0x282936]),
            Self::PickerWheel => {
                if dx == 0 { return [60, 62, 74, 255]; }
                // The wheel gets darker where it turns away.
                let shade = (2.0 * t - 1.0).powi(4) * 0.6;
                return blend(0xf8f8fb, 0x1c1d28, shade);
            }
            Self::Flat { pressed } => {
                return if pressed { [217, 217, 217, 255] } else { [0; 4] };
            }
            Self::AlertCard { sheet: true } => {
                let color = match y {
                    0 => [20, 22, 26, 255],
                    1 => [140, 146, 156, 255],
                    2..24 => blend(0x757c88, 0x4c525d, y as f32 / 24.0),
                    _ => blend(0x3f444e, 0x24272d, t),
                };
                return translucent(color, 0.92);
            }
            Self::AlertCard { sheet: false } => {
                let corner = |radius: i32, inset: i32| {
                    let (dx, dy) = (dx - inset, dy - inset);
                    let edge = (radius - dx).max(0).pow(2) + (radius - dy).max(0).pow(2);
                    dx >= 0 && dy >= 0 && edge <= radius * (radius + 1)
                };
                if !corner(12, 0) { return [0; 4]; }
                if !corner(10, 2) { return translucent([255; 4], 0.85); }
                // The light falls on it from above, in a wide arc.
                let from_middle = (2 * x - w) as f32 / w as f32;
                let arc = 28.0 - 14.0 * from_middle * from_middle;
                let color = if (y as f32) < arc {
                    blend(0x9aa7c0, 0x4a5c82, y as f32 / arc)
                } else {
                    [13, 32, 75, 255]
                };
                return translucent(color, 0.88);
            }
            Self::AlertButton { sheet, cancel, red, pressed } => {
                let colors = match (sheet, cancel, red, pressed) {
                    (true, _, _, true) => [0x6aa5f2, 0x2f78e4, 0x1c62d6, 0x2a73e8],
                    (true, _, true, _) => [0xe08a8a, 0xc43b3b, 0xb01717, 0xc42222],
                    (true, true, _, _) => [0x767b85, 0x3f444d, 0x24282f, 0x30353e],
                    (true, ..) => [0xffffff, 0xeeeff1, 0xdfe1e5, 0xd3d6db],
                    (_, _, _, true) => [0x5f6d8c, 0x2c3c62, 0x0c1a3e, 0x16264e],
                    (_, true, _, _) => [0x74819c, 0x46567b, 0x2a3b63, 0x374870],
                    _ => [0xa3adc0, 0x7684a2, 0x5a6b8f, 0x6a7a9b],
                };
                (if sheet { 10 } else { 6 }, 0x10182c, colors)
            }
            Self::PickerSelection { classic: false } => {
                return if dy == 0 { [178, 178, 178, 255] } else { [0; 4] };
            }
            Self::PickerSelection { classic: true } => {
                // Premultiplied alpha.
                return match (dy, t < 0.5) {
                    (0, _) => [70, 78, 110, 160],
                    (_, true) => [50, 57, 82, 70],
                    (_, false) => [38, 45, 72, 80],
                };
            }
        };
        if radius > 0 {
            let d = (radius - dx).max(0).pow(2) + (radius - dy).max(0).pow(2);
            if d > radius * (radius + 1) { return [0; 4]; }
            if d > (radius - 1) * radius { return blend(border, border, 0.0); }
        }
        if t < 0.5 {
            blend(colors[0], colors[1], 2.0 * t)
        } else {
            blend(colors[2], colors[3], 2.0 * t - 1.0)
        }
    }
}

fn status_symbol(
    x: i32, y: i32, w: i32, dark: bool, wifi: Option<i32>, battery: i32,
) -> Option<[u8; 4]> {
    let ink = if dark { [255; 4] } else { [45, 54, 62, 255] };
    if let Some(center) = wifi {
        let dx = (x - center).abs();
        let dy = 16 - y;
        if dx <= dy && matches!(dx * dx + dy * dy, 0..=5 | 25..=45 | 81..=119) {
            return Some(if dark { ink } else { [36, 100, 172, 255] });
        }
    }
    let right = w - 1 - x;
    if (5..=25).contains(&right) && (4..=15).contains(&y) {
        if (24 - 17 * battery / 100..=23).contains(&right) && (6..=13).contains(&y) {
            let (a, b) = if battery <= 20 { (0xff9999, 0xcd1010) } else { (0xc9fcab, 0x4cb719) };
            return Some(blend(a, b, (y - 6) as f32 / 7.0));
        }
        if right == 5 || right == 25 || y == 4 || y == 15 { return Some(ink); }
    }
    if (3..5).contains(&right) && (8..12).contains(&y) { return Some(ink); }
    None
}

/// What a table cell shows at its right, and what `+[UIButton
/// buttonWithType:]` draws.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Symbol {
    Chevron { selected: bool },
    Checkmark { selected: bool },
    /// A white chevron in a blue button.
    Disclosure,
    Info { dark: bool },
    Add,
}

type Point = (f32, f32);

fn distance_to_lines(point: Point, lines: &[(Point, Point)]) -> f32 {
    let distance = |&((x1, y1), (x2, y2)): &(Point, Point)| {
        let (dx, dy) = (x2 - x1, y2 - y1);
        let (px, py) = (point.0 - x1, point.1 - y1);
        let length = dx * dx + dy * dy;
        let t = if length == 0.0 {
            0.0
        } else {
            ((px * dx + py * dy) / length).clamp(0.0, 1.0)
        };
        (px - t * dx).hypot(py - t * dy)
    };
    lines.iter().map(distance).fold(f32::INFINITY, f32::min)
}

impl Symbol {
    /// In points.
    fn size(self, classic: bool) -> (u32, u32) {
        match self {
            Self::Chevron { .. } if classic => (10, 13),
            Self::Chevron { .. } => (8, 13),
            Self::Checkmark { .. } => (14, 14),
            Self::Disclosure | Self::Add if classic => (29, 29),
            Self::Info { .. } if classic => (18, 19),
            _ => (22, 22),
        }
    }

    /// Straight alpha. `x` and `y` are in points.
    fn color(self, classic: bool, x: f32, y: f32) -> (u32, f32) {
        let cover = |distance: f32, width: f32| (width / 2.0 - distance + 0.5).clamp(0.0, 1.0);
        let (w, h) = self.size(classic);
        let middle = (w as f32 / 2.0, h as f32 / 2.0);
        let from_middle = (x - middle.0).hypot(y - middle.1);
        let tint = 0x007aff;
        match self {
            Self::Chevron { selected } => {
                let (right, width, color) = if classic {
                    (7.5, 3.0, 0x808080)
                } else {
                    (7.0, 2.0, 0xc7c7cc)
                };
                let lines = [
                    ((right - 5.0, 1.5), (right, 6.5)),
                    ((right, 6.5), (right - 5.0, 11.5)),
                ];
                let color = if selected && classic { 0xffffff } else { color };
                (color, cover(distance_to_lines((x, y), &lines), width))
            }
            Self::Checkmark { selected } => {
                let lines = [((1.5, 7.5), (5.0, 11.5)), ((5.0, 11.5), (12.5, 2.0))];
                let (color, width) = match (classic, selected) {
                    (true, true) => (0xffffff, 2.5),
                    (true, false) => (0x385487, 2.5),
                    (false, _) => (tint, 2.0),
                };
                (color, cover(distance_to_lines((x, y), &lines), width))
            }
            Self::Info { dark } if classic => {
                // The dot, then the slanted letter with its two serifs.
                let (cx, cy) = (x - middle.0, y - middle.1);
                let dot = cover((cx - 1.6).hypot(cy + 4.7), 3.4);
                let stem = [((0.6, -1.9), (-0.9, 5.4))];
                let serifs = [((-2.2, -1.6), (0.6, -2.2)), ((-0.9, 5.4), (1.9, 4.4))];
                let letter = cover(distance_to_lines((cx, cy), &stem), 2.8)
                    .max(cover(distance_to_lines((cx, cy), &serifs), 1.2))
                    .max(dot);
                let disc = cover(from_middle, 17.5) * (1.0 - letter);
                (if dark { 0x3c3c3c } else { 0xffffff }, disc * 0.87)
            }
            Self::Disclosure | Self::Add if classic => {
                let green = self == Self::Add;
                let t = (y / h as f32).clamp(0.0, 1.0);
                let rgb = |[r, g, b, _]: [u8; 4]| u32::from_be_bytes([0, r, g, b]);
                let fill = match (green, t < 0.5) {
                    (false, true) => blend(0x8fb8f2, 0x4a86e8, 2.0 * t),
                    (false, false) => blend(0x1f66dd, 0x3c8bf0, 2.0 * t - 1.0),
                    (true, true) => blend(0x9ce08a, 0x52b83c, 2.0 * t),
                    (true, false) => blend(0x2f9a1c, 0x4fc038, 2.0 * t - 1.0),
                };
                let (cx, cy) = (x - middle.0, y - middle.1);
                let lines = if green {
                    [((-5.0, 0.0), (5.0, 0.0)), ((0.0, -5.0), (0.0, 5.0))]
                } else {
                    [((-1.5, -4.5), (3.0, 0.0)), ((3.0, 0.0), (-1.5, 4.5))]
                };
                let sign = cover(distance_to_lines((cx, cy), &lines), 3.0);
                let ring = cover((from_middle - 11.0).abs(), 2.0);
                let white = sign.max(ring);
                let [r, g, b, _] = blend(rgb(fill), 0xffffff, white);
                (rgb([r, g, b, 255]), cover(from_middle, 24.0))
            }
            Self::Info { .. } | Self::Disclosure => {
                let (cx, cy) = (x - middle.0, y - middle.1);
                let ring = cover((from_middle - 10.0).abs(), 1.0);
                let dot = cover(cx.hypot(cy + 5.0), 2.4);
                let stem = cover(distance_to_lines((cx, cy), &[((0.0, -1.8), (0.0, 5.0))]), 1.4);
                (tint, ring.max(dot).max(stem))
            }
            Self::Add => {
                let (cx, cy) = (x - middle.0, y - middle.1);
                let ring = cover((from_middle - 10.0).abs(), 1.0);
                let lines = [((-5.0, 0.0), (5.0, 0.0)), ((0.0, -5.0), (0.0, 5.0))];
                (tint, ring.max(cover(distance_to_lines((cx, cy), &lines), 1.2)))
            }
        }
    }
}

/// An autoreleased `UIImage*`, drawn for the scale of the screen.
pub(super) fn symbol(env: &mut Environment, symbol: Symbol) -> id {
    let classic = enabled(env);
    let screen: id = msg_class![env; UIScreen mainScreen];
    let scale: f32 = msg![env; screen scale];
    let (w, h) = symbol.size(classic);
    let (w, h) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let at = |position: u32| (position as f32 + 0.5) / scale;
            let (color, alpha) = symbol.color(classic, at(x), at(y));
            let [_, r, g, b] = color.to_be_bytes();
            pixels.extend_from_slice(&translucent([r, g, b, 255], alpha));
        }
    }
    let cg = cg_image::from_image(env, Image::from_pixels(w, h, pixels));
    let image: id = msg_class![env; UIImage imageWithCGImage:cg scale:scale orientation:0i32];
    cg_image::CGImageRelease(env, cg);
    image
}

/// The striped `+[UIColor groupTableViewBackgroundColor]`, autoreleased.
pub(super) fn stripes(env: &mut Environment) -> id {
    let pixels = (0..7)
        .flat_map(|x| match x {
            0..=3 => [197, 204, 212, 255],
            4 => [197, 204, 210, 255],
            _ => [203, 210, 216, 255],
        })
        .collect();
    let cg = cg_image::from_image(env, Image::from_pixels(7, 1, pixels));
    let image: id = msg_class![env; UIImage imageWithCGImage:cg];
    cg_image::CGImageRelease(env, cg);
    msg_class![env; UIColor colorWithPatternImage:image]
}

/// Returns a `CGImage` that the caller owns, or null.
fn render(env: &mut Environment, size: CGSize, surface: Surface) -> cg_image::CGImageRef {
    let w = size.width.round() as i32;
    let h = size.height.round() as i32;
    if !(1..=2048).contains(&w) || !(1..=1024).contains(&h) { return nil; }
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            pixels.extend_from_slice(&surface.pixel(x, y, w, h));
        }
    }
    let image = Image::from_pixels(w as u32, h as u32, pixels);
    cg_image::from_image(env, image)
}

/// An autoreleased `UIImage*`, or nil.
pub(super) fn image(env: &mut Environment, size: CGSize, surface: Surface) -> id {
    let cg = render(env, size, surface);
    if cg == nil { return nil; }
    let image: id = msg_class![env; UIImage imageWithCGImage:cg];
    cg_image::CGImageRelease(env, cg);
    image
}

/// Paint behind the view's subviews. The layer owns the resulting CGImage.
pub(super) fn paint(env: &mut Environment, view: id, surface: Surface) {
    let bounds: CGRect = msg![env; view bounds];
    let cg = render(env, bounds.size, surface);
    if cg == nil { return; }
    let layer: id = msg![env; view layer];
    () = msg![env; layer setContents:cg];
    cg_image::CGImageRelease(env, cg);
}

pub(super) fn shadow(env: &mut Environment, label: id, light: bool) {
    let color: id = if light {
        msg_class![env; UIColor whiteColor]
    } else {
        msg_class![env; UIColor colorWithWhite:0.0f32 alpha:0.5f32]
    };
    let offset = CGSize { width: 0.0, height: if light { 1.0 } else { -1.0 } };
    () = msg![env; label setShadowColor:color];
    () = msg![env; label setShadowOffset:offset];
}


pub(super) fn refresh_clock(env: &mut Environment) {
    let state = &env.framework_state.uikit.ui_view.ui_window;
    if state.status.is_some() && state.status_minute != current_minute(env) {
        let window = super::ui_view::ui_window::key_or_visible_window(env);
        update_status(env, window);
    }
}

pub(super) fn status_height(env: &mut Environment, window: id) -> f32 {
    let Some(bar) = env.framework_state.uikit.ui_view.ui_window.status else {
        return 0.0;
    };
    let layer: id = msg![env; bar layer];
    let parent: id = msg![env; layer superlayer];
    let target: id = msg![env; window layer];
    if parent != target { return 0.0; }
    // In a landscape interface it can be along a side of an upright window.
    let frame: CGRect = msg![env; bar frame];
    if frame.size.width < frame.size.height { 0.0 } else { frame.size.height }
}

/// The length, center and angle of the status bar. It follows the orientation
/// of the interface, also in a window that stays upright while the app turns
/// its own views.
/// <https://developer.apple.com/documentation/uikit/uiapplication/statusbarorientation>
fn status_placement(window: CGSize, interface: UIInterfaceOrientation) -> (f32, CGPoint, f32) {
    use std::f32::consts::{FRAC_PI_2, PI};
    let CGSize { width, height } = window;
    let half = STATUS_HEIGHT / 2.0;
    let (length, x, y, angle) = match interface {
        UIInterfaceOrientationLandscapeRight if width < height => {
            (height, width - half, height / 2.0, FRAC_PI_2)
        }
        UIInterfaceOrientationLandscapeLeft if width < height => {
            (height, half, height / 2.0, -FRAC_PI_2)
        }
        UIInterfaceOrientationPortraitUpsideDown if width < height => {
            (width, width / 2.0, height - half, PI)
        }
        _ => (width, width / 2.0, half, 0.0),
    };
    (length, CGPoint { x, y }, angle)
}

/// UIStatusBar is independent of the app's controller hierarchy. Keep one
/// non-interactive overlay on the active window, above presented controllers.
pub(super) fn update_status(env: &mut Environment, window: id) {
    use crate::frameworks::foundation::ns_string::from_rust_string;
    use crate::objc::release;
    if !enabled(env) || window == nil { return; }
    let hidden: bool = msg![env; window isHidden];
    if hidden && status_height(env, window) == 0.0 { return; }
    let state = &mut env.framework_state.uikit.ui_view.ui_window;
    let old = state.status.take();
    if let Some(view) = old {
        let layer: id = msg![env; view layer];
        () = msg![env; layer removeFromSuperlayer];
        release(env, view);
    }
    if hidden || env.framework_state.uikit.ui_application.status_bar_hidden { return; }
    let bounds: CGRect = msg![env; window bounds];
    if bounds.size.width < 240.0 || bounds.size.height < 240.0 { return; }
    let app: id = msg_class![env; UIApplication sharedApplication];
    let style: i32 = msg![env; app statusBarStyle];
    let dark = style != 0;
    let interface = super::ui_orientation::current(env);
    let (width, center, angle) = status_placement(bounds.size, interface);
    let rect = |x, width| CGRect {
        origin: CGPoint { x, y: 0.0 },
        size: CGSize { width, height: STATUS_HEIGHT },
    };
    let bar: id = msg_class![env; UIView alloc];
    let bar: id = msg![env; bar initWithFrame:(rect(0.0, width))];
    () = msg![env; bar setUserInteractionEnabled:false];
    () = msg![env; bar setCenter:center];
    () = msg![env; bar setTransform:(CGAffineTransform::make_rotation(angle))];

    let minutes = current_minute(env);
    env.framework_state.uikit.ui_view.ui_window.status_minute = minutes;
    let clock = format!("{:02}:{:02}", minutes / 60, minutes % 60);
    let russian = env.options.preferred_languages.as_ref()
        .and_then(|list| list.first()).is_some_and(|lang| lang.starts_with("ru"));
    let carrier = if env.options.device_family.is_some_and(|d| d.is_ipad()) {
        "iPad"
    } else if env.options.device_family.is_some_and(|d| d.is_ipod_touch()) {
        "iPod"
    } else if russian { "Нет SIM-карты" } else { "No SIM" };
    let ink: id = if dark {
        msg_class![env; UIColor whiteColor]
    } else {
        msg_class![env; UIColor blackColor]
    };
    let clear: id = msg_class![env; UIColor clearColor];
    let font: id = msg_class![env; UIFont boldSystemFontOfSize:13.0f32];
    let mut wifi = None;
    for (text, frame, alignment) in [
        (carrier, rect(4.0, width * 0.5 - 40.0), 0i32),
        (clock.as_str(), rect(width * 0.5 - 32.0, 64.0), 1i32),
    ] {
        let label: id = msg_class![env; UILabel alloc];
        let label: id = msg![env; label initWithFrame:frame];
        let value = from_rust_string(env, text.to_owned());
        () = msg![env; label setText:value];
        release(env, value);
        () = msg![env; label setTextAlignment:alignment];
        () = msg![env; label setTextColor:ink];
        () = msg![env; label setFont:font];
        () = msg![env; label setBackgroundColor:clear];
        if alignment == 0 && (env.options.network_access
            || crate::frameworks::store_kit::emulation_enabled()) {
            let size: CGSize = msg![env; label sizeThatFits:(frame.size)];
            wifi = Some(size.width.round() as i32 + 17);
        }
        shadow(env, label, !dark);
        () = msg![env; bar addSubview:label];
        release(env, label);
    }
    env.framework_state.uikit.ui_view.ui_window.status = Some(bar);
    let battery = crate::window::cached_battery_status()
        .map(|(level, _)| level).filter(|level| (0..=100).contains(level)).unwrap_or(100);
    paint(env, bar, Surface::Status { dark, wifi, battery });
    // Keep the system bar out of the application's subviews and hit tests.
    let parent: id = msg![env; window layer];
    let layer: id = msg![env; bar layer];
    () = msg![env; parent addSublayer:layer];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bar_follows_the_interface_in_an_upright_window() {
        let upright = CGSize {
            width: 320.0,
            height: 480.0,
        };
        let (length, center, angle) =
            status_placement(upright, UIInterfaceOrientationLandscapeRight);
        assert_eq!((length, center.x, center.y), (480.0, 310.0, 240.0));
        assert!(angle > 1.0);
        // A window that turned with the interface has it along its top.
        let turned = CGSize {
            width: 480.0,
            height: 320.0,
        };
        let (length, center, angle) =
            status_placement(turned, UIInterfaceOrientationLandscapeRight);
        assert_eq!((length, center.x, center.y), (480.0, 240.0, 10.0));
        assert_eq!(angle, 0.0);
    }

    #[test]
    fn symbols_are_inside_their_image() {
        let symbols = [
            Symbol::Chevron { selected: false },
            Symbol::Checkmark { selected: true },
            Symbol::Disclosure,
            Symbol::Info { dark: false },
            Symbol::Add,
        ];
        for symbol in symbols {
            for classic in [false, true] {
                let (w, h) = symbol.size(classic);
                let alpha = |x: u32, y: u32| {
                    let at = |position| position as f32 + 0.5;
                    symbol.color(classic, at(x), at(y)).1
                };
                let pixels = (0..w).flat_map(|x| (0..h).map(move |y| (x, y)));
                assert!(pixels.clone().any(|(x, y)| alpha(x, y) > 0.8));
                assert!(alpha(0, 0) < 0.5 && alpha(w - 1, h - 1) < 0.5);
            }
        }
    }
}
