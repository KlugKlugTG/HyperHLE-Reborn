/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIActivityIndicatorView`.
//!
//! Resources:
//! - <https://developer.apple.com/documentation/uikit/uiactivityindicatorview>

use crate::frameworks::core_animation::ca_layer::kCAGravityCenter;
use crate::frameworks::core_graphics::{cg_image, CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::{ns_string, NSInteger};
use crate::image::Image;
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_super, nil, objc_classes, release, ClassExports,
    NSZonePtr,
};
use crate::Environment;
use std::time::{Duration, Instant};

type UIActivityIndicatorViewStyle = NSInteger;
const UIActivityIndicatorViewStyleWhiteLarge: UIActivityIndicatorViewStyle = 0;
const UIActivityIndicatorViewStyleWhite: UIActivityIndicatorViewStyle = 1;
const UIActivityIndicatorViewStyleGray: UIActivityIndicatorViewStyle = 2;

/// The wheel has this many spokes and turns once a second.
const SPOKES: u32 = 12;
const STEP: Duration = Duration::from_millis(1000 / SPOKES as u64);
/// Resolution of the wheel image, in pixels per point.
const IMAGE_SCALE: u32 = 2;

#[derive(Default)]
pub struct State {
    /// Animating indicators. Weak: they are removed in `dealloc`.
    animating: Vec<id>,
    next_step: Option<Instant>,
    phase: u32,
}
impl State {
    fn get(env: &mut Environment) -> &mut Self {
        &mut env.framework_state.uikit.ui_activity_indicator_view
    }
}

/// Side length of the wheel, in points.
fn wheel_size(style: UIActivityIndicatorViewStyle) -> u32 {
    if style == UIActivityIndicatorViewStyleWhiteLarge {
        37
    } else {
        20
    }
}

/// Draw the wheel with the spoke number `phase` being the brightest one.
fn draw_wheel(style: UIActivityIndicatorViewStyle, phase: u32) -> Image {
    let size = wheel_size(style);
    let side = size * IMAGE_SCALE;
    let center = size as f32 / 2.0;
    let (inner, outer, half_width) = if style == UIActivityIndicatorViewStyleWhiteLarge {
        (9.5, 16.5, 1.5)
    } else {
        (5.0, 8.5, 1.0)
    };
    let brightness = if style == UIActivityIndicatorViewStyleGray {
        0.5
    } else {
        1.0
    };
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for index in 0..side * side {
        let to_points = |pixel: u32| (pixel as f32 + 0.5) / IMAGE_SCALE as f32 - center;
        let (x, y) = (to_points(index % side), to_points(index / side));
        let mut alpha: f32 = 0.0;
        for spoke in 0..SPOKES {
            // Spoke 0 points up, the others follow clockwise.
            let angle = spoke as f32 * std::f32::consts::TAU / SPOKES as f32;
            let (dx, dy) = (angle.sin(), -angle.cos());
            let along = (x * dx + y * dy).clamp(inner, outer);
            let distance = (x - along * dx).hypot(y - along * dy);
            let coverage = ((half_width - distance) * IMAGE_SCALE as f32 + 0.5).clamp(0.0, 1.0);
            let age = (phase + SPOKES - spoke) % SPOKES;
            let strength = (1.0 - age as f32 / (SPOKES - 2) as f32).max(0.25);
            alpha = alpha.max(coverage * strength);
        }
        let color = (alpha * brightness * 255.0).round() as u8;
        pixels.extend_from_slice(&[color, color, color, (alpha * 255.0).round() as u8]);
    }
    Image::from_pixels(side, side, pixels)
}

fn show_phase(env: &mut Environment, view: id, phase: u32) {
    let style = env
        .objc
        .borrow::<UIActivityIndicatorViewHostObject>(view)
        .style;
    let image = cg_image::from_image(env, draw_wheel(style, phase % SPOKES));
    let layer: id = msg![env; view layer];
    let gravity = ns_string::get_static_str(env, kCAGravityCenter);
    () = msg![env; layer setContentsGravity:gravity];
    () = msg![env; layer setContentsScale:(IMAGE_SCALE as CGFloat)];
    () = msg![env; layer setContents:image];
    release(env, image);
}

/// Turn the wheels of all animating indicators, if it is time to.
///
/// Returns the time of the next turn, if any.
pub(super) fn animate(env: &mut Environment) -> Option<Instant> {
    let now = Instant::now();
    let state = State::get(env);
    if state.animating.is_empty() {
        state.next_step = None;
        return None;
    }
    if let Some(next_step) = state.next_step.filter(|&next_step| next_step > now) {
        return Some(next_step);
    }
    state.next_step = Some(now + STEP);
    state.phase = (state.phase + 1) % SPOKES;
    let phase = state.phase;
    for view in state.animating.clone() {
        let window: id = msg![env; view window];
        if window != nil {
            show_phase(env, view, phase);
        }
    }
    State::get(env).next_step
}

#[derive(Default)]
pub struct UIActivityIndicatorViewHostObject {
    superclass: super::ui_view::UIViewHostObject,
    animating: bool,
    hides_when_stopped: bool,
    style: UIActivityIndicatorViewStyle,
}
impl_HostObject_with_superclass!(UIActivityIndicatorViewHostObject);

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIActivityIndicatorView: UIView

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(UIActivityIndicatorViewHostObject {
        superclass: Default::default(),
        animating: false,
        hides_when_stopped: true,
        style: UIActivityIndicatorViewStyleWhite,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithFrame:(CGRect)frame {
    let this: id = msg_super![env; this initWithFrame:frame];
    () = msg![env; this setHidden:true];
    this
}

- (id)initWithActivityIndicatorStyle:(UIActivityIndicatorViewStyle)style {
    let size = wheel_size(style) as CGFloat;
    let frame = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize { width: size, height: size },
    };
    let this: id = msg![env; this initWithFrame:frame];
    () = msg![env; this setActivityIndicatorViewStyle:style];
    this
}

// NSCoding implementation
- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder:coder];

    let key = ns_string::get_static_str(env, "UIActivityIndicatorViewStyle");
    if msg![env; coder containsValueForKey:key] {
        let style: NSInteger = msg![env; coder decodeIntegerForKey:key];
        () = msg![env; this setActivityIndicatorViewStyle:style];
    }
    let key = ns_string::get_static_str(env, "UIHidesWhenStopped");
    let hides: bool = msg![env; coder containsValueForKey:key]
        && msg![env; coder decodeBoolForKey:key];
    () = msg![env; this setHidesWhenStopped:hides];
    let key = ns_string::get_static_str(env, "UIAnimating");
    if msg![env; coder containsValueForKey:key] && msg![env; coder decodeBoolForKey:key] {
        () = msg![env; this startAnimating];
    } else if !hides {
        show_phase(env, this, 0);
    }
    this
}

- (())dealloc {
    State::get(env).animating.retain(|&view| view != this);
    msg_super![env; this dealloc]
}

- (CGSize)sizeThatFits:(CGSize)_size {
    let style = env.objc.borrow::<UIActivityIndicatorViewHostObject>(this).style;
    let size = wheel_size(style) as CGFloat;
    CGSize { width: size, height: size }
}

- (())setActivityIndicatorViewStyle:(UIActivityIndicatorViewStyle)style {
    env.objc.borrow_mut::<UIActivityIndicatorViewHostObject>(this).style = style;
    let hidden: bool = msg![env; this isHidden];
    if !hidden {
        let phase = State::get(env).phase;
        show_phase(env, this, phase);
    }
}
- (UIActivityIndicatorViewStyle)activityIndicatorViewStyle {
    env.objc.borrow::<UIActivityIndicatorViewHostObject>(this).style
}

- (())startAnimating {
    env.objc.borrow_mut::<UIActivityIndicatorViewHostObject>(this).animating = true;
    let state = State::get(env);
    if !state.animating.contains(&this) {
        state.animating.push(this);
    }
    let phase = state.phase;
    show_phase(env, this, phase);
    () = msg![env; this setHidden:false];
}

- (())stopAnimating {
    let host = env.objc.borrow_mut::<UIActivityIndicatorViewHostObject>(this);
    host.animating = false;
    let hides = host.hides_when_stopped;
    State::get(env).animating.retain(|&view| view != this);
    if hides {
        () = msg![env; this setHidden:true];
    }
}

- (bool)isAnimating {
    env.objc.borrow::<UIActivityIndicatorViewHostObject>(this).animating
}

- (())setHidesWhenStopped:(bool)hides {
    env.objc.borrow_mut::<UIActivityIndicatorViewHostObject>(this).hides_when_stopped = hides;
    let animating: bool = msg![env; this isAnimating];
    if !animating {
        if !hides {
            let phase = State::get(env).phase;
            show_phase(env, this, phase);
        }
        () = msg![env; this setHidden:hides];
    }
}

- (bool)hidesWhenStopped {
    env.objc.borrow::<UIActivityIndicatorViewHostObject>(this).hides_when_stopped
}

@end

};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brightest_spoke_moves_clockwise() {
        for style in [
            UIActivityIndicatorViewStyleWhiteLarge,
            UIActivityIndicatorViewStyleWhite,
        ] {
            let side = wheel_size(style) * IMAGE_SCALE;
            let alpha = |phase: u32, dx: f32, dy: f32| {
                let image = draw_wheel(style, phase);
                // A point in the middle of a spoke
                let radius = side as f32 * 0.35;
                let at = |d: f32| (side as f32 / 2.0 + d * radius) as usize;
                image.pixels()[(at(dy) * side as usize + at(dx)) * 4 + 3]
            };
            let (up, right) = ((0.0, -1.0), (1.0, 0.0));
            assert!(alpha(0, up.0, up.1) > 200);
            assert!(alpha(0, right.0, right.1) < 100);
            assert!(alpha(3, right.0, right.1) > 200);
            assert!(alpha(3, up.0, up.1) < alpha(1, up.0, up.1));
            // The hub is clear
            assert_eq!(alpha(0, 0.0, 0.0), 0);
        }
    }
}
