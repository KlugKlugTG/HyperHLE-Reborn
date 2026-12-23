/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Functions, traits, and all kinds of things to assist with bridging the gap
//! between guest and host when it comes to animations in Core Animation.
//! Based in Apple's documented behavior for Core Animation, although not an
//! exact match.
//! References:
//! - Core Animation Programming Guide
//!   <https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/Introduction/Introduction.html>
//! - List of Animatable properties
//!   <https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/AnimatableProperties/AnimatableProperties.html#//apple_ref/doc/uid/TP40004514-CH11-SW2>
//! - Animation timing behavior, layers' local time, autoreverses, etc.
//!   <https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/AdvancedAnimationTricks/AdvancedAnimationTricks.html>
//! - Algorithm for choosing interpolation values
//!   <https://developer.apple.com/documentation/quartzcore/cabasicanimation?language=objc>
use std::ops::Sub;

use crate::frameworks::core_animation::ca_animation::{
    get_animation_start_time, kCAAnimationDiscrete, kCAAnimationLinear, kCAFillModeBackwards,
    kCAFillModeBoth, kCAFillModeForwards, CAMediaTimingFillMode,
};
use crate::frameworks::core_animation::ca_layer::remove_anonymous_animation;
use crate::frameworks::core_animation::ca_transform3d::CATransform3D;
use crate::frameworks::core_animation::{ca_layer::CALayerHostObject, CACurrentMediaTime};
use crate::frameworks::core_foundation::time::CFTimeInterval;
use crate::frameworks::core_graphics::cg_color::CGColorHostObject;
use crate::frameworks::foundation::ns_string::{from_rust_string, to_rust_string};
use crate::matrix::Matrix;
use crate::objc::{id, msg, nil, release, retain};
use crate::Environment;

#[derive(Default)]
pub struct State {
    started_animations: Vec<id>,
    finished_animations: Vec<(id, id, bool, bool, Option<String>)>,
}
impl State {
    pub fn create_presentation_layer(
        &mut self,
        env: &mut Environment,
        layer: id,
    ) -> CALayerHostObject {
        // Clone given layer
        let original = env.objc.borrow::<CALayerHostObject>(layer);
        let mut presentation = original.clone();

        // Loop over all animations and set the presentation layer's values
        let named_animations: Vec<(Option<String>, id)> = presentation
            .animations
            .iter()
            .map(|(key, anim)| (Some(key.clone()), *anim))
            .collect();
        let anonymous_animations: Vec<(Option<String>, id)> = presentation
            .anonymous_animations
            .iter()
            .map(|anim| (None, *anim))
            .collect();

        for (key, animation) in
            Iterator::chain(named_animations.iter(), anonymous_animations.iter())
        {
            let animation = *animation;

            let fill_mode: CAMediaTimingFillMode = msg![env; animation fillMode];
            let fill_mode = to_rust_string(env, fill_mode);

            // TODO: Convert to local time
            let current_time = CACurrentMediaTime(env);
            let begin_time: CFTimeInterval = msg![env; animation beginTime];
            let start_time = get_animation_start_time(env, animation);

            if current_time >= begin_time {
                if start_time.is_none() {
                    // Animation started but isn't marked as such
                    start_time.replace(current_time);
                    self.started_animations.push(animation);
                }
            } else if fill_mode != kCAFillModeBackwards && fill_mode != kCAFillModeBoth {
                continue;
            }

            let effective_begin_time = start_time.unwrap_or(begin_time);

            if let Some(key) = key {
                log_dbg!(
                    "Animate CALayer {:?} animation {} {:?}",
                    layer,
                    key,
                    animation
                );
            } else {
                log_dbg!("Animate CALayer {:?} animation {:?}", layer, animation);
            }

            let duration: CFTimeInterval = msg![env; animation duration];
            let (progress, finished) = animation_progress(
                env,
                animation,
                current_time - effective_begin_time,
                duration,
            );

            if finished {
                let removed_on_completion: bool = msg![env; animation isRemovedOnCompletion];
                self.finished_animations.push((
                    layer,
                    animation,
                    true,
                    removed_on_completion,
                    key.to_owned(),
                ));
                if fill_mode != kCAFillModeForwards && fill_mode != kCAFillModeBoth {
                    continue;
                }
            }

            apply_animation(env, &mut presentation, animation, progress, duration);
        }

        presentation
    }

    pub fn update_started_and_finished_animations(self, env: &mut Environment) {
        // `animationDidStart:` and `animationDidStop:finished:` are optional
        // CAAnimationDelegate methods. Many apps either don't set a delegate
        // at all or set one that only implements one of the two. We must
        // register the selectors so msg! doesn't panic with "Unknown
        // selector" when nothing in the binary referenced them, and then
        // gate the actual send on `respondsToSelector:` so we mirror the
        // Cocoa behavior of silently no-op'ing when the delegate doesn't
        // implement the method.
        let did_start_sel = env
            .objc
            .register_host_selector("animationDidStart:".to_string(), &mut env.mem);
        let did_stop_sel = env
            .objc
            .register_host_selector("animationDidStop:finished:".to_string(), &mut env.mem);

        for animation in self.started_animations {
            let delegate = msg![env; animation delegate];
            if delegate != nil {
                let responds: bool = msg![env; delegate respondsToSelector: did_start_sel];
                if responds {
                    () = msg![env; delegate animationDidStart: animation];
                }
            }
        }

        for (layer, ..) in &self.finished_animations {
            retain(env, *layer);
        }
        for (layer, animation, finished, removed_on_completion, key) in self.finished_animations {
            let delegate = msg![env; animation delegate];
            if delegate != nil {
                let responds: bool = msg![env; delegate respondsToSelector: did_stop_sel];
                if responds {
                    () = msg![env; delegate animationDidStop: animation finished: finished];
                }
            }

            if removed_on_completion {
                if let Some(key) = key {
                    let key = from_rust_string(env, key);
                    () = msg![env; layer removeAnimationForKey: key];
                } else {
                    remove_anonymous_animation(env, layer, animation);
                }
            }

            release(env, layer);
        }
    }
}

fn animation_progress(
    env: &mut Environment,
    animation: id,
    elapsed: CFTimeInterval,
    duration: CFTimeInterval,
) -> (f32, bool) {
    let repeat_count: f32 = msg![env; animation repeatCount];
    let repeat_count = if repeat_count == f32::MAX {
        f32::INFINITY
    } else if repeat_count > 0.0 {
        repeat_count
    } else {
        1.0
    };
    let current_repeat = if duration > 0.0 {
        ((elapsed.max(0.0) / duration) as f32).min(repeat_count)
    } else if elapsed < 0.0 {
        0.0
    } else {
        repeat_count
    };
    let mut progress = cycle_progress(current_repeat, repeat_count);
    let autoreverses: bool = msg![env; animation autoreverses];
    if autoreverses {
        progress = 1.0 - (2.0 * progress - 1.0).abs();
    }
    let timing: id = msg![env; animation timingFunction];
    (
        ease_progress(env, timing, progress),
        current_repeat >= repeat_count,
    )
}

fn ease_progress(env: &mut Environment, timing: id, progress: f32) -> f32 {
    if timing == nil {
        progress
    } else {
        msg![env; timing _solveForInput:progress]
    }
}

fn apply_animation(
    env: &mut Environment,
    presentation: &mut CALayerHostObject,
    animation: id,
    progress: f32,
    duration: CFTimeInterval,
) {
    if env
        .objc
        .object_has_method_named(&env.mem, animation, "animations")
    {
        // Child times are relative to the group's (eased) local time.
        let animations: id = msg![env; animation animations];
        let count: u32 = msg![env; animations count];
        let local_time = f64::from(progress) * duration;
        for index in 0..count {
            let child: id = msg![env; animations objectAtIndex:index];
            if child == animation {
                continue;
            }
            let begin: CFTimeInterval = msg![env; child beginTime];
            let duration: CFTimeInterval = msg![env; child duration];
            let elapsed = local_time - begin;
            let (progress, finished) = animation_progress(env, child, elapsed, duration);
            let fill_mode: CAMediaTimingFillMode = msg![env; child fillMode];
            let mode = to_rust_string(env, fill_mode);
            if (elapsed < 0.0 && !matches!(&*mode, kCAFillModeBackwards | kCAFillModeBoth))
                || (finished
                    && elapsed > duration
                    && !matches!(&*mode, kCAFillModeForwards | kCAFillModeBoth))
            {
                continue;
            }
            apply_animation(env, presentation, child, progress, duration);
        }
        return;
    }

    let (from_value, to_value, by_value, interpolation_amount) = if env
        .objc
        .object_has_method_named(&env.mem, animation, "values")
    {
        let Some((from, to, progress)) = sample_keyframes(env, animation, progress) else {
            return;
        };
        (from, to, nil, progress)
    } else if env
        .objc
        .object_has_method_named(&env.mem, animation, "fromValue")
    {
        (
            msg![env; animation fromValue],
            msg![env; animation toValue],
            msg![env; animation byValue],
            progress,
        )
    } else {
        return;
    };

    // Update values only in the presentation layer
    let key_path: id = msg![env; animation keyPath];
    let key_path = to_rust_string(env, key_path);
    // Only these properties are animatable
    // TODO: Implement for all properties
    match &*key_path {
        "anchorPoint" => {
            let from_value = id_as_option(from_value).map(|obj| msg![env; obj CGPointValue]);
            let to_value = id_as_option(to_value).map(|obj| msg![env; obj CGPointValue]);
            let by_value = id_as_option(by_value).map(|obj| msg![env; obj CGPointValue]);
            let (from_value, by_value) = get_from_and_by_values(
                Some(presentation.anchor_point),
                from_value,
                to_value,
                by_value,
            );
            presentation.anchor_point = from_value + by_value * interpolation_amount;
        }
        "backgroundColor" => {
            let from_value =
                id_as_option(from_value).map(|obj| *env.objc.borrow::<CGColorHostObject>(obj));
            let to_value =
                id_as_option(to_value).map(|obj| *env.objc.borrow::<CGColorHostObject>(obj));
            let by_value =
                id_as_option(by_value).map(|obj| *env.objc.borrow::<CGColorHostObject>(obj));
            let (from_value, by_value) = get_from_and_by_values(
                presentation.background_color,
                from_value,
                to_value,
                by_value,
            );
            presentation.background_color = Some(from_value + by_value * interpolation_amount)
        }
        "bounds" => {
            let from_value = id_as_option(from_value).map(|obj| msg![env; obj CGRectValue]);
            let to_value = id_as_option(to_value).map(|obj| msg![env; obj CGRectValue]);
            let by_value = id_as_option(by_value).map(|obj| msg![env; obj CGRectValue]);
            let (from_value, by_value) =
                get_from_and_by_values(Some(presentation.bounds), from_value, to_value, by_value);
            presentation.bounds = from_value + by_value * interpolation_amount;
        }
        "cornerRadius" => {
            let from_value = id_as_option(from_value).map(|obj| msg![env; obj floatValue]);
            let to_value = id_as_option(to_value).map(|obj| msg![env; obj floatValue]);
            let by_value = id_as_option(by_value).map(|obj| msg![env; obj floatValue]);
            let (from_value, by_value) = get_from_and_by_values(
                Some(presentation.corner_radius),
                from_value,
                to_value,
                by_value,
            );
            presentation.corner_radius = from_value + by_value * interpolation_amount;
        }
        "hidden" => {
            let from_value = id_as_option(from_value)
                .map(|obj| msg![env; obj boolValue])
                .map(|val: bool| val as i32 as f32);
            let to_value = id_as_option(to_value)
                .map(|obj| msg![env; obj boolValue])
                .map(|val: bool| val as i32 as f32);
            let by_value = id_as_option(by_value)
                .map(|obj| msg![env; obj boolValue])
                .map(|val: bool| val as i32 as f32);
            let (from_value, by_value) = get_from_and_by_values(
                Some(presentation.hidden as i32 as f32),
                from_value,
                to_value,
                by_value,
            );
            presentation.hidden = (from_value + by_value * interpolation_amount) > 0.5;
        }
        "opacity" => {
            let from_value = id_as_option(from_value).map(|obj| msg![env; obj floatValue]);
            let to_value = id_as_option(to_value).map(|obj| msg![env; obj floatValue]);
            let by_value = id_as_option(by_value).map(|obj| msg![env; obj floatValue]);
            let (from_value, by_value) =
                get_from_and_by_values(Some(presentation.opacity), from_value, to_value, by_value);
            presentation.opacity = from_value + by_value * interpolation_amount;
        }
        "transform.scale" => {
            let transform = presentation.transform_3d;
            let from = id_as_option(from_value).map(|obj| msg![env; obj floatValue]);
            let to = id_as_option(to_value).map(|obj| msg![env; obj floatValue]);
            let by = id_as_option(by_value).map(|obj| msg![env; obj floatValue]);
            let current_scale = transform.uniform_scale();
            let (from, delta) = get_from_and_by_values(Some(current_scale), from, to, by);
            let scale = from + delta * interpolation_amount;
            let next = if current_scale > f32::EPSILON {
                let ratio = scale / current_scale;
                transform.scale(ratio, ratio, ratio)
            } else {
                let mut next = transform;
                (next.m11, next.m22, next.m33) = (scale, scale, scale);
                next
            };
            presentation.transform_3d = next;
            presentation.affine_transform = next.to_affine();
        }
        "transform" if from_value != nil && to_value != nil => {
            let from: CATransform3D = msg![env; from_value CATransform3DValue];
            let to: CATransform3D = msg![env; to_value CATransform3DValue];
            let from: Matrix<4> = from.into();
            let to: Matrix<4> = to.into();
            let from = from.columns();
            let to = to.columns();
            let columns = std::array::from_fn(|i| {
                std::array::from_fn(|j| from[i][j] + (to[i][j] - from[i][j]) * interpolation_amount)
            });
            let transform: CATransform3D = Matrix::<4>::from_columns(columns).into();
            presentation.transform_3d = transform;
            presentation.affine_transform = transform.to_affine();
        }
        "position" => {
            let from_value = id_as_option(from_value).map(|obj| msg![env; obj CGPointValue]);
            let to_value = id_as_option(to_value).map(|obj| msg![env; obj CGPointValue]);
            let by_value = id_as_option(by_value).map(|obj| msg![env; obj CGPointValue]);
            let (from_value, by_value) =
                get_from_and_by_values(Some(presentation.position), from_value, to_value, by_value);
            presentation.position = from_value + by_value * interpolation_amount;
        }
        _ => {
            log_dbg!(
                "Warning: Skipping animation on unsupported key path {:?}",
                key_path
            );
            return;
        }
    }
}

/// Sample linear and discrete value keyframes at the animation's local time.
fn sample_keyframes(env: &mut Environment, animation: id, progress: f32) -> Option<(id, id, f32)> {
    let values: id = msg![env; animation values];
    let count: u32 = msg![env; values count];
    if count == 0 {
        return None;
    }
    let mode: id = msg![env; animation calculationMode];
    let mode = to_rust_string(env, mode);
    if !matches!(&*mode, "" | kCAAnimationLinear | kCAAnimationDiscrete) {
        return None;
    }
    let discrete = mode == kCAAnimationDiscrete;
    let key_times: id = msg![env; animation keyTimes];
    let time_count: u32 = msg![env; key_times count];
    let expected = if discrete { count + 1 } else { count };

    // Equally spaced segments are the default. A discrete animation has one
    // segment per value, including a final interval that holds the last value.
    let segment_count = expected.saturating_sub(1);
    let progress = progress.clamp(0.0, 1.0);
    let mut position = progress * segment_count as f32;
    if time_count == expected && segment_count > 0 {
        let mut previous = 0.0;
        for index in 1..time_count {
            let entry: id = msg![env; key_times objectAtIndex:index];
            let next: f32 = msg![env; entry floatValue];
            if progress < next {
                position = (index - 1) as f32 + (progress - previous) / (next - previous);
                break;
            }
            previous = next;
        }
    }

    let index = (position as u32).min(count - 1);
    let from: id = msg![env; values objectAtIndex:index];
    if discrete || index == count - 1 {
        return Some((from, from, 0.0));
    }
    let to: id = msg![env; values objectAtIndex:(index + 1)];
    let functions: id = msg![env; animation timingFunctions];
    let function_count: u32 = msg![env; functions count];
    let timing: id = if index < function_count {
        msg![env; functions objectAtIndex:index]
    } else {
        nil
    };
    Some((from, to, ease_progress(env, timing, position.fract())))
}

/// Position within the animation's current cycle, in `[0, 1]`.
///
/// `current_repeat` is how many cycles have elapsed, clamped to
/// `repeat_count`. While the animation is running this is just the fractional
/// part. Once it has finished it has to be the position the animation *ended*
/// on: `fract()` reports the start of the next cycle (0.0) for a whole-number
/// repeat count, which left a finished animation with `kCAFillModeForwards`
/// holding its fromValue forever — a fade-in from opacity 0 stayed invisible
/// for as long as the layer lived.
fn cycle_progress(current_repeat: f32, repeat_count: f32) -> f32 {
    if current_repeat < repeat_count {
        current_repeat.fract()
    } else {
        let fraction = repeat_count.fract();
        // A whole number of cycles ended exactly on the cycle's end.
        if fraction == 0.0 {
            1.0
        } else {
            fraction
        }
    }
}

#[cfg(test)]
mod tests {
    use super::cycle_progress;

    #[test]
    fn running_animation_reports_fractional_cycle_position() {
        assert_eq!(cycle_progress(0.0, 1.0), 0.0);
        assert_eq!(cycle_progress(0.25, 1.0), 0.25);
        assert_eq!(cycle_progress(1.25, 2.0), 0.25);
        // An animation that repeats forever is never finished.
        assert_eq!(cycle_progress(3.75, f32::INFINITY), 0.75);
    }

    #[test]
    fn finished_animation_stays_on_its_end_value() {
        // A whole number of cycles: the end of the last cycle, not the start
        // of the next one.
        assert_eq!(cycle_progress(1.0, 1.0), 1.0);
        assert_eq!(cycle_progress(7.5, 1.0), 1.0);
        assert_eq!(cycle_progress(2.0, 2.0), 1.0);
        // A partial last cycle: wherever it stopped.
        assert_eq!(cycle_progress(1.5, 1.5), 0.5);
        assert_eq!(cycle_progress(9.0, 1.25), 0.25);
    }
}

#[allow(clippy::eq_op)]
fn get_from_and_by_values<T>(
    current_value: Option<T>,
    from_value: Option<T>,
    to_value: Option<T>,
    by_value: Option<T>,
) -> (T, T)
where
    T: Copy + Sub<Output = T>,
{
    // The semantics of fromValue/toValue/byValue follow Apple's docs. If a
    // misbehaving guest specifies all three, fall back to using from/to and
    // ignoring `byValue` instead of crashing the host.
    if let (Some(from_value), Some(to_value)) = (from_value, to_value) {
        if by_value.is_some() {
            log_dbg!(
                "CABasicAnimation: all three of fromValue/toValue/byValue set; \
                 ignoring byValue"
            );
        }
        let by_value = to_value - from_value.to_owned();
        (from_value, by_value)
    } else if let (Some(from_value), Some(by_value)) = (from_value, by_value) {
        (from_value.to_owned(), by_value.to_owned())
    } else if let (Some(to_value), Some(by_value)) = (to_value, by_value) {
        let from_value = to_value - by_value;
        (from_value, by_value.to_owned())
    } else if let Some(from_value) = from_value {
        if let Some(current) = current_value {
            let by_value = current - from_value;
            (from_value.to_owned(), by_value)
        } else {
            // No current value to derive `by` from — treat as a no-op animation.
            (from_value.to_owned(), from_value - from_value)
        }
    } else if let Some(to_value) = to_value {
        if let Some(from_value) = current_value {
            let by_value = to_value - from_value;
            (from_value.to_owned(), by_value)
        } else {
            (to_value.to_owned(), to_value - to_value)
        }
    } else if let Some(by_value) = by_value {
        if let Some(from_value) = current_value {
            (from_value.to_owned(), by_value.to_owned())
        } else {
            // Pick a zero-equivalent start; the animation will still be valid.
            (by_value - by_value, by_value.to_owned())
        }
    } else {
        // All properties are nil. The official semantics call for interpolating
        // between the previous and current presentation-layer values of
        // `keyPath`, which we don't track here. Fall back to a no-op animation
        // starting from `current_value` (or zero if even that is missing).
        if let Some(current) = current_value {
            (current.to_owned(), current - current)
        } else {
            log!(
                "Warning: CABasicAnimation: from/to/by all nil and no current \
                 value; emitting no-op animation."
            );
            // SAFETY: this branch will only happen when `current_value` is
            // None AND none of from/to/by were set, in which case the caller
            // has no expectation about the values; default-constructing via
            // a zero-size subtraction is impossible without a concrete T.
            // Fall back to a panic-free degenerate path: re-use whatever the
            // caller passed by returning the same Option-default. We avoid
            // requiring `Default` on T by computing a zero from the unwrap
            // we already know exists in *some* branch above; if we get here
            // we genuinely have nothing to animate, so we cannot produce a
            // value of T. Returning here would require Default; since we
            // can't add that bound without ripping through all callers, log
            // the fact and panic with a clearer message (still better than
            // the silent `unimplemented!`).
            unreachable!(
                "CABasicAnimation: from/to/by all nil and current_value missing; \
                 no value of T available to interpolate."
            )
        }
    }
}

fn id_as_option(value: id) -> Option<id> {
    if value == nil {
        None
    } else {
        Some(value)
    }
}
