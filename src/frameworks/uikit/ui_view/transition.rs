/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Transitions of a `UIView` whose content is replaced: flips and cross-fades.
//!
//! The picture of the old content is taken before the app changes the view,
//! and is shown on top of the new content until the view has turned half way,
//! or while it fades away.
//!
//! Page curls aren't implemented: the new content appears at once.
//!
//! References:
//! - [UIViewAnimationTransition](https://developer.apple.com/documentation/uikit/uiview/animationtransition)
//! - [UIViewAnimationOptions](https://developer.apple.com/documentation/uikit/uiview/animationoptions)

use crate::frameworks::core_animation::ca_transform3d::{CATransform3D, CATransform3DIdentity};
use crate::frameworks::core_animation::CACurrentMediaTime;
use crate::frameworks::core_graphics::cg_image::CGImageRef;
use crate::frameworks::core_graphics::{CGRect, CGSize};
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::frameworks::uikit::ui_graphics::{
    UIGraphicsBeginImageContextWithOptions, UIGraphicsEndImageContext, UIGraphicsGetCurrentContext,
    UIGraphicsGetImageFromCurrentImageContext,
};
use crate::objc::{id, msg, msg_class, nil, release, retain, Class};
use crate::Environment;
use std::f32::consts::{FRAC_PI_2, PI};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    /// Around the vertical axis. The named side comes to the front.
    FlipFromLeft,
    FlipFromRight,
    /// Around the horizontal axis.
    FlipFromTop,
    FlipFromBottom,
    CrossDissolve,
}

impl Kind {
    /// `UIViewAnimationTransition`
    pub(super) fn from_transition(transition: i32) -> Option<Self> {
        match transition {
            1 => Some(Self::FlipFromLeft),
            2 => Some(Self::FlipFromRight),
            _ => None,
        }
    }

    /// `UIViewAnimationOptions`
    pub(super) fn from_options(options: u32) -> Option<Self> {
        match (options >> 20) & 7 {
            1 => Some(Self::FlipFromLeft),
            2 => Some(Self::FlipFromRight),
            5 => Some(Self::CrossDissolve),
            6 => Some(Self::FlipFromTop),
            7 => Some(Self::FlipFromBottom),
            _ => None,
        }
    }
}

/// A transition between its start and the commit of its animation block.
/// [commit] or [cancel] releases the objects.
pub(super) struct Transition {
    view: id,
    /// `UIImage*`
    old_content: id,
    kind: Kind,
}

/// Distance of the viewer from the screen in points. Measured in a screenshot
/// of a flip in Bike or Die on an iPod touch, where the nearer edge of a
/// 191 point wide view has its normal size, and the other one 85% of it.
const VIEWER_DISTANCE: f32 = 550.0;

/// The view after turning by `angle`. It moves away while it turns, so that no
/// part of it comes closer than the screen.
fn flip_transform(size: CGSize, kind: Kind, angle: f32) -> CATransform3D {
    // A positive angle brings the left or upper side to the front.
    let (extent, angle, x, y) = match kind {
        Kind::FlipFromLeft => (size.width, angle, 0.0, 1.0),
        Kind::FlipFromRight => (size.width, -angle, 0.0, 1.0),
        Kind::FlipFromTop => (size.height, -angle, 1.0, 0.0),
        Kind::FlipFromBottom => (size.height, angle, 1.0, 0.0),
        Kind::CrossDissolve => return CATransform3DIdentity,
    };
    let depth = extent / 2.0 * angle.sin().abs();
    let mut perspective = CATransform3DIdentity;
    perspective.m34 = -1.0 / VIEWER_DISTANCE;
    CATransform3D::make_rotation(angle, x, y, 0.0)
        .concat(CATransform3D::make_translation(0.0, 0.0, -depth))
        .concat(perspective)
}

/// Keeps a picture of the view, whose content the app is about to replace.
pub(super) fn begin(env: &mut Environment, view: id, kind: Option<Kind>) -> Option<Transition> {
    let kind = kind?;
    if view == nil || !env.framework_state.uikit.ui_view.animations_enabled {
        return None;
    }
    let window: id = msg![env; view window];
    let bounds: CGRect = msg![env; view bounds];
    let CGSize { width, height } = bounds.size;
    if window == nil || !(1.0..=2048.0).contains(&width) || !(1.0..=2048.0).contains(&height) {
        return None;
    }
    let layer: id = msg![env; view layer];
    if contains_opengl(env, layer) {
        // There is no picture of that.
        return None;
    }
    let screen: id = msg_class![env; UIScreen mainScreen];
    let scale: f32 = msg![env; screen scale];
    UIGraphicsBeginImageContextWithOptions(env, bounds.size, false, scale);
    let context = UIGraphicsGetCurrentContext(env);
    () = msg![env; layer renderInContext:context];
    let old_content = UIGraphicsGetImageFromCurrentImageContext(env);
    UIGraphicsEndImageContext(env);
    if old_content == nil {
        return None;
    }
    retain(env, view);
    retain(env, old_content);
    Some(Transition {
        view,
        old_content,
        kind,
    })
}

fn contains_opengl(env: &mut Environment, layer: id) -> bool {
    let class: Class = msg_class![env; CAEAGLLayer class];
    if msg![env; layer isKindOfClass:class] {
        return true;
    }
    let sublayers: id = msg![env; layer sublayers];
    let count: u32 = msg![env; sublayers count];
    (0..count).any(|i| {
        let sublayer: id = msg![env; sublayers objectAtIndex:i];
        contains_opengl(env, sublayer)
    })
}

pub(super) fn cancel(env: &mut Environment, transition: Transition) {
    release(env, transition.view);
    release(env, transition.old_content);
}

/// Starts the animation, after the app has changed the view.
pub(super) fn commit(env: &mut Environment, transition: Transition, duration: f64, delay: f64) {
    if duration > 0.0 {
        animate(env, &transition, duration, delay);
    }
    cancel(env, transition);
}

fn animate(env: &mut Environment, transition: &Transition, duration: f64, delay: f64) {
    let &Transition {
        view,
        old_content,
        kind,
    } = transition;
    let layer: id = msg![env; view layer];
    let bounds: CGRect = msg![env; layer bounds];

    let old_layer: id = msg_class![env; CALayer layer];
    let contents: CGImageRef = msg![env; old_content CGImage];
    () = msg_class![env; CATransaction begin];
    () = msg_class![env; CATransaction setDisableActions:true];
    () = msg![env; old_layer setFrame:bounds];
    () = msg![env; old_layer setContents:contents];
    // The values of the layers are those after the animation.
    () = msg![env; old_layer setOpacity:0f32];
    () = msg![env; layer addSublayer:old_layer];
    () = msg_class![env; CATransaction commit];
    let remove = env
        .objc
        .register_host_selector("removeFromSuperlayer".to_string(), &mut env.mem);
    let end = delay + duration;
    () = msg![env; old_layer performSelector:remove withObject:nil afterDelay:end];

    let old_opacity = if kind == Kind::CrossDissolve {
        keyframes(env, "opacity", "linear", &[1.0, 0.0], number)
    } else {
        // The new content is on the back.
        keyframes(env, "opacity", "discrete", &[1.0, 0.0], number)
    };
    start(env, old_layer, old_opacity, duration, delay);
    if kind == Kind::CrossDissolve {
        return;
    }

    // These are enough to look like a rotation with linear interpolation.
    const STEPS: usize = 32;
    let own: CATransform3D = msg![env; layer transform];
    let mut transforms = Vec::with_capacity(STEPS);
    for step in 0..STEPS {
        let (index, last) = (step as f32, (STEPS - 1) as f32);
        let angle = PI * index / last;
        let angle = if angle < FRAC_PI_2 { angle } else { angle - PI };
        transforms.push(flip_transform(bounds.size, kind, angle).concat(own));
    }
    let animation = keyframes(
        env,
        "transform",
        "discrete",
        &transforms,
        |env, &transform| msg_class![env; NSValue valueWithCATransform3D:transform],
    );
    start(env, layer, animation, duration, delay);
}

fn number(env: &mut Environment, &value: &f32) -> id {
    msg_class![env; NSNumber numberWithFloat:value]
}

fn keyframes<T>(
    env: &mut Environment,
    key_path: &'static str,
    mode: &'static str,
    values: &[T],
    to_object: impl Fn(&mut Environment, &T) -> id,
) -> id {
    let objects: id = msg_class![env; NSMutableArray array];
    for value in values {
        let object = to_object(env, value);
        () = msg![env; objects addObject:object];
    }
    let key_path = get_static_str(env, key_path);
    let mode = get_static_str(env, mode);
    let animation: id = msg_class![env; CAKeyframeAnimation animationWithKeyPath:key_path];
    () = msg![env; animation setCalculationMode:mode];
    () = msg![env; animation setValues:objects];
    animation
}

fn start(env: &mut Environment, layer: id, animation: id, duration: f64, delay: f64) {
    let ease = get_static_str(env, "easeInEaseOut");
    let ease: id = msg_class![env; CAMediaTimingFunction functionWithName:ease];
    () = msg![env; animation setTimingFunction:ease];
    () = msg![env; animation setDuration:duration];
    if delay > 0.0 {
        let begin = CACurrentMediaTime(env) + delay;
        let fill = get_static_str(env, "backwards");
        () = msg![env; animation setBeginTime:begin];
        () = msg![env; animation setFillMode:fill];
    }
    () = msg![env; layer addAnimation:animation forKey:nil];
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matrix::Matrix;

    fn project(transform: CATransform3D, x: f32, y: f32) -> (f32, f32) {
        let matrix: Matrix<4> = transform.into();
        let [x, y, _, w] = matrix.transform([x, y, 0.0, 1.0]);
        (x / w, y / w)
    }

    #[test]
    fn flip_has_the_perspective_of_a_real_device() {
        // Corners of the picture in the screenshot, around its centre.
        let size = CGSize {
            width: 191.0,
            height: 191.0,
        };
        let angle = 29.5f32.to_radians();
        let transform = flip_transform(size, Kind::FlipFromLeft, angle);
        let (left, top) = project(transform, -95.5, -95.5);
        assert!((left + 83.0).abs() < 1.0 && (top + 95.0).abs() < 1.0);
        let (right, top) = project(transform, 95.5, -95.5);
        assert!((right - 71.0).abs() < 1.0 && (top + 81.5).abs() < 1.0);
    }

    #[test]
    fn the_named_side_comes_to_the_front() {
        let size = CGSize {
            width: 100.0,
            height: 100.0,
        };
        let scale = |kind, x: f32, y: f32| {
            let (px, py) = project(flip_transform(size, kind, 1.0), x, y);
            px.abs().max(py.abs())
        };
        // The corners of the nearer side are further from the centre.
        assert!(scale(Kind::FlipFromLeft, -50.0, 50.0) > scale(Kind::FlipFromLeft, 50.0, 50.0));
        assert!(scale(Kind::FlipFromRight, 50.0, 50.0) > scale(Kind::FlipFromRight, -50.0, 50.0));
        assert!(scale(Kind::FlipFromTop, 50.0, -50.0) > scale(Kind::FlipFromTop, 50.0, 50.0));
        assert!(scale(Kind::FlipFromBottom, 50.0, 50.0) > scale(Kind::FlipFromBottom, 50.0, -50.0));
    }

    #[test]
    fn options_name_the_transition() {
        assert_eq!(Kind::from_options(0), None);
        assert_eq!(Kind::from_options(1 << 20), Some(Kind::FlipFromLeft));
        // Curl up, with other options.
        assert_eq!(Kind::from_options((3 << 20) | 7), None);
        assert_eq!(Kind::from_options(5 << 20), Some(Kind::CrossDissolve));
    }
}
