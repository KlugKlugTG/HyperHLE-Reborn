/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//!
//! `UIView`.
//!
//! Useful resources:
//! - Apple's [View Programming Guide for iOS](https://developer.apple.com/library/archive/documentation/WindowsViews/Conceptual/ViewPG_iPhoneOS/Introduction/Introduction.html)

mod transition;
pub mod ui_alert_panel;
pub mod ui_alert_view;
pub mod ui_collection_view;
pub mod ui_control;
pub mod ui_image_view;
pub mod ui_label;
pub mod ui_page_control;
pub mod ui_picker_view;
pub mod ui_refresh_control;
pub mod ui_scroll_view;
pub mod ui_table_view;
pub mod ui_text_selection_view;
pub mod ui_toolbar;
pub mod ui_web_view;
pub mod ui_window;

use super::ui_graphics::{UIGraphicsPopContext, UIGraphicsPushContext};
use crate::frameworks::core_animation::ca_layer;
use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::cg_color::CGColorRef;
use crate::frameworks::core_graphics::cg_context::{CGContextClearRect, CGContextRef};
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_dictionary::dict_from_keys_and_objects;
use crate::frameworks::foundation::ns_string::{from_rust_string, get_static_str, to_rust_string};
use crate::frameworks::foundation::{ns_array, NSInteger, NSUInteger};
use crate::mem::MutPtr;
use crate::objc::{
    autorelease, id, msg, msg_class, msg_send_no_type_checking, nil, objc_classes, release, retain,
    Class, ClassExports, HostObject, NSZonePtr, ObjC, SEL,
};
use crate::Environment;

/// DIAG (TOUCHHLE_TRACE_ROTATION=1): log geometry changes of views backed by
/// a `CAEAGLLayer`, so we can see how an app sets up its OpenGL view when it
/// switches orientation or renderer.
fn rotation_diag_eagl_view(env: &mut Environment, this: id, what: &str) {
    if !crate::env_flag_cached!("TOUCHHLE_TRACE_ROTATION") {
        return;
    }
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    if layer == nil {
        return;
    }
    let layer_class: Class = msg![env; layer class];
    if env.objc.get_class_name(layer_class) != "CAEAGLLayer" {
        return;
    }
    let view_class: Class = msg![env; this class];
    let view_class_name = env.objc.get_class_name(view_class).to_owned();
    let bounds: CGRect = msg![env; this bounds];
    let frame: CGRect = msg![env; this frame];
    let transform: CGAffineTransform = msg![env; this transform];
    log!(
        "ROTATION-DIAG [{} {:?} {}] bounds={:?} frame={:?} transform={:?}",
        view_class_name,
        this,
        what,
        bounds,
        frame,
        transform
    );
}

/// Selector configuration for a `UIView` class-level animation block.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum SelectorSetting {
    /// Setter was not called; fall back to UIKit's default selector if the
    /// delegate implements it.
    #[default]
    Unset,
    /// App explicitly passed `NULL`; do not send any selector.
    Cleared,
    /// App explicitly set a selector.
    Set(SEL),
}

/// State maintained for UIView's class-level animation block API
/// (`+beginAnimations:context:` ... `+commitAnimations`). Blocks can be nested
/// and are managed as a stack on the main thread.
pub(super) struct AnimationBlockState {
    pub(super) animation_id: id,
    pub(super) context: MutPtr<()>,
    pub(super) duration: f64,
    pub(super) delay: f64,
    /// Per Apple's docs the delegate is **not** retained while inside an
    /// animation block. We do retain it temporarily here so that we can hold
    /// onto it until the (asynchronous) completion fires.
    pub(super) delegate: id,
    pub(super) did_stop_selector: SelectorSetting,
    pub(super) will_start_selector: SelectorSetting,
    transitions: Vec<transition::Transition>,
}
impl Default for AnimationBlockState {
    fn default() -> AnimationBlockState {
        AnimationBlockState {
            animation_id: nil,
            context: MutPtr::from_bits(0),
            duration: 0.2, // UIKit default
            delay: 0.0,
            delegate: nil,
            did_stop_selector: SelectorSetting::Unset,
            will_start_selector: SelectorSetting::Unset,
            transitions: Vec::new(),
        }
    }
}

pub struct State {
    pub ui_image_view: ui_image_view::State,
    pub ui_window: ui_window::State,
    pub(super) animation_blocks: Vec<AnimationBlockState>,
    pub(super) animations_enabled: bool,
    layout_pending: bool,
    web_overlays: Vec<id>,
    pub(super) doodle_jump_popup_dismissed: bool,
}
impl Default for State {
    fn default() -> State {
        State {
            ui_image_view: Default::default(),
            ui_window: Default::default(),
            animation_blocks: Vec::new(),
            animations_enabled: true,
            layout_pending: false,
            web_overlays: Vec::new(),
            doodle_jump_popup_dismissed: false,
        }
    }
}

/// What the controller of a view has been told about its place in a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ControllerAppearance {
    #[default]
    Disappeared,
    Appearing,
    Appeared,
    Disappearing,
}

pub(crate) struct UIViewHostObject {
    appearance_applied: bool,
    pub(crate) layer: id,
    pub(crate) subviews: Vec<id>,
    pub(crate) superview: id,
    view_controller: id,
    controller_appearance: ControllerAppearance,
    needs_layout: bool,
    laying_out: bool,
    interface_rotation: Option<crate::window::DeviceOrientation>,
    /// Only used by UIWindow. Strong reference for the iOS 4
    /// rootViewController property.
    root_view_controller: id,
    tag: NSInteger,
    content_mode: NSInteger,
    autoresizing_mask: NSUInteger,
    autoresizes_subviews: bool,
    clears_context_before_drawing: bool,
    user_interaction_enabled: bool,
    multiple_touch_enabled: bool,
    exclusive_touch: bool,
    delegate: id,
    animation_interval: f64,
    is_animating: bool,
    clips_to_bounds: bool,
    is_uncontrolled: bool,
    /// The view owns each attached recognizer. The back-pointer is weak.
    gesture_recognizers: Vec<id>,
    // ----- UIAccessibility informal protocol (NSObject category in real
    // iOS, but in practice only meaningful for views). All properties
    // default per Apple's documented behaviour for plain `UIView`:
    // <https://developer.apple.com/documentation/objectivec/nsobject/uiaccessibility>
    /// `BOOL isAccessibilityElement` — default `NO` for plain UIView.
    is_accessibility_element: bool,
    /// `UIAccessibilityTraits accessibilityTraits` (uint64_t bitmask).
    /// Default is `UIAccessibilityTraitNone` (0).
    accessibility_traits: u64,
    /// `NSString *accessibilityLabel` — retained; default `nil`.
    accessibility_label: id,
    /// `NSString *accessibilityHint` — retained; default `nil`.
    accessibility_hint: id,
    /// `NSString *accessibilityValue` — retained; default `nil`.
    accessibility_value: id,
    /// `NSString *accessibilityIdentifier` (from UIAccessibilityIdentification).
    accessibility_identifier: id,
    /// `NSString *accessibilityLanguage` — BCP-47 language tag; default `nil`.
    accessibility_language: id,
    /// `BOOL accessibilityElementsHidden` (iOS 5+); default `NO`.
    accessibility_elements_hidden: bool,
    /// `BOOL accessibilityViewIsModal` (iOS 5+); default `NO`.
    accessibility_view_is_modal: bool,
    /// `BOOL shouldGroupAccessibilityChildren` (iOS 6+); default `NO`.
    should_group_accessibility_children: bool,
}
impl HostObject for UIViewHostObject {}
impl Default for UIViewHostObject {
    fn default() -> UIViewHostObject {
        UIViewHostObject {
            appearance_applied: false,
            layer: nil,
            subviews: Vec::new(),
            superview: nil,
            view_controller: nil,
            controller_appearance: ControllerAppearance::Disappeared,
            needs_layout: true,
            laying_out: false,
            interface_rotation: None,
            root_view_controller: nil,
            tag: 0,
            content_mode: 0,      // UIViewContentModeScaleToFill
            autoresizing_mask: 0, // UIViewAutoresizingNone
            autoresizes_subviews: true,
            clears_context_before_drawing: true,
            user_interaction_enabled: true,
            multiple_touch_enabled: false,
            exclusive_touch: false,
            delegate: nil,
            animation_interval: 1.0 / 60.0,
            is_animating: false,
            clips_to_bounds: false,
            is_uncontrolled: false,
            gesture_recognizers: Vec::new(),
            is_accessibility_element: false,
            accessibility_traits: 0,
            accessibility_label: nil,
            accessibility_hint: nil,
            accessibility_value: nil,
            accessibility_identifier: nil,
            accessibility_language: nil,
            accessibility_elements_hidden: false,
            accessibility_view_is_modal: false,
            should_group_accessibility_children: false,
        }
    }
}

pub fn set_view_controller(env: &mut Environment, view: id, controller: id) {
    let host_obj = env.objc.borrow_mut::<UIViewHostObject>(view);
    host_obj.view_controller = controller;
}

pub(crate) fn view_controller(env: &Environment, view: id) -> id {
    env.objc.borrow::<UIViewHostObject>(view).view_controller
}

/// Distribute a change of the superview's size along one axis over the
/// flexible parts of a subview (leading margin, size, trailing margin), in
/// proportion to their current lengths, or evenly if they are all zero. This
/// is how UIKit's autoresizing behaves. Returns the new `(origin, size)`.
fn autoresize_axis(
    origin: CGFloat,
    size: CGFloat,
    old_parent: CGFloat,
    new_parent: CGFloat,
    (flex_lead, flex_size, flex_trail): (bool, bool, bool),
) -> (CGFloat, CGFloat) {
    let delta = new_parent - old_parent;
    let trail = old_parent - origin - size;
    let parts = [(flex_lead, origin), (flex_size, size), (flex_trail, trail)];
    let flexible_count = parts.iter().filter(|(flexible, _)| *flexible).count();
    if delta == 0.0 || flexible_count == 0 {
        return (origin, size);
    }
    let flexible_total: CGFloat = parts
        .iter()
        .filter(|(flexible, _)| *flexible)
        .map(|(_, len)| len.max(0.0))
        .sum();
    let share = |flexible: bool, len: CGFloat| match (flexible, flexible_total > 0.0) {
        (false, _) => 0.0,
        (true, true) => delta * len.max(0.0) / flexible_total,
        (true, false) => delta / flexible_count as CGFloat,
    };
    let new_origin = origin + share(flex_lead, origin);
    let new_size = (size + share(flex_size, size)).max(0.0);
    (new_origin, new_size)
}

/// Apply the subviews' autoresizing masks after `view`'s bounds changed from
/// `old_size`, like UIKit does when a view is resized, then lay out each
/// subview whose size changed (e.g. so an EAGLView rebuilds its renderbuffer).
fn resize_subviews_with_old_size(env: &mut Environment, view: id, old_size: CGSize) {
    let autoresizes: bool = msg![env; view autoresizesSubviews];
    if !autoresizes {
        return;
    }
    let new_size = {
        let bounds: CGRect = msg![env; view bounds];
        bounds.size
    };
    // A view that had no size yet (still being set up) has nothing to resize
    // its subviews relative to.
    if new_size == old_size || old_size.width <= 0.0 || old_size.height <= 0.0 {
        return;
    }
    let subviews = env.objc.borrow::<UIViewHostObject>(view).subviews.clone();
    for subview in subviews {
        let mask: NSUInteger = msg![env; subview autoresizingMask];
        if mask == 0 {
            continue;
        }
        let flag = |bit: u32| mask & (1 << bit) != 0;
        let frame: CGRect = msg![env; subview frame];
        let (x, width) = autoresize_axis(
            frame.origin.x,
            frame.size.width,
            old_size.width,
            new_size.width,
            (flag(0), flag(1), flag(2)),
        );
        let (y, height) = autoresize_axis(
            frame.origin.y,
            frame.size.height,
            old_size.height,
            new_size.height,
            (flag(3), flag(4), flag(5)),
        );
        let new_frame = CGRect {
            origin: CGPoint { x, y },
            size: CGSize { width, height },
        };
        if new_frame == frame {
            continue;
        }
        let old_subview_size = {
            let bounds: CGRect = msg![env; subview bounds];
            bounds.size
        };
        // This autoresizes the subview's own subviews in turn.
        () = msg![env; subview setFrame:new_frame];
        let new_subview_size = {
            let bounds: CGRect = msg![env; subview bounds];
            bounds.size
        };
        if new_subview_size != old_subview_size {
            layout_if_needed(env, subview);
        }
    }
}

fn set_needs_layout(env: &mut Environment, view: id) {
    env.objc.borrow_mut::<UIViewHostObject>(view).needs_layout = true;
    env.framework_state.uikit.ui_view.layout_pending = true;
}

/// Run a layout pass even if the view's size has not changed since init.
/// https://developer.apple.com/documentation/uikit/uiview/layoutifneeded()
fn layout_if_needed(env: &mut Environment, view: id) {
    let host = env.objc.borrow_mut::<UIViewHostObject>(view);
    if host.laying_out {
        return;
    }
    host.laying_out = true;
    if !host.appearance_applied {
        let window: id = msg![env; view window];
        if window != nil {
            env.objc.borrow_mut::<UIViewHostObject>(view).appearance_applied = true;
            super::ui_appearance::apply(env, view);
        }
    }
    let host = env.objc.borrow_mut::<UIViewHostObject>(view);
    if std::mem::take(&mut host.needs_layout) {
        let controller = host.view_controller;
        retain(env, controller);
        () = msg![env; controller viewWillLayoutSubviews];
        () = msg![env; view layoutSubviews];
        () = msg![env; controller viewDidLayoutSubviews];
        release(env, controller);
    }
    let subviews = env.objc.borrow::<UIViewHostObject>(view).subviews.clone();
    for &child in &subviews {
        retain(env, child);
    }
    for child in subviews {
        if env.objc.borrow::<UIViewHostObject>(child).superview == view {
            layout_if_needed(env, child);
        }
        release(env, child);
    }
    env.objc.borrow_mut::<UIViewHostObject>(view).laying_out = false;
}

pub(crate) fn layout_windows_if_needed(env: &mut Environment) {
    if env.current_thread != 0 || !std::mem::take(&mut env.framework_state.uikit.ui_view.layout_pending) {
        return;
    }
    let windows = env.framework_state.uikit.ui_view.ui_window.windows.clone();
    for &window in &windows {
        retain(env, window);
    }
    for window in windows {
        layout_if_needed(env, window);
        release(env, window);
    }
    ui_web_view::sync_overlays(env);
}

pub(super) fn gesture_recognizers(env: &Environment, view: id) -> Vec<id> {
    env.objc
        .borrow::<UIViewHostObject>(view)
        .gesture_recognizers
        .clone()
}

enum SubviewPosition {
    Front,
    Index(usize),
    Below(id),
    Above(id),
}

fn is_in_controller_view(env: &Environment, view: id) -> bool {
    let mut current = view;
    while current != nil {
        let host = env.objc.borrow::<UIViewHostObject>(current);
        if host.view_controller != nil {
            return true;
        }
        current = host.superview;
    }
    false
}

/// UIKit tells a controller that its view appears or disappears when the view
/// enters or leaves a window, no matter how deep it is in the hierarchy. Apps
/// depend on this for views that they put in a container view of their own.
/// A controller whose view is inside that of another one is not included:
/// iPhone OS leaves that to the outer controller, like a navigation controller.
///
/// https://developer.apple.com/documentation/uikit/uiviewcontroller/viewdidappear(_:)
/// https://github.com/BigZaphod/Chameleon/blob/master/UIKit/Classes/UIView.m
fn send_controller_appearance(env: &mut Environment, view: id, new_window: Option<id>) {
    use ControllerAppearance::*;
    let host = env.objc.borrow::<UIViewHostObject>(view);
    let (controller, state) = (host.view_controller, host.controller_appearance);
    if controller == nil {
        return;
    }
    let new_state = match (new_window, state) {
        (Some(window), Disappeared) if window != nil => {
            let hidden: bool = msg![env; view isHidden];
            // A presentation sends these messages itself.
            if hidden || super::ui_view_controller::is_presenting(env, controller) {
                return;
            }
            Appearing
        }
        (Some(window), Appeared) if window == nil => {
            let presented: id = msg![env; controller presentedViewController];
            // It has disappeared behind the controller that it presents.
            if presented != nil {
                Disappeared
            } else {
                Disappearing
            }
        }
        (None, Appearing) => Appeared,
        (None, Disappearing) => Disappeared,
        _ => return,
    };
    set_controller_appearance(env, view, new_state);
    retain(env, controller);
    match (state, new_state) {
        (_, Appearing) => () = msg![env; controller viewWillAppear:false],
        (_, Appeared) => () = msg![env; controller viewDidAppear:false],
        (_, Disappearing) => () = msg![env; controller viewWillDisappear:false],
        (Disappearing, Disappeared) => () = msg![env; controller viewDidDisappear:false],
        _ => (),
    }
    release(env, controller);
}

pub(super) fn controller_appearance(env: &Environment, view: id) -> ControllerAppearance {
    env.objc.borrow::<UIViewHostObject>(view).controller_appearance
}

pub(super) fn set_controller_appearance(
    env: &mut Environment,
    view: id,
    state: ControllerAppearance,
) {
    env.objc.borrow_mut::<UIViewHostObject>(view).controller_appearance = state;
}

/// Sends `willMoveToWindow:` with a new window, or `didMoveToWindow`, to a view
/// and everything in it, and tells the controllers of these views.
/// `in_controller` is for a view that is inside the view of a controller.
fn send_window_change(
    env: &mut Environment,
    view: id,
    new_window: Option<id>,
    in_controller: bool,
) {
    if let Some(window) = new_window {
        () = msg![env; view willMoveToWindow:window];
    } else {
        () = msg![env; view didMoveToWindow];
    }
    // The app can change the hierarchy in response.
    let host = env.objc.borrow::<UIViewHostObject>(view);
    let subviews = host.subviews.clone();
    let has_controller = in_controller || host.view_controller != nil;
    for &subview in &subviews {
        retain(env, subview);
    }
    for subview in subviews {
        send_window_change(env, subview, new_window, has_controller);
        release(env, subview);
    }
    if !in_controller {
        send_controller_appearance(env, view, new_window);
    }
}

fn detach_from_superview(env: &mut Environment, view: id) {
    let host = env.objc.borrow_mut::<UIViewHostObject>(view);
    let superview = std::mem::take(&mut host.superview);
    let layer = host.layer;
    if superview == nil {
        return;
    }
    () = msg![env; layer removeFromSuperlayer];
    ui_web_view::sync_overlays(env);
    let siblings = &mut env.objc.borrow_mut::<UIViewHostObject>(superview).subviews;
    if let Some(index) = siblings.iter().position(|&sibling| sibling == view) {
        siblings.remove(index);
        set_needs_layout(env, superview);
        release(env, view);
    }
}

/// All ways to add a subview. Views often set themselves up when they are told
/// about it, also while a nib is loaded. The order of the messages is that of
/// Chameleon:
/// https://github.com/BigZaphod/Chameleon/blob/master/UIKit/Classes/UIView.m
/// https://developer.apple.com/documentation/uikit/uiview/didmovetosuperview()
fn insert_subview(env: &mut Environment, this: id, view: id, position: SubviewPosition) {
    // UIKit ignores nil, which games pass as a placeholder.
    if view == nil || view == this {
        return;
    }
    let old_superview = env.objc.borrow::<UIViewHostObject>(view).superview;
    let moves = old_superview != this;
    let old_window: id = msg![env; view window];
    let new_window: id = msg![env; this window];
    let in_controller = is_in_controller_view(env, this);
    // This reference is for the list of subviews.
    retain(env, view);
    if moves {
        if old_window != new_window {
            send_window_change(env, view, Some(new_window), in_controller);
        }
        () = msg![env; view willMoveToSuperview:this];
        if old_superview != nil {
            () = msg![env; old_superview willRemoveSubview:view];
        }
    }
    detach_from_superview(env, view);
    preserve_window_canvas(env, this, view);

    let host = env.objc.borrow_mut::<UIViewHostObject>(view);
    host.superview = this;
    let layer = host.layer;
    let UIViewHostObject {
        subviews,
        layer: this_layer,
        ..
    } = env.objc.borrow_mut(this);
    let this_layer = *this_layer;
    let find = |sibling: id| subviews.iter().position(|&subview| subview == sibling);
    let (index, sibling) = match position {
        SubviewPosition::Front => (subviews.len(), nil),
        SubviewPosition::Index(index) => (index.min(subviews.len()), nil),
        SubviewPosition::Below(sibling) => match find(sibling) {
            Some(index) => (index, sibling),
            None => (subviews.len(), nil),
        },
        SubviewPosition::Above(sibling) => match find(sibling) {
            Some(index) => (index + 1, sibling),
            None => (subviews.len(), nil),
        },
    };
    subviews.insert(index, view);
    if sibling != nil {
        let sibling_layer = env.objc.borrow::<UIViewHostObject>(sibling).layer;
        if matches!(position, SubviewPosition::Below(_)) {
            () = msg![env; this_layer insertSublayer:layer below:sibling_layer];
        } else {
            () = msg![env; this_layer insertSublayer:layer above:sibling_layer];
        }
    } else if matches!(position, SubviewPosition::Index(_)) {
        () = msg![env; this_layer insertSublayer:layer atIndex:(index as u32)];
    } else {
        () = msg![env; this_layer addSublayer:layer];
    }
    set_needs_layout(env, this);
    set_needs_layout(env, view);

    if moves {
        // The app may release the view in response.
        retain(env, view);
        if old_window != new_window {
            send_window_change(env, view, None, in_controller);
        }
        () = msg![env; view didMoveToSuperview];
        () = msg![env; this didAddSubview:view];
        release(env, view);
    }
}

// A legacy controller can move a full-window GL canvas under an otherwise
// empty root after UIKit has rotated that root. In this case the renderer
// already rotates its projection. Keep the container in window coordinates:
// counter-rotating the child would change the frame queried by the engine.
fn preserve_window_canvas(env: &mut Environment, parent: id, child: id) {
    use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransformIdentity;
    let root = env.objc.borrow::<UIViewHostObject>(parent);
    let Some(pose) = root.interface_rotation else {
        return;
    };
    if env.options.interface_oriented_screen || !pose.is_landscape()
        || root.superview == nil || !root.subviews.is_empty()
    {
        return;
    }
    let window = root.superview;
    let view = env.objc.borrow::<UIViewHostObject>(child);
    // The drawable follows both edges without any flexible margins.
    if view.autoresizing_mask != ((1 << 1) | (1 << 4)) || view.layer == nil {
        return;
    }
    let class = ObjC::read_isa(view.layer, &env.mem);
    let eagl = env.objc.get_known_class("CAEAGLLayer", &mut env.mem);
    let plain = env.objc.get_known_class("UIView", &mut env.mem);
    if !env.objc.class_is_subclass_of(class, eagl) || ObjC::read_isa(parent, &env.mem) != plain {
        return;
    }
    let screen: CGRect = msg![env; window bounds];
    let frame: CGRect = msg![env; child frame];
    let transform: CGAffineTransform = msg![env; child transform];
    let bounds: CGRect = msg![env; parent bounds];
    let parent_transform: CGAffineTransform = msg![env; parent transform];
    let (oriented, center, rotation) = super::ui_orientation::oriented_view_geometry(screen, pose);
    if bounds == oriented && parent_transform == rotation
        && frame == screen && transform == CGAffineTransformIdentity
    {
        () = msg![env; parent setTransform:CGAffineTransformIdentity];
        () = msg![env; parent setCenter:center];
        () = msg![env; parent setBounds:screen];
    }
}

// Plain views can composite their background and sublayers directly.
// Only views with drawing callbacks need to invalidate a backing store.
const DISPLAY_CALLBACKS: [&str; 3] = ["drawRect:", "drawLayer:inContext:", "displayLayer:"];

fn view_draws(env: &mut Environment, view: id) -> bool {
    let class = ObjC::read_isa(view, &env.mem);
    let base = env.objc.get_known_class("UIView", &mut env.mem);
    DISPLAY_CALLBACKS
        .into_iter()
        .filter_map(|name| env.objc.lookup_selector(name))
        .any(|sel| env.objc.class_overrides_method_of_superclass(class, sel, base))
}

fn init_common(env: &mut Environment, this: id) -> id {
    let view_class: Class = msg![env; this class];
    let layer_class: Class = msg![env; view_class layerClass];
    let layer: id = msg![env; layer_class layer];
    () = msg![env; layer setDelegate:this];
    () = msg![env; layer setOpaque:true];
    // OpenGL ES views opt in to Retina drawing by setting contentScaleFactor.
    // https://developer.apple.com/library/archive/documentation/2DDrawing/Conceptual/DrawingPrintingiOS/SupportingHiResScreensInViews/SupportingHiResScreensInViews.html
    let eagl = env.objc.get_known_class("CAEAGLLayer", &mut env.mem);
    let scale: CGFloat = if env.objc.class_is_subclass_of(layer_class, eagl)
        || env.bins.first().is_some_and(|app| app.linked_before_ios_4)
    {
        1.0
    } else {
        let screen: id = msg_class![env; UIScreen mainScreen];
        msg![env; screen scale]
    };
    env.objc
        .borrow_mut::<crate::frameworks::core_animation::ca_layer::CALayerHostObject>(layer)
        .contents_scale = scale;
    crate::frameworks::core_animation::ca_layer::set_use_implicit_animations(env, layer, false);

    // A view's backing layer is not retained by the view.
    env.objc.borrow_mut::<UIViewHostObject>(this).layer = layer;

    // UIKit schedules the first draw without an explicit setNeedsDisplay.
    // Leave it to the normal display pass, after subclass initialization
    // and layout. Built-in controls manage their own invalidation, notably
    // UIImageView, which can display an image without a bitmap context.
    // https://developer.apple.com/documentation/uikit/uiview/draw(_:)
    let class = ObjC::read_isa(this, &env.mem);
    if DISPLAY_CALLBACKS
        .into_iter()
        .filter_map(|name| env.objc.lookup_selector(name))
        .any(|sel| {
            matches!(
                env.objc.class_get_method_implementation(class, sel),
                Some(crate::objc::IMP::Guest(_))
            )
        })
    {
        () = msg![env; layer setNeedsDisplay];
    }

    this
}

fn touchhle_cocos_view_class_name(env: &mut Environment, view: id) -> String {
    if view == nil {
        return String::new();
    }
    let cls: crate::objc::Class = msg![env; view class];
    env.objc.get_class_name(cls).to_owned()
}

fn touchhle_cocos_is_gl_or_game_view_name(class_name: &str) -> bool {
    matches!(
        class_name,
        "CCGLView"
            | "CCEAGLView"
            | "EAGLView"
            | "GLKView"
            | "Cocos2dxGLView"
            | "Cocos2dView"
            | "CCUIViewWrapper"
            | "DirectorView"
    ) || class_name.contains("EAGL")
        || class_name.contains("GLView")
        || class_name.contains("Cocos")
        || class_name.contains("CCGL")
        || class_name.contains("Unity")
        || class_name.contains("UnityView")
        || class_name.contains("UnityGLView")
        || class_name.contains("UnityRenderingView")
        || class_name.contains("RenderView")
        || class_name.contains("RootView")
        || class_name.contains("GameView")
}

fn touchhle_cocos_landscape_rect(env: &Environment) -> CGRect {
    // PERF: computed once; both the env lookups and the parse are not free
    // and this is consulted from layout/hit-test paths.
    let bundle_id = env.bundle.bundle_identifier();
    static CACHED: std::sync::OnceLock<(f32, f32)> = std::sync::OnceLock::new();
    let size = *CACHED.get_or_init(|| {
        std::env::var("TOUCHHLE_COCOS_LANDSCAPE_SIZE")
            .or_else(|_| std::env::var("TOUCHHLE_UNITY_LANDSCAPE_SIZE"))
            .or_else(|_| std::env::var("TOUCHHLE_ENGINE_LANDSCAPE_SIZE"))
            .ok()
            .and_then(|v| {
                let mut parts = v.split(|c| c == 'x' || c == 'X' || c == ',');
                let w = parts.next()?.trim().parse::<f32>().ok()?;
                let h = parts.next()?.trim().parse::<f32>().ok()?;
                Some((w, h))
            })
            .unwrap_or_else(|| {
                match bundle_id {
                    // Existing known iPad-ish Cocos clones keep using their old safe size.
                    "com.apprisetec9.minionjump" | "com.risinghighapps.kingdomprincepro" => {
                        (1024.0, 768.0)
                    }
                    _ => (480.0, 320.0),
                }
            })
    });
    CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: size.0,
            height: size.1,
        },
    }
}

fn touchhle_cocos_should_force_landscape_view(env: &mut Environment, view: id) -> bool {
    if view == nil {
        return false;
    }

    let class_name = touchhle_cocos_view_class_name(env, view);
    if !touchhle_cocos_is_gl_or_game_view_name(&class_name) && class_name != "UIWindow" {
        return false;
    }

    if crate::env_flag_cached!("TOUCHHLE_COCOS_FORCE_LANDSCAPE_VIEW")
        || crate::env_flag_cached!("TOUCHHLE_UNITY_FORCE_LANDSCAPE_VIEW")
        || crate::env_flag_cached!("TOUCHHLE_ENGINE_FORCE_LANDSCAPE_VIEW")
        || crate::env_flag_cached!("TOUCHHLE_FORCE_LANDSCAPE_VIEW_BOUNDS")
    {
        return true;
    }

    matches!(
        env.bundle.bundle_identifier(),
        "com.apprisetec9.minionjump" | "com.risinghighapps.kingdomprincepro"
    ) && class_name == "CCGLView"
}

fn touchhle_cocos_sanitize_rect(rect: CGRect) -> CGRect {
    let mut r = rect;
    if !r.origin.x.is_finite() {
        r.origin.x = 0.0;
    }
    if !r.origin.y.is_finite() {
        r.origin.y = 0.0;
    }
    if !r.size.width.is_finite() || r.size.width < 0.0 {
        r.size.width = 0.0;
    }
    if !r.size.height.is_finite() || r.size.height < 0.0 {
        r.size.height = 0.0;
    }
    r
}

fn touchhle_cocos_should_fuzz_hit_testing(env: &mut Environment, view: id) -> bool {
    if crate::env_flag_cached!("TOUCHHLE_COCOS_STRICT_HITTEST") {
        return false;
    }
    let class_name = touchhle_cocos_view_class_name(env, view);
    touchhle_cocos_is_gl_or_game_view_name(&class_name)
}

fn ultrahle_minionjump_force_landscape_ccglview(env: &mut Environment, this: id) -> bool {
    touchhle_cocos_should_force_landscape_view(env, this)
}

fn ultrahle_minionjump_landscape_rect() -> CGRect {
    CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: 1024.0,
            height: 768.0,
        },
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);
@implementation UIView: UIResponder



+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<UIViewHostObject>::default();
    let view = env.objc.alloc_object(this, host_object, &mut env.mem);
    crate::frameworks::foundation::ns_object::invoke_cxx_constructors(env, view)
}

+ (Class)layerClass {
    env.objc.get_known_class("CALayer", &mut env.mem)
}

// MARK: - Class-level animation block API
//
// touchHLE does not currently animate the visual side of these UIView
// animation blocks (positions/opacity/transforms snap immediately to their
// final value). However, a correct implementation **must** still call the
// configured `setAnimationDidStopSelector:` on the configured
// `setAnimationDelegate:` once the would-be animation finishes, otherwise
// games that drive their state machine off animation completion callbacks
// (very common — e.g. fade-in/fade-out transitions, splash → menu hand-offs)
// hang forever waiting for the callback. We therefore record the parameters
// of each block and schedule a one-shot NSTimer at `commitAnimations` that
// fires the callback after `delay + duration` seconds.

+ (())beginAnimations:(id)animationID context:(MutPtr<()>)context {
    if animationID != nil {
        let _: id = msg![env; animationID retain];
    }
    env.framework_state
        .uikit
        .ui_view
        .animation_blocks
        .push(AnimationBlockState {
            animation_id: animationID,
            context,
            ..Default::default()
        });
}

+ (())setAnimationDuration:(f64)duration {
    if let Some(block) = env.framework_state.uikit.ui_view.animation_blocks.last_mut() {
        block.duration = duration.max(0.0);
    }
}

+ (())setAnimationDelay:(f64)delay {
    if let Some(block) = env.framework_state.uikit.ui_view.animation_blocks.last_mut() {
        block.delay = delay.max(0.0);
    }
}

+ (())setAnimationDelegate:(id)delegate {
    let Some(prev) = env
        .framework_state
        .uikit
        .ui_view
        .animation_blocks
        .last()
        .map(|block| block.delegate)
    else {
        return;
    };
    if delegate != nil {
        let _: id = msg![env; delegate retain];
    }
    if let Some(block) = env.framework_state.uikit.ui_view.animation_blocks.last_mut() {
        block.delegate = delegate;
    }
    if prev != nil {
        release(env, prev);
    }
}

+ (())setAnimationDidStopSelector:(SEL)selector {
    if let Some(block) = env.framework_state.uikit.ui_view.animation_blocks.last_mut() {
        block.did_stop_selector = if selector.is_null() {
            SelectorSetting::Cleared
        } else {
            SelectorSetting::Set(selector)
        };
    }
}

+ (())setAnimationWillStartSelector:(SEL)selector {
    if let Some(block) = env.framework_state.uikit.ui_view.animation_blocks.last_mut() {
        block.will_start_selector = if selector.is_null() {
            SelectorSetting::Cleared
        } else {
            SelectorSetting::Set(selector)
        };
    }
}

+ (())commitAnimations {
    let Some(mut block) = env.framework_state.uikit.ui_view.animation_blocks.pop() else {
        return;
    };
    for transition in std::mem::take(&mut block.transitions) {
        transition::commit(env, transition, block.duration, block.delay);
    }

    // Per UIKit docs, if a delegate is set without calling
    // `setAnimationWillStartSelector:` or `setAnimationDidStopSelector:`,
    // UIKit defaults to `animationWillStart:context:` and
    // `animationDidStop:finished:context:` when the delegate responds to them.
    let will_start_selector = match block.will_start_selector {
        SelectorSetting::Set(sel) => Some(sel),
        SelectorSetting::Cleared => None,
        SelectorSetting::Unset => {
            if block.delegate != nil
                && env.objc.object_has_method_named(
                    &env.mem,
                    block.delegate,
                    "animationWillStart:context:",
                )
            {
                env.objc.lookup_selector("animationWillStart:context:")
            } else {
                None
            }
        }
    };

    // Fire the will-start selector synchronously. This is good enough for the
    // apps that touchHLE supports; iOS would normally fire it at the start of
    // the next display frame.
    if block.delegate != nil {
        if let Some(sel) = will_start_selector {
            let _: () = msg_send_no_type_checking(
                env,
                (block.delegate, sel, block.animation_id, block.context),
            );
        }
    }

    let did_stop_selector = match block.did_stop_selector {
        SelectorSetting::Set(sel) => Some(sel),
        SelectorSetting::Cleared => None,
        SelectorSetting::Unset => {
            if block.delegate != nil
                && env.objc.object_has_method_named(
                    &env.mem,
                    block.delegate,
                    "animationDidStop:finished:context:",
                )
            {
                env.objc
                    .lookup_selector("animationDidStop:finished:context:")
            } else {
                None
            }
        }
    };

    // Schedule the did-stop callback. Even when no callback is needed we still
    // release any retained `delegate` / `animation_id`.
    let total_delay = if env.framework_state.uikit.ui_view.animations_enabled {
        (block.delay + block.duration).max(0.0)
    } else {
        0.0
    };

    let Some(did_stop_selector) = did_stop_selector.filter(|_| block.delegate != nil) else {
        if block.delegate != nil {
            release(env, block.delegate);
        }
        if block.animation_id != nil {
            release(env, block.animation_id);
        }
        return;
    };

    let sel_name = did_stop_selector.as_str(&env.mem).to_string();
    let sel_str: id = from_rust_string(env, sel_name);

    // Pack the raw context pointer in an NSNumber so it can survive a trip
    // through `userInfo`.
    let context_bits = block.context.to_bits();
    let context_num: id = msg_class![env; NSNumber numberWithUnsignedInt:context_bits];

    let key_delegate: id = get_static_str(env, "_touchHLE_uiview_anim_delegate");
    let key_sel: id = get_static_str(env, "_touchHLE_uiview_anim_sel");
    let key_anim_id: id = get_static_str(env, "_touchHLE_uiview_anim_id");
    let key_context: id = get_static_str(env, "_touchHLE_uiview_anim_context");

    // NSDictionary cannot store nil values; substitute NSNull for a missing
    // animationID.
    let anim_id_obj: id = if block.animation_id == nil {
        msg_class![env; NSNull null]
    } else {
        block.animation_id
    };

    let dict: id = dict_from_keys_and_objects(
        env,
        &[
            (key_delegate, block.delegate),
            (key_sel, sel_str),
            (key_anim_id, anim_id_obj),
            (key_context, context_num),
        ],
    );

    let fire_sel = env
        .objc
        .lookup_selector_or_register("_touchHLE_animationDidStopFireMethod:", &mut env.mem);
    let ui_view_class: Class = env.objc.get_known_class("UIView", &mut env.mem);
    let _: id = msg_class![env;
        NSTimer scheduledTimerWithTimeInterval:total_delay
                                       target:ui_view_class
                                     selector:fire_sel
                                     userInfo:dict
                                      repeats:false
    ];

    // NSTimer retains `dict`, and `dict` retains `sel_str`, `delegate`, and
    // `animation_id`, so release our temporary references.
    release(env, dict);
    release(env, sel_str);
    release(env, block.delegate);
    if block.animation_id != nil {
        release(env, block.animation_id);
    }
}

+ (())_touchHLE_animationDidStopFireMethod:(id)which_timer {
    let dict: id = msg![env; which_timer userInfo];
    let key_delegate: id = get_static_str(env, "_touchHLE_uiview_anim_delegate");
    let key_sel: id = get_static_str(env, "_touchHLE_uiview_anim_sel");
    let key_anim_id: id = get_static_str(env, "_touchHLE_uiview_anim_id");
    let key_context: id = get_static_str(env, "_touchHLE_uiview_anim_context");

    let delegate: id = msg![env; dict objectForKey:key_delegate];
    let sel_str_id: id = msg![env; dict objectForKey:key_sel];
    let mut animation_id: id = msg![env; dict objectForKey:key_anim_id];
    let context_num: id = msg![env; dict objectForKey:key_context];

    let null_class: Class = env.objc.get_known_class("NSNull", &mut env.mem);
    if !animation_id.is_null() {
        let id_class: Class = msg![env; animation_id class];
        if id_class == null_class { animation_id = nil; }
    }

    let sel_str = to_rust_string(env, sel_str_id).to_string();
    let Some(sel) = env.objc.lookup_selector(&sel_str) else {
        log!(
            "Warning: animation didStopSelector \"{}\" no longer exists; skipping callback.",
            sel_str
        );
        return;
    };

    let context_bits: u32 = msg![env; context_num unsignedIntValue];
    let context: MutPtr<()> = MutPtr::from_bits(context_bits);
    // Per UIView docs, `finished` in `animationDidStop:finished:context:` is
    // `NSNumber *` wrapping a BOOL, not a raw `BOOL`.
    let finished: id = msg_class![env; NSNumber numberWithBool:true];

    if delegate == nil {
        return;
    }
    let _: () = msg_send_no_type_checking(env, (delegate, sel, animation_id, finished, context));
}

// Visual properties of animation blocks that touchHLE does not animate.
// These are intentionally no-ops, but they must remain present so that the
// app's calls don't fall through to the dynamic dispatcher's "unimplemented
// selector" path.
+ (())setAnimationCurve:(NSInteger)_curve { }
+ (())setAnimationBeginsFromCurrentState:(bool)_from { }
+ (())setAnimationRepeatAutoreverses:(bool)_autoreverses { }
+ (())setAnimationRepeatCount:(f32)_count { }
+ (())setAnimationsEnabled:(bool)enabled {
    env.framework_state.uikit.ui_view.animations_enabled = enabled;
}
+ (())setAnimationTransition:(NSInteger)transition forView:(id)view cache:(bool)_cache {
    if env.framework_state.uikit.ui_view.animation_blocks.is_empty() {
        return;
    }
    let kind = transition::Kind::from_transition(transition);
    let Some(transition) = transition::begin(env, view, kind) else { return };
    // The guest's drawing code ran meanwhile.
    match env.framework_state.uikit.ui_view.animation_blocks.last_mut() {
        Some(block) => block.transitions.push(transition),
        None => transition::cancel(env, transition),
    }
}
+ (())setAnimationStartDate:(id)_date { }
+ (())setAnimationPosition:(CGPoint)_position { }
+ (bool)areAnimationsEnabled {
    env.framework_state.uikit.ui_view.animations_enabled
}

// MARK: - Block-based animation API (iOS 4+)
//
// touchHLE doesn't actually animate property changes — assignments inside
// the `animations` block snap to their final value immediately. The
// important contract that *must* be honoured is:
//
//   1. Run the `animations` block synchronously, with view-animation
//      semantics, so the app's mutations to view properties take effect.
//   2. Schedule a one-shot timer that fires `completion(YES)` after
//      `delay + duration` seconds (or immediately, if both are zero, on
//      the next run-loop tick — we approximate this with a 0-second
//      NSTimer).
//
// This matches Apple's documentation for
// `+[UIView animateWithDuration:delay:options:animations:completion:]`,
// which guarantees the completion handler is invoked exactly once on the
// main thread, with `finished:YES` if the animation ran to completion
// (we never cancel them, so this is always YES).
//
// On the wire, `animations` and `completion` are Objective-C blocks. A
// block is a guest pointer to a `Block_layout` struct whose `invoke`
// field (offset 12) is the function pointer to call. We fish the
// `invoke` out with `mem.read` and call it via `GuestFunction`'s
// `call_from_host`.

+ (())animateWithDuration:(f64)duration
                animations:(MutPtr<()>)animations {
    let zero_completion: MutPtr<()> = MutPtr::null();
    () = msg![env; this
        animateWithDuration:duration
                      delay:(0.0_f64)
                    options:(0u32)
                 animations:animations
                 completion:zero_completion
    ];
}

+ (())animateWithDuration:(f64)duration
                animations:(MutPtr<()>)animations
                completion:(MutPtr<()>)completion {
    () = msg![env; this
        animateWithDuration:duration
                      delay:(0.0_f64)
                    options:(0u32)
                 animations:animations
                 completion:completion
    ];
}

+ (())animateWithDuration:(f64)duration
                     delay:(f64)delay
                   options:(u32)_options
                animations:(MutPtr<()>)animations
                completion:(MutPtr<()>)completion {
    // 1. Invoke the animations block synchronously. Animation blocks on
    //    iOS take no arguments and return void, so we just need
    //    `invoke(block_ptr)`.
    if !animations.is_null() {
        invoke_void_block(env, animations);
    }

    // Copy for asynchronous use: guest code may reuse stack storage
    // once this method returns. A plain ObjC retain cannot promote a block.
    if completion.is_null() {
        return;
    }
    let total_delay = if env.framework_state.uikit.ui_view.animations_enabled {
        (delay + duration).max(0.0)
    } else {
        0.0
    };
    let completion = crate::libc::blocks::_Block_copy(env, completion.cast_void().cast_const());

    // Pack the block pointer into an NSNumber so it survives userInfo.
    let bits = completion.to_bits();
    let context_num: id = msg_class![env; NSNumber numberWithUnsignedInt:bits];

    let key_block: id = get_static_str(env, "_touchHLE_uiview_block_anim_block");
    let dict: id = dict_from_keys_and_objects(env, &[(key_block, context_num)]);

    let fire_sel = env
        .objc
        .lookup_selector_or_register("_touchHLE_blockAnimationDidFinish:", &mut env.mem);
    let ui_view_class: Class = env.objc.get_known_class("UIView", &mut env.mem);
    let _: id = msg_class![env;
        NSTimer scheduledTimerWithTimeInterval:total_delay
                                       target:ui_view_class
                                     selector:fire_sel
                                     userInfo:dict
                                      repeats:false
    ];
    release(env, dict);
}

+ (())_touchHLE_blockAnimationDidFinish:(id)which_timer {
    let dict: id = msg![env; which_timer userInfo];
    let key_block: id = get_static_str(env, "_touchHLE_uiview_block_anim_block");
    let context_num: id = msg![env; dict objectForKey:key_block];
    if context_num == nil { return; }

    let bits: u32 = msg![env; context_num unsignedIntValue];
    let block: MutPtr<()> = MutPtr::from_bits(bits);
    if !block.is_null() {
        invoke_bool_block(env, block, true);
        // Balance the heap copy held by this timer.
        crate::libc::blocks::_Block_release(env, block.cast_void().cast_const());
    }
}

// `+transitionWithView:duration:options:animations:completion:` and
// `+transitionFromView:toView:duration:options:completion:` ship in
// iOS 4 too. See [transition]. The completion block is called after the
// duration also if the transition can't be shown, because the state machine
// of some games waits for it (e.g. Bubble Witch's level transition).

+ (())transitionWithView:(id)view
                duration:(f64)duration
                 options:(u32)options
              animations:(MutPtr<()>)animations
              completion:(MutPtr<()>)completion {
    let kind = transition::Kind::from_options(options);
    let transition = transition::begin(env, view, kind);
    () = msg![env; this
        animateWithDuration:duration
                      delay:(0.0_f64)
                    options:options
                 animations:animations
                 completion:completion
    ];
    if let Some(transition) = transition {
        transition::commit(env, transition, duration, 0.0);
    }
}

+ (())transitionFromView:(id)from_view
                  toView:(id)to_view
                duration:(f64)duration
                 options:(u32)options
              completion:(MutPtr<()>)completion {
    // Apple docs: removes `from_view` from its superview and inserts
    // `to_view` into the same place (unless the
    // UIViewAnimationOptionShowHideTransitionViews option is set, in
    // which case both views remain in their hierarchy and only their
    // hidden state is toggled).
    const SHOW_HIDE_OPTION: u32 = 1 << 19;
    let container: id = msg![env; from_view superview];
    let kind = transition::Kind::from_options(options);
    let transition = transition::begin(env, container, kind);
    if options & SHOW_HIDE_OPTION != 0 {
        if from_view != nil { let _: () = msg![env; from_view setHidden:true]; }
        if to_view != nil { let _: () = msg![env; to_view setHidden:false]; }
    } else if from_view != nil {
        let parent: id = msg![env; from_view superview];
        if parent != nil && to_view != nil {
            let _: () = msg![env; parent addSubview:to_view];
        }
        let _: () = msg![env; from_view removeFromSuperview];
    }
    let zero_animations: MutPtr<()> = MutPtr::null();
    () = msg![env; this
        animateWithDuration:duration
                      delay:(0.0_f64)
                    options:options
                 animations:zero_animations
                 completion:completion
    ];
    if let Some(transition) = transition {
        transition::commit(env, transition, duration, 0.0);
    }
}

- (())setIsUncontrolled:(bool)uncontrolled {
    env.objc.borrow_mut::<UIViewHostObject>(this).is_uncontrolled = uncontrolled;
}

- (id)init {
    msg![env; this initWithFrame:(<CGRect as Default>::default())]
}

- (id)initWithFrame:(CGRect)frame {
    let this = init_common(env, this);
    () = msg![env; this setFrame:frame];
    this
}

- (id)initWithCoder:(id)coder {
    let this = init_common(env, this);

    let key_bounds = get_static_str(env, "UIBounds");
    let key_center = get_static_str(env, "UICenter");
    let key_frame = get_static_str(env, "UIFrame");

    let has_bounds = msg![env; coder containsValueForKey:key_bounds];
    let has_center = msg![env; coder containsValueForKey:key_center];
    let has_frame = msg![env; coder containsValueForKey:key_frame];

    let mut bounds: CGRect = if has_bounds { msg![env; coder decodeCGRectForKey:key_bounds] } else { CGRect::default() };
    let mut center: CGPoint = if has_center { msg![env; coder decodeCGPointForKey:key_center] } else { CGPoint::default() };

    if has_frame {
        let frame: CGRect = msg![env; coder decodeCGRectForKey:key_frame];
        if !has_bounds {
            bounds = CGRect { origin: CGPoint::default(), size: frame.size };
        }
        if !has_center {
            center = CGPoint {
                x: frame.origin.x + frame.size.width / 2.0,
                y: frame.origin.y + frame.size.height / 2.0,
            };
        }
    }

    let key_hidden = get_static_str(env, "UIHidden");
    let hidden: bool = if msg![env; coder containsValueForKey:key_hidden] { msg![env; coder decodeBoolForKey:key_hidden] } else { false };

    let key_opaque = get_static_str(env, "UIOpaque");
    let opaque: bool = if msg![env; coder containsValueForKey:key_opaque] { msg![env; coder decodeBoolForKey:key_opaque] } else { false };

    let key_bg = get_static_str(env, "UIBackgroundColor");
    let bg_color: id = if msg![env; coder containsValueForKey:key_bg] { msg![env; coder decodeObjectForKey:key_bg] } else { nil };

    // Interface Builder archives the Alpha and "Clip Subviews" attributes
    // only when they differ from the defaults (1.0 and NO). A view with
    // UIAlpha 0 is invisible until the app fades it in.
    let key_alpha = get_static_str(env, "UIAlpha");
    let alpha: CGFloat = if msg![env; coder containsValueForKey:key_alpha] { msg![env; coder decodeFloatForKey:key_alpha] } else { 1.0 };

    let key_clips = get_static_str(env, "UIClipsToBounds");
    let clips_to_bounds: bool = if msg![env; coder containsValueForKey:key_clips] { msg![env; coder decodeBoolForKey:key_clips] } else { false };

    let key_tag = get_static_str(env, "UITag");
    let tag: NSInteger = if msg![env; coder containsValueForKey:key_tag] { msg![env; coder decodeIntegerForKey:key_tag] } else { 0 };

    let key_content_mode = get_static_str(env, "UIContentMode");
    let content_mode: NSInteger = if msg![env; coder containsValueForKey:key_content_mode] { msg![env; coder decodeIntegerForKey:key_content_mode] } else { 0 };

    let key_autoresizing_mask = get_static_str(env, "UIAutoresizingMask");
    let autoresizing_mask: NSUInteger = if msg![env; coder containsValueForKey:key_autoresizing_mask] {
        let mask: NSInteger = msg![env; coder decodeIntegerForKey:key_autoresizing_mask];
        mask as NSUInteger
    } else {
        0
    };

    let autoresize_key = get_static_str(env, "UIAutoresizeSubviews");
    let autoresize_key = if msg![env; coder containsValueForKey:autoresize_key] {
        autoresize_key
    } else {
        get_static_str(env, "UIAutoresizesSubviews")
    };
    let autoresizes_subviews: bool = if msg![env; coder containsValueForKey:autoresize_key] {
        msg![env; coder decodeBoolForKey:autoresize_key]
    } else {
        true
    };

    // Interface Builder archives this for views whose "User Interaction
    // Enabled" box is unchecked, which is the default for labels and image
    // views. Without it, a label laid over a button swallows its taps.
    let key_interaction_disabled = get_static_str(env, "UIUserInteractionDisabled");
    let user_interaction_disabled: bool = if msg![env; coder containsValueForKey:key_interaction_disabled] { msg![env; coder decodeBoolForKey:key_interaction_disabled] } else { false };

    let key_multi_touch = get_static_str(env, "UIMultipleTouchEnabled");
    let multi_touch_enabled: bool = if msg![env; coder containsValueForKey:key_multi_touch] { msg![env; coder decodeBoolForKey:key_multi_touch] } else { false };

    let key_subviews = get_static_str(env, "UISubviews");
    let subviews: id = if msg![env; coder containsValueForKey:key_subviews] { msg![env; coder decodeObjectForKey:key_subviews] } else { nil };
    let subview_count: NSUInteger = if subviews != nil { msg![env; subviews count] } else { 0 };

    if !has_bounds && !has_frame {
        let screen: id = msg_class![env; UIScreen mainScreen];
        let screen_bounds: CGRect = msg![env; screen bounds];
        () = msg![env; this setBounds:screen_bounds];

        let new_center = CGPoint {
            x: screen_bounds.size.width / 2.0,
            y: screen_bounds.size.height / 2.0
        };
        () = msg![env; this setCenter:new_center];
    } else {
        () = msg![env; this setBounds:bounds];
        () = msg![env; this setCenter:center];
    }

    () = msg![env; this setHidden:hidden];
    () = msg![env; this setOpaque:opaque];
    if bg_color != nil { () = msg![env; this setBackgroundColor:bg_color]; }
    () = msg![env; this setAlpha:alpha];
    () = msg![env; this setClipsToBounds:clips_to_bounds];

    () = msg![env; this setTag:tag];
    () = msg![env; this setContentMode:content_mode];
    () = msg![env; this setAutoresizingMask:autoresizing_mask];
    () = msg![env; this setAutoresizesSubviews:autoresizes_subviews];
    () = msg![env; this setMultipleTouchEnabled:multi_touch_enabled];
    if user_interaction_disabled {
        () = msg![env; this setUserInteractionEnabled:false];
    }

    for i in 0..subview_count {
        let subview: id = msg![env; subviews objectAtIndex:i];
        () = msg![env; this addSubview:subview];
    }

    // Some archives store the array directly. Others attach recognizers
    // later through UIRuntimeOutletCollectionConnection.
    let key = get_static_str(env, "UIGestureRecognizers");
    if msg![env; coder containsValueForKey:key] {
        let recognizers: id = msg![env; coder decodeObjectForKey:key];
        () = msg![env; this setGestureRecognizers:recognizers];
    }

    {
        let view_class: Class = msg![env; this class];
        let class_name = env.objc.get_class_name(view_class).to_owned();

        if crate::env_flag_cached!("TOUCHHLE_FORCE_LANDSCAPE_VIEW_BOUNDS")
            && (class_name == "UIWindow" || class_name.contains("EAGLView"))
        {
            let forced_bounds = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 480.0,
                    height: 320.0,
                },
            };
            let forced_center = CGPoint { x: 240.0, y: 160.0 };

            log!(
                "TOUCHHLE_FORCE_LANDSCAPE_VIEW_BOUNDS=1: forcing {} {:?} frame/bounds to 480x320",
                class_name,
                this
            );

            () = msg![env; this setBounds:forced_bounds];
            () = msg![env; this setFrame:forced_bounds];
            () = msg![env; this setCenter:forced_center];
        }

        let final_frame: CGRect = msg![env; this frame];
        let user_int: bool = msg![env; this isUserInteractionEnabled];
        let hidden: bool = msg![env; this isHidden];
        log!(
            "UIView initWithCoder finished: {} {:?} frame={:?} userInteraction={} hidden={} subviews={}",
            class_name,
            this,
            final_frame,
            user_int,
            hidden,
            subview_count,
        );
    }

    this
}

- (NSInteger)tag { env.objc.borrow::<UIViewHostObject>(this).tag }
- (())setTag:(NSInteger)tag { env.objc.borrow_mut::<UIViewHostObject>(this).tag = tag; }

- (NSInteger)contentMode { env.objc.borrow::<UIViewHostObject>(this).content_mode }
// A view's contentMode positions its layer's contents, the way UIKit sets the
// layer's contentsGravity. Gravity names follow a Y-up axis, so the top of a
// view is the layer's kCAGravityBottom edge.
// https://developer.apple.com/documentation/uikit/uiview/1622619-contentmode
// https://developer.apple.com/documentation/quartzcore/calayer/1410933-contentsgravity
- (())setContentMode:(NSInteger)content_mode {
    env.objc.borrow_mut::<UIViewHostObject>(this).content_mode = content_mode;
    let gravity = match content_mode {
        1 => ca_layer::kCAGravityResizeAspect,      // ScaleAspectFit
        2 => ca_layer::kCAGravityResizeAspectFill,  // ScaleAspectFill
        4 => ca_layer::kCAGravityCenter,            // Center
        5 => ca_layer::kCAGravityBottom,            // Top
        6 => ca_layer::kCAGravityTop,               // Bottom
        7 => ca_layer::kCAGravityLeft,              // Left
        8 => ca_layer::kCAGravityRight,             // Right
        9 => ca_layer::kCAGravityBottomLeft,        // TopLeft
        10 => ca_layer::kCAGravityBottomRight,      // TopRight
        11 => ca_layer::kCAGravityTopLeft,          // BottomLeft
        12 => ca_layer::kCAGravityTopRight,         // BottomRight
        _ => ca_layer::kCAGravityResize,            // ScaleToFill, Redraw
    };
    let gravity = get_static_str(env, gravity);
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    () = msg![env; layer setContentsGravity:gravity];
    if content_mode == 3 { // Redraw
        () = msg![env; layer setNeedsDisplayOnBoundsChange:true];
    }
}

- (NSUInteger)autoresizingMask { env.objc.borrow::<UIViewHostObject>(this).autoresizing_mask }
- (())setAutoresizingMask:(NSUInteger)mask { env.objc.borrow_mut::<UIViewHostObject>(this).autoresizing_mask = mask; }

- (bool)autoresizesSubviews { env.objc.borrow::<UIViewHostObject>(this).autoresizes_subviews }
- (())setAutoresizesSubviews:(bool)enabled { env.objc.borrow_mut::<UIViewHostObject>(this).autoresizes_subviews = enabled; }

- (f64)animationInterval { env.objc.borrow::<UIViewHostObject>(this).animation_interval }
- (())setAnimationInterval:(f64)interval { env.objc.borrow_mut::<UIViewHostObject>(this).animation_interval = interval; }

- (id)delegate { env.objc.borrow::<UIViewHostObject>(this).delegate }
- (())setDelegate:(id)delegate { env.objc.borrow_mut::<UIViewHostObject>(this).delegate = delegate; }

- (id)viewWithTag:(NSInteger)tag {
    let &UIViewHostObject { ref subviews, tag: view_tag, .. } = env.objc.borrow(this);
    if view_tag == tag { return this; }
    let subviews = subviews.clone();
    for view in subviews {
        let found: id = msg![env; view viewWithTag:tag];
        if found != nil { return found; }
    }
    nil
}

- (bool)isUserInteractionEnabled { env.objc.borrow::<UIViewHostObject>(this).user_interaction_enabled }
- (())setUserInteractionEnabled:(bool)enabled { env.objc.borrow_mut::<UIViewHostObject>(this).user_interaction_enabled = enabled; }

- (bool)isAnimating { env.objc.borrow::<UIViewHostObject>(this).is_animating }
- (())startAnimation {
    let host = env.objc.borrow_mut::<UIViewHostObject>(this);
    if !host.is_animating { host.is_animating = true; }
}
- (())stopAnimation {
    let host = env.objc.borrow_mut::<UIViewHostObject>(this);
    if host.is_animating { host.is_animating = false; }
}

- (bool)isMultipleTouchEnabled { env.objc.borrow::<UIViewHostObject>(this).multiple_touch_enabled }
- (())setMultipleTouchEnabled:(bool)enabled { env.objc.borrow_mut::<UIViewHostObject>(this).multiple_touch_enabled = enabled; }

- (bool)isExclusiveTouch { env.objc.borrow::<UIViewHostObject>(this).exclusive_touch }
- (())setExclusiveTouch:(bool)exclusive { env.objc.borrow_mut::<UIViewHostObject>(this).exclusive_touch = exclusive; }

// MARK: - UIAccessibility informal protocol
//
// In Apple's framework UIAccessibility is declared as an `NSObject`
// category, so every `NSObject` answers these selectors. In practice
// only views set them — Unity in particular calls
// `setIsAccessibilityElement:` / `setAccessibilityTraits:` on its
// `UnityView` at start-up. We back the state on `UIViewHostObject`
// and follow Apple's documented "retain (copy)" / "assign" semantics:
// <https://developer.apple.com/documentation/objectivec/nsobject/uiaccessibility>

- (bool)isAccessibilityElement {
    env.objc.borrow::<UIViewHostObject>(this).is_accessibility_element
}
- (())setIsAccessibilityElement:(bool)flag {
    env.objc.borrow_mut::<UIViewHostObject>(this).is_accessibility_element = flag;
}

- (u64)accessibilityTraits {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_traits
}
- (())setAccessibilityTraits:(u64)traits {
    env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_traits = traits;
}

- (id)accessibilityLabel {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_label
}
- (())setAccessibilityLabel:(id)label {
    // Apple's docs declare this as `copy` (since iOS 5+), so deep-copy
    // the string rather than just retaining it. `copy` on an immutable
    // NSString just retains; on NSMutableString it makes a snapshot.
    let new_label: id = if label == nil { nil } else { msg![env; label copy] };
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_label,
        new_label,
    );
    release(env, old);
}

- (id)accessibilityHint {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_hint
}
- (())setAccessibilityHint:(id)hint {
    let new_hint: id = if hint == nil { nil } else { msg![env; hint copy] };
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_hint,
        new_hint,
    );
    release(env, old);
}

- (id)accessibilityValue {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_value
}
- (())setAccessibilityValue:(id)value {
    let new_value: id = if value == nil { nil } else { msg![env; value copy] };
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_value,
        new_value,
    );
    release(env, old);
}

- (id)accessibilityIdentifier {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_identifier
}
- (())setAccessibilityIdentifier:(id)identifier {
    let new_id: id = if identifier == nil { nil } else { msg![env; identifier copy] };
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_identifier,
        new_id,
    );
    release(env, old);
}

- (id)accessibilityLanguage {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_language
}
- (())setAccessibilityLanguage:(id)language {
    let new_lang: id = if language == nil { nil } else { msg![env; language copy] };
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_language,
        new_lang,
    );
    release(env, old);
}

- (bool)accessibilityElementsHidden {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_elements_hidden
}
- (())setAccessibilityElementsHidden:(bool)hidden {
    env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_elements_hidden = hidden;
}

- (bool)accessibilityViewIsModal {
    env.objc.borrow::<UIViewHostObject>(this).accessibility_view_is_modal
}
- (())setAccessibilityViewIsModal:(bool)modal {
    env.objc.borrow_mut::<UIViewHostObject>(this).accessibility_view_is_modal = modal;
}

- (bool)shouldGroupAccessibilityChildren {
    env.objc.borrow::<UIViewHostObject>(this).should_group_accessibility_children
}
- (())setShouldGroupAccessibilityChildren:(bool)should {
    env.objc.borrow_mut::<UIViewHostObject>(this).should_group_accessibility_children = should;
}

- (())setTranslatesAutoresizingMaskIntoConstraints:(bool)_translates { }
- (bool)translatesAutoresizingMaskIntoConstraints { true }
- (())setNeedsLayout { set_needs_layout(env, this); }
// Apple's
// <https://developer.apple.com/documentation/uikit/uiview/1622450-setneedsupdateconstraints>:
// "Sets whether the view needs to update its constraints." Auto Layout is not
// emulated, so marking the view dirty and the follow-up passes are no-ops;
// implementing them keeps subclasses that drive them from warning.
- (())setNeedsUpdateConstraints { }
- (())updateConstraintsIfNeeded { }
- (())updateConstraints { }
- (())addConstraint:(id)_constraint { }
- (())addConstraints:(id)_constraints { }
- (())removeConstraint:(id)_constraint { }
- (())removeConstraints:(id)_constraints { }
- (id)constraints { msg_class![env; NSArray array] }

// For subclasses to override, see insert_subview().
- (())willMoveToSuperview:(id)_newSuperview { }
- (())didMoveToSuperview { }
- (())willMoveToWindow:(id)_newWindow { }
- (())didMoveToWindow { }
- (())didAddSubview:(id)_subview { }
- (())willRemoveSubview:(id)_subview { }
- (())setNeedsDisplayOnBoundsChange:(bool)_flag { }
- (bool)needsDisplayOnBoundsChange { false }
- (())setAutoresizesLayer:(bool)_flag { }
- (bool)autoresizesLayer { true }
- (())setLayerContentsPlacement:(NSInteger)_placement { }
- (NSInteger)layerContentsPlacement { 0 }
- (())setLayerContentsRedrawPolicy:(NSInteger)_policy { }
- (NSInteger)layerContentsRedrawPolicy { 0 }

// `UIAccessibilityContainer` informal protocol — `UIView` returns
// these no-op defaults in real iOS when nothing has been customised.
- (id)accessibilityElements { nil }
- (())setAccessibilityElements:(id)_elements {
    // Apple's UIView ignores the setter unless a subclass overrides
    // -accessibilityElements; we follow suit.
}
- (crate::frameworks::foundation::NSInteger)accessibilityElementCount { 0 }
- (id)accessibilityElementAtIndex:(crate::frameworks::foundation::NSInteger)_index { nil }
- (crate::frameworks::foundation::NSInteger)indexOfAccessibilityElement:(id)_element {
    // NSNotFound on iOS 32-bit == NSIntegerMax.
    crate::frameworks::foundation::NSInteger::MAX
}

- (())layoutSubviews {
    rotation_diag_eagl_view(env, this, "layoutSubviews");
    // setFrame: and setBounds: already distribute the size delta via
    // resize_subviews_with_old_size. Flexible margins preserve their
    // proportions. A layout pass alone must not recenter the children.
    // https://developer.apple.com/documentation/uikit/uiview/autoresizingmask-swift.property
}

// Per Apple docs: "Use this method to force the view to update its layout
// immediately. [...] This method acts on the root view of the receiver's
// subtree, laying out the entire subtree starting from that root."
- (())layoutIfNeeded {
    retain(env, this);
    layout_if_needed(env, this);
    release(env, this);
}

// MARK: - Gesture recognizers

// https://developer.apple.com/documentation/uikit/uiview/addgesturerecognizer(_:)
- (())addGestureRecognizer:(id)recognizer {
    if recognizer == nil { return; }
    let previous: id = msg![env; recognizer view];
    if previous == this { return; }
    retain(env, recognizer);
    if previous != nil {
        () = msg![env; previous removeGestureRecognizer:recognizer];
    }
    env.objc.borrow_mut::<UIViewHostObject>(this).gesture_recognizers.push(recognizer);
    super::ui_gesture_recognizer::set_view(env, recognizer, this);
}

- (())removeGestureRecognizer:(id)recognizer {
    if recognizer == nil { return; }
    let host = env.objc.borrow_mut::<UIViewHostObject>(this);
    if let Some(pos) = host.gesture_recognizers.iter().position(|&r| r == recognizer) {
        host.gesture_recognizers.remove(pos);
        // Apple docs: recognizer's view back-pointer is cleared on detach.
        let _: () = crate::objc::msg![env; recognizer setView:nil];
        release(env, recognizer);
    }
}

- (id)gestureRecognizers {
    let recognizers = env
        .objc
        .borrow::<UIViewHostObject>(this)
        .gesture_recognizers
        .clone();
    for r in &recognizers {
        retain(env, *r);
    }
    let array = ns_array::from_vec(env, recognizers);
    autorelease(env, array)
}

- (())setGestureRecognizers:(id)recognizers { // NSArray*
    let old = gesture_recognizers(env, this);
    for recognizer in old {
        () = msg![env; this removeGestureRecognizer:recognizer];
    }
    let count: NSUInteger = msg![env; recognizers count];
    for i in 0..count {
        let recognizer: id = msg![env; recognizers objectAtIndex:i];
        () = msg![env; this addGestureRecognizer:recognizer];
    }
}

- (id)superview { env.objc.borrow::<UIViewHostObject>(this).superview }

- (bool)isDescendantOfView:(id)ancestor {
    if ancestor == nil {
        return false;
    }
    let mut current = this;
    for _ in 0..256 {
        if current == nil {
            return false;
        }
        if current == ancestor {
            return true;
        }
        current = msg![env; current superview];
    }
    false
}

- (id)window {
    let mut window: id = env.objc.borrow::<UIViewHostObject>(this).superview;
    let window_class = env.objc.get_known_class("UIWindow", &mut env.mem);
    while window != nil {
        let current_class: Class = msg![env; window class];
        if env.objc.class_is_subclass_of(current_class, window_class) { break; }
        window = env.objc.borrow::<UIViewHostObject>(window).superview;
    }
    window
}

- (id)subviews {
    let views = env.objc.borrow::<UIViewHostObject>(this).subviews.clone();
    for view in &views { retain(env, *view); }
    let subs = ns_array::from_vec(env, views);
    autorelease(env, subs)
}

- (())addSubview:(id)view {
    if view == nil { return; }

    // Doodle Jump launch cross-promo workaround.
    //
    // At startup Doodle Jump runs a queue of popups (age gate, ATT tracking,
    // "what's new"). Only after the last one closes does it call
    // `continueInitializationAfterPopups`, which creates the cocos2d game
    // scene and starts the render loop. The "what's new" popup is an
    // `ImagePopUpView` whose close button only un-hides once its embedded
    // `UIWebView` finishes loading remote content. With no web backend (and
    // offline) that content never arrives, so the close button stays hidden,
    // the popup can never be dismissed, and the game is left on a black menu
    // with the cocos2d scene never created.
    //
    // Mirror the `AgeGateView` auto-complete: the first time the popup is
    // added, schedule its removal and the initialization continuation on the
    // run loop so the game proceeds to its real (fully rendered) menu.
    if env.bundle.bundle_identifier() == "com.yourcompany.DoodleJump" {
        let view_class: Class = msg![env; view class];
        if env.objc.get_class_name(view_class) == "ImagePopUpView"
            && !env.framework_state.uikit.ui_view.doodle_jump_popup_dismissed
        {
            env.framework_state.uikit.ui_view.doodle_jump_popup_dismissed = true;
            let app: id = msg_class![env; UIApplication sharedApplication];
            let delegate: id = msg![env; app delegate];
            if delegate != nil
                && env.objc.object_has_method_named(
                    &env.mem,
                    delegate,
                    "continueInitializationAfterPopups",
                )
            {
                if let Some(cont) = env.objc.lookup_selector("continueInitializationAfterPopups") {
                    log!(
                        "Doodle Jump: auto-dismissing offline cross-promo popup and \
                         continuing initialization"
                    );
                    if let Some(remove) = env.objc.lookup_selector("removeFromSuperview") {
                        () = msg![env; view performSelector:remove
                                                   withObject:nil
                                                    afterDelay:2.5f64];
                    }
                    () = msg![env; delegate performSelector:cont
                                                   withObject:nil
                                                    afterDelay:2.6f64];
                }
            }
        }
    }

    if env.objc.borrow::<UIViewHostObject>(view).superview == this {
        () = msg![env; this bringSubviewToFront:view];
    } else {
        insert_subview(env, this, view, SubviewPosition::Front);
    }
}

- (())insertSubview:(id)view atIndex:(NSInteger)index {
    insert_subview(env, this, view, SubviewPosition::Index(index.max(0) as usize));
}

- (())insertSubview:(id)view belowSubview:(id)sibling {
    insert_subview(env, this, view, SubviewPosition::Below(sibling));
}

- (())insertSubview:(id)view aboveSubview:(id)sibling {
    insert_subview(env, this, view, SubviewPosition::Above(sibling));
}

- (())bringSubviewToFront:(id)subview {
    if subview == nil { return; }
    let &mut UIViewHostObject { ref mut subviews, layer, .. } = env.objc.borrow_mut(this);
    let Some(idx) = subviews.iter().position(|&subview2| subview2 == subview) else { return; };
    let subview2 = subviews.remove(idx);
    assert!(subview2 == subview);
    subviews.push(subview);

    let subview_layer = env.objc.borrow::<UIViewHostObject>(subview).layer;
    () = msg![env; subview_layer removeFromSuperlayer];
    () = msg![env; layer addSublayer:subview_layer];
}

- (())sendSubviewToBack:(id)subview {
    if subview == nil { return; }
    let &mut UIViewHostObject { ref mut subviews, layer, .. } = env.objc.borrow_mut(this);
    let Some(idx) = subviews.iter().position(|&subview2| subview2 == subview) else { return; };
    let subview2 = subviews.remove(idx);
    assert!(subview2 == subview);
    subviews.insert(0, subview);

    let subview_layer = env.objc.borrow::<UIViewHostObject>(subview).layer;
    () = msg![env; subview_layer removeFromSuperlayer];
    () = msg![env; layer insertSublayer:subview_layer atIndex:0u32];
}

- (())exchangeSubviewAtIndex:(NSInteger)index1 withSubviewAtIndex:(NSInteger)index2 {
    let &mut UIViewHostObject { ref mut subviews, layer, .. } = env.objc.borrow_mut(this);
    if index1 < 0 || index2 < 0 { return; }
    let i1 = index1 as usize;
    let i2 = index2 as usize;
    if i1 >= subviews.len() || i2 >= subviews.len() || i1 == i2 { return; }
    subviews.swap(i1, i2);

    // Keep CALayer order roughly in sync. The exact UIKit implementation is
    // more subtle, but rebuilding the sublayer order is enough for old Cocos
    // menu stacks and avoids crashes from missing exchangeSubviewAtIndex:.
    let ordered = subviews.clone();
    for subview in &ordered {
        let subview_layer = env.objc.borrow::<UIViewHostObject>(*subview).layer;
        let _: () = msg![env; subview_layer removeFromSuperlayer];
    }
    for subview in &ordered {
        let subview_layer = env.objc.borrow::<UIViewHostObject>(*subview).layer;
        let _: () = msg![env; layer addSublayer:subview_layer];
    }
}

- (())removeFromSuperview {
    let superview = env.objc.borrow::<UIViewHostObject>(this).superview;
    if superview == nil { return; }
    retain(env, this);
    let window: id = msg![env; this window];
    let in_controller = is_in_controller_view(env, superview);
    () = msg![env; superview willRemoveSubview:this];
    if window != nil {
        send_window_change(env, this, Some(nil), in_controller);
    }
    () = msg![env; this willMoveToSuperview:nil];
    detach_from_superview(env, this);
    if window != nil {
        send_window_change(env, this, None, in_controller);
    }
    () = msg![env; this didMoveToSuperview];
    release(env, this);
}

- (())dealloc {
    let superview = env.objc.borrow::<UIViewHostObject>(this).superview;
    if superview != nil {
        log!("Warning: {:?} was deallocated while in superview {:?}", this, superview);
        {
            let siblings = &mut env.objc.borrow_mut::<UIViewHostObject>(superview).subviews;
            siblings.retain(|&sibling| sibling != this);
        }
        let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
        () = msg![env; layer removeFromSuperlayer];
    }

    let UIViewHostObject {
        layer, subviews, gesture_recognizers,
        accessibility_label, accessibility_hint, accessibility_value,
        accessibility_identifier, accessibility_language,
        ..
    } = std::mem::take(env.objc.borrow_mut(this));
    release(env, layer);

    for subview in subviews {
        env.objc.borrow_mut::<UIViewHostObject>(subview).superview = nil;
        release(env, subview);
    }
    for recognizer in gesture_recognizers {
        super::ui_gesture_recognizer::set_view(env, recognizer, nil);
        release(env, recognizer);
    }

    // UIAccessibility informal protocol: properties are documented as
    // "copy" / "retain" — release them on teardown to match
    // <https://developer.apple.com/documentation/objectivec/nsobject/uiaccessibility>.
    release(env, accessibility_label);
    release(env, accessibility_hint);
    release(env, accessibility_value);
    release(env, accessibility_identifier);
    release(env, accessibility_language);

    env.objc.dealloc_object(this, &mut env.mem);
}

- (id)layer { env.objc.borrow_mut::<UIViewHostObject>(this).layer }

- (bool)isHidden {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer isHidden]
}
- (())setHidden:(bool)hidden {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    () = msg![env; layer setHidden:hidden];
    ui_web_view::sync_overlays(env);
}

- (bool)clipsToBounds { env.objc.borrow::<UIViewHostObject>(this).clips_to_bounds }
- (())setClipsToBounds:(bool)clips {
    let host = env.objc.borrow_mut::<UIViewHostObject>(this);
    host.clips_to_bounds = clips;
    let layer = host.layer;
    () = msg![env; layer setMasksToBounds:clips];
}

- (())setStyle:(u32)_style { }
- (id)context { nil }
- (())setContext:(id)_context { }
- (())resume {
    let host = env.objc.borrow_mut::<UIViewHostObject>(this);
    host.is_animating = true;
}

- (())flushBuffer {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let _: () = msg![env; layer display];
}

- (())setupView { }
- (())endDrawing { }

- (bool)isOpaque {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer isOpaque]
}
- (())setOpaque:(bool)opaque {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer setOpaque:opaque]
}

- (CGFloat)alpha {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer opacity]
}
- (())setAlpha:(CGFloat)alpha {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer setOpacity:alpha]
}

// This is the layer's property, also when an app sets it there: MonoGame does,
// and asks the view for the size to draw in.
// https://developer.apple.com/documentation/uikit/uiview/contentscalefactor
- (CGFloat)contentScaleFactor {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer contentsScale]
}
- (())setContentScaleFactor:(CGFloat)scale {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer setContentsScale:scale]
}

- (id)backgroundColor {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let cg_color: CGColorRef = msg![env; layer backgroundColor];
    msg_class![env; UIColor colorWithCGColor:cg_color]
}
- (())setBackgroundColor:(id)color {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;

    if color != nil {
        let pattern_image = super::ui_color::get_pattern_image(&env.objc, color);
        if pattern_image != nil {
            let cg_image: id = msg![env; pattern_image CGImage];
            crate::frameworks::core_animation::ca_layer::set_background_pattern_cg_image(
                env, layer, cg_image,
            );
            let clear: CGColorRef = nil;
            () = msg![env; layer setBackgroundColor:clear];
            return;
        }
    }

    let cg_color: CGColorRef = if color != nil { msg![env; color CGColor] } else { nil };
    () = msg![env; layer setBackgroundColor:cg_color];
}

// Some apps (notably Google Mobile 0.1.337) call -setLineBreakMode: on plain
// UIView subclasses that contain a UILabel, expecting the view to proxy the
// call. UIKit itself silently ignored this on iOS 2.x, so we mirror that by
// making UIView accept (and discard) the call.
- (())setLineBreakMode:(i32)_mode { }
- (i32)lineBreakMode { 0 }
// Same treatment for a couple of other label-style setters that iOS 2.x apps
// sometimes invoke on container views.
- (())setTextAlignment:(i32)_align { }
- (i32)textAlignment { 0 }

- (())setNeedsDisplay {
    if view_draws(env, this) {
        let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
        () = msg![env; layer setNeedsDisplay];
    }
}

- (())setNeedsDisplayInRect:(CGRect)invalid_rect {
    if view_draws(env, this) {
        let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
        () = msg![env; layer setNeedsDisplayInRect:invalid_rect];
    }
}

- (CGRect)bounds {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer bounds]
}
- (())setBounds:(CGRect)bounds {
    rotation_diag_eagl_view(env, this, "setBounds: (before)");
    let mut bounds = touchhle_cocos_sanitize_rect(bounds);

    if crate::env_flag_cached!("TOUCHHLE_FORCE_LANDSCAPE_VIEW_BOUNDS") {
        let view_class: Class = msg![env; this class];
        let class_name = env.objc.get_class_name(view_class).to_owned();
        if class_name == "UIWindow" || class_name.contains("EAGLView") {
            let w = bounds.size.width.round() as i32;
            let h = bounds.size.height.round() as i32;
            if (w == 320 && (h == 460 || h == 480)) || (w == 0 && h == 0) {
                log!(
                    "TOUCHHLE_FORCE_LANDSCAPE_VIEW_BOUNDS=1: coercing setBounds for {} {:?} from {:?} to 480x320",
                    class_name,
                    this,
                    bounds
                );
                bounds = CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: 480.0,
                        height: 320.0,
                    },
                };
            }
        }
    }

    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let old_bounds: CGRect = msg![env; layer bounds];
    () = msg![env; layer setBounds:bounds];
    if bounds != old_bounds {
        set_needs_layout(env, this);
    }
    resize_subviews_with_old_size(env, this, old_bounds.size);
    rotation_diag_eagl_view(env, this, "setBounds: (after)");
}
- (CGPoint)center {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer position]
}
- (())setCenter:(CGPoint)center {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer setPosition:center]
}
- (CGRect)frame {
    // ULTRAHLE_MINIONJUMP_FRAME_BEGIN
    if ultrahle_minionjump_force_landscape_ccglview(env, this) {
        return touchhle_cocos_landscape_rect(env);
    }
    // ULTRAHLE_MINIONJUMP_FRAME_END

    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer frame]
}
- (())setFrame:(CGRect)frame {
    rotation_diag_eagl_view(env, this, "setFrame: (before)");
    // ULTRAHLE_MINIONJUMP_SETFRAME_BEGIN
    let frame = if ultrahle_minionjump_force_landscape_ccglview(env, this) {
        touchhle_cocos_landscape_rect(env)
    } else {
        frame
    };
    // ULTRAHLE_MINIONJUMP_SETFRAME_END

    let mut frame = touchhle_cocos_sanitize_rect(frame);

    if crate::env_flag_cached!("TOUCHHLE_FORCE_LANDSCAPE_VIEW_BOUNDS") {
        let view_class: Class = msg![env; this class];
        let class_name = env.objc.get_class_name(view_class).to_owned();
        if class_name == "UIWindow" || class_name.contains("EAGLView") {
            let w = frame.size.width.round() as i32;
            let h = frame.size.height.round() as i32;
            if (w == 320 && (h == 460 || h == 480)) || (w == 0 && h == 0) {
                log!(
                    "TOUCHHLE_FORCE_LANDSCAPE_VIEW_BOUNDS=1: coercing setFrame for {} {:?} from {:?} to 480x320",
                    class_name,
                    this,
                    frame
                );
                frame = CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: 480.0,
                        height: 320.0,
                    },
                };
            }
        }
    }

    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let old_bounds: CGRect = msg![env; layer bounds];
    () = msg![env; layer setFrame:frame];
    let bounds: CGRect = msg![env; layer bounds];
    if bounds != old_bounds {
        set_needs_layout(env, this);
    }
    resize_subviews_with_old_size(env, this, old_bounds.size);
    rotation_diag_eagl_view(env, this, "setFrame: (after)");
}
- (CGAffineTransform)transform {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    msg![env; layer affineTransform]
}
- (())setTransform:(CGAffineTransform)transform {
    rotation_diag_eagl_view(env, this, "setTransform: (before)");
    if let Some((center, bounds)) = super::ui_orientation::replaced_geometry(env, this) {
        // The app rotates the view itself.
        if transform.b != 0.0 {
            env.objc.borrow_mut::<UIViewHostObject>(this).interface_rotation = None;
            () = msg![env; this setBounds:bounds];
            () = msg![env; this setCenter:center];
        }
    }
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    () = msg![env; layer setAffineTransform:transform];
    rotation_diag_eagl_view(env, this, "setTransform: (after)");
}

- (bool)clearsContextBeforeDrawing { env.objc.borrow::<UIViewHostObject>(this).clears_context_before_drawing }
- (())setClearsContextBeforeDrawing:(bool)v { env.objc.borrow_mut::<UIViewHostObject>(this).clears_context_before_drawing = v; }

- (())drawRect:(CGRect)_rect { }

- (())drawLayer:(id)layer inContext:(CGContextRef)context {
    // CALayer already translated the context by the bounds origin.
    let bounds: CGRect = msg![env; layer bounds];

    if env.objc.borrow::<UIViewHostObject>(this).clears_context_before_drawing {
        CGContextClearRect(env, context, bounds);
    }
    UIGraphicsPushContext(env, context);
    () = msg![env; this drawRect:bounds];
    UIGraphicsPopContext(env);
}

- (bool)pointInside:(CGPoint)point withEvent:(id)_event {
    let layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let inside: bool = msg![env; layer containsPoint:point];
    if inside { return true; }

    if touchhle_cocos_should_fuzz_hit_testing(env, this) {
        let bounds: CGRect = msg![env; this bounds];
        // PERF: parsed once; this runs for every fuzzy hit test.
        static SLOP: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
        let inset = *SLOP.get_or_init(|| {
            std::env::var("TOUCHHLE_COCOS_HITTEST_SLOP")
                .ok()
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(12.0)
        });
        return point.x >= bounds.origin.x - inset
            && point.y >= bounds.origin.y - inset
            && point.x <= bounds.origin.x + bounds.size.width + inset
            && point.y <= bounds.origin.y + bounds.size.height + inset;
    }

    false
}

- (bool)isUncontrolled {
    env.objc.borrow::<UIViewHostObject>(this).is_uncontrolled
}

- (id)hitTest:(CGPoint)point withEvent:(id)event {
    let is_inside: bool = msg![env; this pointInside:point withEvent:event];
    let subviews = env.objc.borrow::<UIViewHostObject>(this).subviews.clone();

    for subview in subviews.into_iter().rev() {
        let hidden: bool = msg![env; subview isHidden];
        let alpha: CGFloat = msg![env; subview alpha];
        let interactible: bool = msg![env; subview isUserInteractionEnabled];
        if hidden || alpha < 0.01 || !interactible { continue; }

        let sub_point: CGPoint = msg![env; subview convertPoint:point fromView:this];
        let subview_hit: id = msg![env; subview hitTest:sub_point withEvent:event];
        if subview_hit != nil { return subview_hit; }
    }

    if is_inside && !env.objc.is_inert_object(this, &env.mem) { this } else { nil }
}

- (bool)endEditing:(bool)force {
    if !force { return false; }
    let responder: id = env.framework_state.uikit.ui_responder.first_responder;
    let class = msg![env; responder class];
    let ui_text_field_class = env.objc.get_known_class("UITextField", &mut env.mem);

    if responder != nil && env.objc.class_is_subclass_of(class, ui_text_field_class) {
        let mut to_find = responder;
        while to_find != nil {
            if to_find == this { return msg![env; responder resignFirstResponder]; }
            to_find = msg![env; to_find superview];
        }
    }
    false
}

- (id)nextResponder {
    let host_object = env.objc.borrow::<UIViewHostObject>(this);
    if host_object.view_controller != nil { host_object.view_controller } else { host_object.superview }
}

- (CGPoint)convertPoint:(CGPoint)point fromView:(id)other {
    if other == nil {
        let window: id = msg![env; this window];
        if window == nil { return point; }
        return msg![env; this convertPoint:point fromView:window]
    }

    let view_class: id = msg_class![env; UIView class];
    let is_view: bool = msg![env; other isKindOfClass:view_class];
    let actual_other = if is_view { other } else {
        let mut found_view = nil;
        if let Some(sel_view) = env.objc.lookup_selector("view") {
            let responds: bool = msg![env; other respondsToSelector:sel_view];
            if responds { found_view = msg![env; other view]; }
        }
        found_view
    };

    if actual_other == nil { return point; }

    let this_layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let other_layer = env.objc.borrow::<UIViewHostObject>(actual_other).layer;
    msg![env; this_layer convertPoint:point fromLayer:other_layer]
}

- (CGPoint)convertPoint:(CGPoint)point toView:(id)other {
    if other == nil {
        let window: id = msg![env; this window];
        if window == nil { return point; }
        return msg![env; this convertPoint:point toView:window]
    }

    let view_class: id = msg_class![env; UIView class];
    let is_view: bool = msg![env; other isKindOfClass:view_class];
    let actual_other = if is_view { other } else {
        let mut found_view = nil;
        if let Some(sel_view) = env.objc.lookup_selector("view") {
            let responds: bool = msg![env; other respondsToSelector:sel_view];
            if responds { found_view = msg![env; other view]; }
        }
        found_view
    };

    if actual_other == nil { return point; }

    let this_layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let other_layer = env.objc.borrow::<UIViewHostObject>(actual_other).layer;
    msg![env; this_layer convertPoint:point toLayer:other_layer]
}

- (CGRect)convertRect:(CGRect)rect fromView:(id)other {
    if other == nil {
        let window: id = msg![env; this window];
        if window == nil { return rect; }
        return msg![env; this convertRect:rect fromView:window]
    }

    let view_class: id = msg_class![env; UIView class];
    let is_view: bool = msg![env; other isKindOfClass:view_class];
    let actual_other = if is_view { other } else {
        let mut found_view = nil;
        if let Some(sel_view) = env.objc.lookup_selector("view") {
            let responds: bool = msg![env; other respondsToSelector:sel_view];
            if responds { found_view = msg![env; other view]; }
        }
        found_view
    };

    if actual_other == nil { return rect; }

    let this_layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let other_layer = env.objc.borrow::<UIViewHostObject>(actual_other).layer;
    msg![env; this_layer convertRect:rect fromLayer:other_layer]
}

- (CGRect)convertRect:(CGRect)rect toView:(id)other {
    if other == nil {
        let window: id = msg![env; this window];
        if window == nil { return rect; }
        return msg![env; this convertRect:rect toView:window]
    }

    let view_class: id = msg_class![env; UIView class];
    let is_view: bool = msg![env; other isKindOfClass:view_class];
    let actual_other = if is_view { other } else {
        let mut found_view = nil;
        if let Some(sel_view) = env.objc.lookup_selector("view") {
            let responds: bool = msg![env; other respondsToSelector:sel_view];
            if responds { found_view = msg![env; other view]; }
        }
        found_view
    };

    if actual_other == nil { return rect; }

    let this_layer = env.objc.borrow::<UIViewHostObject>(this).layer;
    let other_layer = env.objc.borrow::<UIViewHostObject>(actual_other).layer;
    msg![env; this_layer convertRect:rect toLayer:other_layer]
}

- (id)traitCollection {
    let window: id = msg![env; this window];
    let screen: id = if window == nil {
        msg_class![env; UIScreen mainScreen]
    } else {
        msg![env; window screen]
    };
    msg![env; screen traitCollection]
}

- (CGSize)sizeThatFits:(CGSize)size { size }

- (())sizeToFit {
    let bounds: CGRect = msg![env; this bounds];
    let size: CGSize = bounds.size;
    let new_size: CGSize = msg![env; this sizeThatFits:size];
    () = msg![env; this setBounds:(CGRect { origin: CGPoint::default(), size: new_size })];
}

// `- (void)setNeedsUpdateOfHomeIndicatorAutoHidden` (iOS 11+)
//
// Asks UIKit to re-evaluate whether the home indicator should be hidden. The
// emulator draws no home indicator, so there is nothing to re-evaluate; the
// call is accepted instead of hitting the "does not respond" path.
- (())setNeedsUpdateOfHomeIndicatorAutoHidden {
}
@end

// Legacy transition container. Like transitionFromView:toView: above,
// perform the hierarchy change synchronously without a visual effect.
// https://github.com/MP0w/iOS-Headers/blob/master/iOS6.0/Frameworks/UIKit/UITransitionView.h
@implementation UITransitionView: UIView

- (bool)transition:(i32)kind toView:(id)to {
    let from: id = env.objc.borrow::<UIViewHostObject>(this)
        .subviews.last().copied().unwrap_or(nil);
    msg![env; this transition:kind fromView:from toView:to]
}

- (bool)transition:(i32)kind fromView:(id)from toView:(id)to {
    msg![env; this transition:kind fromView:from toView:to removeFromView:true]
}

- (bool)transition:(i32)_kind fromView:(id)from toView:(id)to removeFromView:(bool)remove {
    if from != to {
        if to != nil {
            () = msg![env; this addSubview:to];
        }
        if remove && from != nil {
            () = msg![env; from removeFromSuperview];
        }
    }
    true
}

- (f64)durationForTransition:(i32)_kind {
    0.0
}

@end

};

// MARK: - Block-invocation helpers
//
// Apple Blocks ABI: a block is a guest pointer to a `Block_layout`
// struct whose `invoke` field lives at byte offset 12 on 32-bit ARM
// (after `isa` at +0, `flags` at +4, `reserved` at +8). `invoke` is a
// function whose first argument is the block pointer itself; any
// additional arguments come after.
//
// References:
// - Apple [Block Implementation Specification](https://clang.llvm.org/docs/Block-ABI-Apple.html)

const BLOCK_INVOKE_OFFSET: u32 = 12;

/// Invoke a block whose underlying function signature is `void (^)(void)`.
fn invoke_void_block(env: &mut Environment, block: MutPtr<()>) {
    if block.is_null() {
        return;
    }
    let invoke_ptr_addr: MutPtr<u32> =
        crate::mem::Ptr::from_bits(block.to_bits() + BLOCK_INVOKE_OFFSET);
    let invoke_addr: u32 = env.mem.read(invoke_ptr_addr);
    if invoke_addr == 0 {
        log!(
            "Warning: invoke_void_block: block at {:?} has NULL invoke pointer; skipping.",
            block
        );
        return;
    }
    let func = crate::abi::GuestFunction::from_addr_with_thumb_bit(invoke_addr);
    let block_arg: crate::mem::ConstVoidPtr =
        crate::mem::Ptr::from_bits(block.to_bits()).cast_const();
    use crate::abi::CallFromHost;
    <crate::abi::GuestFunction as CallFromHost<(), (crate::mem::ConstVoidPtr,)>>::call_from_host(
        &func,
        env,
        (block_arg,),
    );
}

/// Invoke a block whose signature is `void (^)(BOOL finished)`.
fn invoke_bool_block(env: &mut Environment, block: MutPtr<()>, arg: bool) {
    if block.is_null() {
        return;
    }
    let invoke_ptr_addr: MutPtr<u32> =
        crate::mem::Ptr::from_bits(block.to_bits() + BLOCK_INVOKE_OFFSET);
    let invoke_addr: u32 = env.mem.read(invoke_ptr_addr);
    if invoke_addr == 0 {
        log!(
            "Warning: invoke_bool_block: block at {:?} has NULL invoke pointer; skipping.",
            block
        );
        return;
    }
    let func = crate::abi::GuestFunction::from_addr_with_thumb_bit(invoke_addr);
    let block_arg: crate::mem::ConstVoidPtr =
        crate::mem::Ptr::from_bits(block.to_bits()).cast_const();
    use crate::abi::CallFromHost;
    <crate::abi::GuestFunction as CallFromHost<(), (crate::mem::ConstVoidPtr, bool)>>::call_from_host(
        &func, env, (block_arg, arg),
    );
}

#[cfg(test)]
mod autoresize_tests {
    use super::autoresize_axis;

    #[test]
    fn flexible_size_absorbs_the_whole_change() {
        // A 320x460 view filling its portrait superview, rotated to landscape.
        assert_eq!(
            autoresize_axis(0.0, 320.0, 320.0, 480.0, (false, true, false)),
            (0.0, 480.0)
        );
        assert_eq!(
            autoresize_axis(0.0, 460.0, 460.0, 320.0, (false, true, false)),
            (0.0, 320.0)
        );
    }

    #[test]
    fn change_is_split_in_proportion_to_flexible_parts() {
        // Flexible margins keep a 100-wide view centred.
        assert_eq!(
            autoresize_axis(110.0, 100.0, 320.0, 480.0, (true, false, true)),
            (190.0, 100.0)
        );
        // A fixed view with a flexible leading margin stays pinned right.
        assert_eq!(
            autoresize_axis(220.0, 100.0, 320.0, 480.0, (true, false, false)),
            (380.0, 100.0)
        );
        // Zero-length flexible parts share the change evenly.
        assert_eq!(
            autoresize_axis(0.0, 0.0, 0.0, 100.0, (true, true, true)),
            (100.0 / 3.0, 100.0 / 3.0)
        );
        assert_eq!(
            autoresize_axis(5.0, 10.0, 20.0, 40.0, (false, false, false)),
            (5.0, 10.0)
        );
    }
}
