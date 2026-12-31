/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! `UIScrollView`.

pub mod ui_text_view;

use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::NSInteger;
use crate::frameworks::uikit::ui_geometry::UIEdgeInsets;
use crate::frameworks::uikit::ui_nib::{set_archived_properties, Archived};
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes, ClassExports,
    NSZonePtr, SEL,
};

type UIScrollViewIndicatorStyle = NSInteger;
type UIScrollViewKeyboardDismissMode = NSInteger;

// UIScrollViewKeyboardDismissMode values
const UIScrollViewKeyboardDismissModeNone: NSInteger = 0;
const UIScrollViewKeyboardDismissModeOnDrag: NSInteger = 1;
const UIScrollViewKeyboardDismissModeInteractive: NSInteger = 2;

pub struct UIScrollViewHostObject {
    superclass: super::UIViewHostObject,
    /// UIScrollViewDelegate — weak reference
    delegate: id,
    scroll_enabled: bool,
    content_offset: CGPoint,
    content_size: CGSize,
    content_inset: UIEdgeInsets,
    shows_horizontal_scroll_indicator: bool,
    shows_vertical_scroll_indicator: bool,
    always_bounce_vertical: bool,
    always_bounce_horizontal: bool,
    bounces: bool,
    /// `UIScrollView.bouncesZoom` (default: true).
    bounces_zoom: bool,
    /// `UIScrollView.delaysContentTouches` (default: true).
    delays_content_touches: bool,
    paging_enabled: bool,
    directional_lock_enabled: bool,
    minimum_zoom_scale: CGFloat,
    maximum_zoom_scale: CGFloat,
    zoom_scale: CGFloat,
    keyboard_dismiss_mode: UIScrollViewKeyboardDismissMode,
    deceleration_rate: CGFloat,
    scrolls_to_top: bool,             // (с прошлого фикса)
    can_cancel_content_touches: bool, // <-- ДОБАВЛЕНО
    /// `UIScrollViewIndicatorStyle` — specifies the look of the scroll
    /// indicators. Per Apple's UIScrollView reference:
    /// https://developer.apple.com/documentation/uikit/uiscrollview/1619615-indicatorstyle
    indicator_style: UIScrollViewIndicatorStyle,
    indicators: [id; 2],
    indicator_timer: id,
}
impl_HostObject_with_superclass!(UIScrollViewHostObject);

impl Default for UIScrollViewHostObject {
    fn default() -> Self {
        UIScrollViewHostObject {
            superclass: Default::default(),
            delegate: nil,
            scroll_enabled: true,
            content_offset: CGPoint { x: 0.0, y: 0.0 },
            content_size: CGSize {
                width: 0.0,
                height: 0.0,
            },
            content_inset: UIEdgeInsets::default(),
            shows_horizontal_scroll_indicator: true,
            shows_vertical_scroll_indicator: true,
            always_bounce_vertical: false,
            always_bounce_horizontal: false,
            bounces: true,
            bounces_zoom: true,
            delays_content_touches: true,
            paging_enabled: false,
            directional_lock_enabled: false,
            minimum_zoom_scale: 1.0,
            maximum_zoom_scale: 1.0,
            zoom_scale: 1.0,
            keyboard_dismiss_mode: UIScrollViewKeyboardDismissModeNone,
            deceleration_rate: crate::frameworks::uikit::SCROLL_VIEW_DECELERATION_RATE_NORMAL,
            scrolls_to_top: true,
            can_cancel_content_touches: true, // <-- ДОБАВЛЕНО
            indicator_style: 0,               // UIScrollViewIndicatorStyleDefault
            indicators: [nil; 2],
            indicator_timer: nil,
        }
    }
}

// https://developer.apple.com/documentation/uikit/uiscrollview/flashscrollindicators()
fn update_indicators(env: &mut crate::Environment, view: id, visible: bool) {
    let bounds: CGRect = msg![env; view bounds];
    let content: CGSize = msg![env; view contentSize];
    let host = env.objc.borrow::<UIScrollViewHostObject>(view);
    let enabled = [host.shows_horizontal_scroll_indicator, host.shows_vertical_scroll_indicator];
    let white = host.indicator_style == 2;
    let layers = host.indicators;
    let parent: id = msg![env; view layer];
    for (axis, layer) in layers.into_iter().enumerate() {
        let (length, total, offset) = if axis == 0 {
            (bounds.size.width, content.width, bounds.origin.x)
        } else {
            (bounds.size.height, content.height, bounds.origin.y)
        };
        if !visible || !enabled[axis] || total <= length || length <= 12.0 {
            if layer != nil {
                () = msg![env; layer removeFromSuperlayer];
                env.objc.borrow_mut::<UIScrollViewHostObject>(view).indicators[axis] = nil;
            }
            continue;
        }
        let layer = if layer == nil {
            let child: id = msg_class![env; CALayer layer];
            let gray = if white { 1.0f32 } else { 0.0f32 };
            let color: id = msg_class![env; UIColor colorWithWhite:gray alpha:0.55f32];
            let cg: id = msg![env; color CGColor];
            () = msg![env; child setBackgroundColor:cg];
            () = msg![env; child setCornerRadius:2.0f32];
            () = msg![env; parent addSublayer:child];
            env.objc.borrow_mut::<UIScrollViewHostObject>(view).indicators[axis] = child;
            child
        } else { layer };
        let track = length - 6.0;
        let size = (track * length / total).max(6.0);
        let progress = (offset / (total - length)).clamp(0.0, 1.0);
        let start = 3.0 + progress * (track - size);
        let mut frame = bounds;
        if axis == 0 {
            frame.origin.x += start;
            frame.origin.y += bounds.size.height - 6.0;
            frame.size = CGSize { width: size, height: 4.0 };
        } else {
            frame.origin.x += bounds.size.width - 6.0;
            frame.origin.y += start;
            frame.size = CGSize { width: 4.0, height: size };
        }
        () = msg![env; layer setFrame:frame];
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIScrollView: UIView

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UIScrollViewHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithCoder:(id)coder {
    let this: id = msg_super![env; this initWithCoder:coder];
    set_archived_properties(env, this, coder, &[
        ("UIContentSize", "setContentSize:", Archived::Size),
        ("UIContentInset", "setContentInset:", Archived::Insets),
        ("UIScrollDisabled", "setScrollEnabled:", Archived::InvertedBool),
        ("UIPagingEnabled", "setPagingEnabled:", Archived::Bool),
        ("UIBounceEnabled", "setBounces:", Archived::Bool),
        ("UIBouncesZoom", "setBouncesZoom:", Archived::Bool),
        ("UIAlwaysBounceVertical", "setAlwaysBounceVertical:", Archived::Bool),
        ("UIAlwaysBounceHorizontal", "setAlwaysBounceHorizontal:", Archived::Bool),
        ("UIDirectionalLockEnabled", "setDirectionalLockEnabled:", Archived::Bool),
        ("UIShowsHorizontalScrollIndicator", "setShowsHorizontalScrollIndicator:", Archived::Bool),
        ("UIShowsVerticalScrollIndicator", "setShowsVerticalScrollIndicator:", Archived::Bool),
        ("UIIndicatorStyle", "setIndicatorStyle:", Archived::Integer),
        ("UIMinimumZoomScale", "setMinimumZoomScale:", Archived::Float),
        ("UIMaximumZoomScale", "setMaximumZoomScale:", Archived::Float),
        ("UIDelaysContentTouches", "setDelaysContentTouches:", Archived::Bool),
        ("UICanCancelContentTouches", "setCanCancelContentTouches:", Archived::Bool),
        ("UIScrollsToTop", "setScrollsToTop:", Archived::Bool),
    ]);
    this
}

// MARK: - Delegate

- (id)delegate {
    env.objc.borrow::<UIScrollViewHostObject>(this).delegate
}
- (())setDelegate:(id)delegate {
    // Weak reference — no retain.
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).delegate = delegate;
}

// MARK: - Content offset

- (CGPoint)contentOffset {
    env.objc.borrow::<UIScrollViewHostObject>(this).content_offset
}
- (())setContentOffset:(CGPoint)offset {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).content_offset = offset;

    let mut bounds: CGRect = msg![env; this bounds];
    bounds.origin = offset;
    () = msg![env; this setBounds:bounds];
    () = msg![env; this setNeedsDisplay];
}
- (())setContentOffset:(CGPoint)offset animated:(bool)_animated {
    msg![env; this setContentOffset:offset]
}

// MARK: - Content size & inset

- (CGSize)contentSize {
    env.objc.borrow::<UIScrollViewHostObject>(this).content_size
}
- (())setContentSize:(CGSize)size {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).content_size = size;
}

// UIEdgeInsets passed as four floats (top, left, bottom, right) on the stack.
// We store them individually to avoid needing a SafeRead impl here.

- (UIEdgeInsets)contentInset {
    env.objc.borrow::<UIScrollViewHostObject>(this).content_inset
}
- (())setContentInset:(UIEdgeInsets)inset {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).content_inset = inset;
}
- (CGFloat)contentInsetTop {
    env.objc.borrow::<UIScrollViewHostObject>(this).content_inset.top
}
- (())setContentInset:(CGFloat)top left:(CGFloat)left bottom:(CGFloat)bottom right:(CGFloat)right {
    let host = env.objc.borrow_mut::<UIScrollViewHostObject>(this);
    host.content_inset = UIEdgeInsets { top, left, bottom, right };
}

// MARK: - Scroll enable / bounces

- (bool)scrollEnabled {
    env.objc.borrow::<UIScrollViewHostObject>(this).scroll_enabled
}
// UIKit's property getter is `-isScrollEnabled`; `-scrollEnabled` is the
// older spelling. Apps use both, so answer both from the same flag.
- (bool)isScrollEnabled {
    env.objc.borrow::<UIScrollViewHostObject>(this).scroll_enabled
}
- (())setScrollEnabled:(bool)enabled {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).scroll_enabled = enabled;
}

// MARK: - Touch handling properties

- (bool)canCancelContentTouches {
    env.objc.borrow::<UIScrollViewHostObject>(this).can_cancel_content_touches
}

- (())setCanCancelContentTouches:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).can_cancel_content_touches = value;
}

// MARK: - Scroll to top

- (bool)scrollsToTop {
    env.objc.borrow::<UIScrollViewHostObject>(this).scrolls_to_top
}

- (())setScrollsToTop:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).scrolls_to_top = value;
}

- (bool)bounces {
    env.objc.borrow::<UIScrollViewHostObject>(this).bounces
}
- (())setBounces:(bool)bounces {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).bounces = bounces;
}

- (bool)bouncesZoom {
    env.objc.borrow::<UIScrollViewHostObject>(this).bounces_zoom
}
- (())setBouncesZoom:(bool)bounces {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).bounces_zoom = bounces;
}

- (bool)alwaysBounceVertical {
    env.objc.borrow::<UIScrollViewHostObject>(this).always_bounce_vertical
}
- (())setAlwaysBounceVertical:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).always_bounce_vertical = value;
}

- (bool)alwaysBounceHorizontal {
    env.objc.borrow::<UIScrollViewHostObject>(this).always_bounce_horizontal
}
- (())setAlwaysBounceHorizontal:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).always_bounce_horizontal = value;
}

- (bool)delaysContentTouches {
    env.objc.borrow::<UIScrollViewHostObject>(this).delays_content_touches
}
- (())setDelaysContentTouches:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).delays_content_touches = value;
}

// MARK: - Scroll indicators

- (bool)showsHorizontalScrollIndicator {
    env.objc.borrow::<UIScrollViewHostObject>(this).shows_horizontal_scroll_indicator
}
- (())setShowsHorizontalScrollIndicator:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).shows_horizontal_scroll_indicator = value;
}

- (bool)showsVerticalScrollIndicator {
    env.objc.borrow::<UIScrollViewHostObject>(this).shows_vertical_scroll_indicator
}
- (())setShowsVerticalScrollIndicator:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).shows_vertical_scroll_indicator = value;
}

- (UIScrollViewIndicatorStyle)indicatorStyle {
    env.objc.borrow::<UIScrollViewHostObject>(this).indicator_style
}
- (())setIndicatorStyle:(UIScrollViewIndicatorStyle)style {
    // Apple defines:
    // - UIScrollViewIndicatorStyleDefault (0)
    // - UIScrollViewIndicatorStyleBlack (1)
    // - UIScrollViewIndicatorStyleWhite (2)
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).indicator_style = style;
}

- (())flashScrollIndicators {
    update_indicators(env, this, true);
    let sel = env.objc.register_host_selector("touchHLEHideIndicators:".to_string(), &mut env.mem);
    let timer: id = msg_class![env; NSTimer scheduledTimerWithTimeInterval:0.6
        target:this selector:sel userInfo:nil repeats:false];
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).indicator_timer = timer;
}
- (())touchHLEHideIndicators:(id)timer {
    let host = env.objc.borrow_mut::<UIScrollViewHostObject>(this);
    if host.indicator_timer == timer {
        host.indicator_timer = nil;
        update_indicators(env, this, false);
    }
}

// https://developer.apple.com/documentation/uikit/uiscrollview/decelerationrate-swift.property
- (CGFloat)decelerationRate {
    env.objc.borrow::<UIScrollViewHostObject>(this).deceleration_rate
}
- (())setDecelerationRate:(CGFloat)rate {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).deceleration_rate = rate;
}

// MARK: - Paging & locking

- (bool)isPagingEnabled {
    env.objc.borrow::<UIScrollViewHostObject>(this).paging_enabled
}
- (())setPagingEnabled:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).paging_enabled = value;
}

- (bool)isDirectionalLockEnabled {
    env.objc.borrow::<UIScrollViewHostObject>(this).directional_lock_enabled
}
- (())setDirectionalLockEnabled:(bool)value {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).directional_lock_enabled = value;
}

// MARK: - Zooming

- (CGFloat)minimumZoomScale {
    env.objc.borrow::<UIScrollViewHostObject>(this).minimum_zoom_scale
}
- (())setMinimumZoomScale:(CGFloat)scale {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).minimum_zoom_scale = scale;
}

- (CGFloat)maximumZoomScale {
    env.objc.borrow::<UIScrollViewHostObject>(this).maximum_zoom_scale
}
- (())setMaximumZoomScale:(CGFloat)scale {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).maximum_zoom_scale = scale;
}

- (CGFloat)zoomScale {
    env.objc.borrow::<UIScrollViewHostObject>(this).zoom_scale
}
- (())setZoomScale:(CGFloat)scale {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).zoom_scale = scale;
}
- (())setZoomScale:(CGFloat)scale animated:(bool)_animated {
    msg![env; this setZoomScale:scale]
}
- (())zoomToRect:(CGRect)_rect animated:(bool)_animated {
    log!("TODO: UIScrollView zoomToRect:animated:");
}

// MARK: - Keyboard dismiss

- (UIScrollViewKeyboardDismissMode)keyboardDismissMode {
    env.objc.borrow::<UIScrollViewHostObject>(this).keyboard_dismiss_mode
}
- (())setKeyboardDismissMode:(UIScrollViewKeyboardDismissMode)mode {
    env.objc.borrow_mut::<UIScrollViewHostObject>(this).keyboard_dismiss_mode = mode;
}

// MARK: - Scrolling to visible area

- (())scrollRectToVisible:(CGRect)rect animated:(bool)_animated {
    let offset: CGPoint = msg![env; this contentOffset];
    let bounds: CGRect  = msg![env; this bounds];

    let mut new_x = offset.x;
    let mut new_y = offset.y;

    // Bring rect into view horizontally.
    if rect.origin.x < offset.x {
        new_x = rect.origin.x;
    } else if rect.origin.x + rect.size.width > offset.x + bounds.size.width {
        new_x = rect.origin.x + rect.size.width - bounds.size.width;
    }

    // Bring rect into view vertically.
    if rect.origin.y < offset.y {
        new_y = rect.origin.y;
    } else if rect.origin.y + rect.size.height > offset.y + bounds.size.height {
        new_y = rect.origin.y + rect.size.height - bounds.size.height;
    }

    let new_offset = CGPoint { x: new_x, y: new_y };
    if new_offset.x != offset.x || new_offset.y != offset.y {
        msg![env; this setContentOffset:new_offset]
    }
}

// MARK: - State queries

- (bool)isDecelerating {
    false
}
- (bool)isDragging {
    false
}
- (bool)isTracking {
    false
}
- (bool)isZooming {
    false
}
- (bool)isZoomBouncing {
    false
}

// MARK: - Touch handling

- (())touchesMoved:(id)touches withEvent:(id)_event {
    let scroll_enabled: bool = msg![env; this scrollEnabled];
    if !scroll_enabled {
        return;
    }

    let touch_arr: id = msg![env; touches allObjects];
    let touch: id     = msg![env; touch_arr objectAtIndex:0u32];
    let bounds: CGRect = msg![env; this bounds];

    let prev_location: CGPoint = msg![env; touch previousLocationInView:this];
    let new_location:  CGPoint = msg![env; touch locationInView:this];

    let delta_x = new_location.x - prev_location.x;
    let delta_y = new_location.y - prev_location.y;

    let offset:       CGPoint = msg![env; this contentOffset];
    let content_size: CGSize  = msg![env; this contentSize];

    let mut new_offset = CGPoint {
        x: offset.x - delta_x,
        y: offset.y - delta_y,
    };

    new_offset.y = new_offset.y
        .min(content_size.height - bounds.size.height)
        .max(0.0);

    new_offset.x = new_offset.x
        .min(content_size.width - bounds.size.width)
        .max(0.0);

    log_dbg!("UIScrollView content offset: old {:?}, new {:?}", offset, new_offset);

    if new_offset != offset {
        () = msg![env; this setContentOffset:new_offset];
        env.objc.borrow_mut::<UIScrollViewHostObject>(this).indicator_timer = nil;
        update_indicators(env, this, true);

        let delegate: id = msg![env; this delegate];
        if delegate != nil {
            let sel: SEL = env.objc.register_host_selector(
                "scrollViewDidScroll:".to_string(),
                &mut env.mem,
            );

            let responds: bool = msg![env; delegate respondsToSelector:sel];
            if responds {
                () = msg![env; delegate scrollViewDidScroll:this];
            }
        }
    }
}

- (())touchesEnded:(id)_touches withEvent:(id)_event {
    if env.objc.borrow::<UIScrollViewHostObject>(this).indicators != [nil; 2] {
        () = msg![env; this flashScrollIndicators];
    }
    let delegate: id = msg![env; this delegate];
    if delegate != nil {
        let sel: SEL = env.objc.register_host_selector(
            "scrollViewDidEndDecelerating:".to_string(),
            &mut env.mem,
        );

        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            () = msg![env; delegate scrollViewDidEndDecelerating:this];
        }
    }
}

- (())touchesCancelled:(id)_touches withEvent:(id)_event {
    update_indicators(env, this, false);
    let delegate: id = msg![env; this delegate];
    if delegate != nil {
        let sel: SEL = env.objc.register_host_selector(
            "scrollViewDidEndScrollingAnimation:".to_string(),
            &mut env.mem,
        );

        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            () = msg![env; delegate scrollViewDidEndScrollingAnimation:this];
        }
    }
}

@end

};

#[test]
fn deceleration_rate_is_local_to_each_scroll_view() {
    use crate::objc::{msg_class, release};
    let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
    let options = crate::options::Options {
        headless: true,
        popup_errors: false,
        ..Default::default()
    };
    let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
    let env = &mut crate::Environment::new_without_app(options, icon).unwrap();
    let pool: id = msg_class![env; NSAutoreleasePool new];
    let first: id = msg_class![env; UIScrollView new];
    let second: id = msg_class![env; UIScrollView new];
    () = msg![env; first setDecelerationRate:0.975f32];
    let rate: CGFloat = msg![env; first decelerationRate];
    let normal: CGFloat = msg![env; second decelerationRate];
    assert_eq!(rate, 0.975);
    assert_eq!(normal, 0.998);
    release(env, first);
    release(env, second);
    release(env, pool);
}
