/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIViewController`.
//!
//! Resources:
//! - [View Controller Programming Guide for iOS (Legacy)](https://developer.apple.com/library/archive/documentation/WindowsViews/Conceptual/ViewControllerPGforiOSLegacy/BasicViewControllers/BasicViewControllers.html)

use crate::frameworks::core_graphics::{CGFloat, CGRect, CGSize};
use crate::frameworks::foundation::ns_objc_runtime::NSStringFromClass;
use crate::frameworks::foundation::ns_string::{from_rust_string, get_static_str, to_rust_string};
use crate::frameworks::foundation::NSUInteger;
use crate::frameworks::uikit::ui_application::{UIInterfaceOrientation, UIInterfaceOrientationPortrait};
use super::ui_orientation;
use crate::frameworks::uikit::ui_view::set_view_controller;
use crate::objc::{
    autorelease, id, msg, msg_class, msg_super, nil, objc_classes, release, retain, Class,
    ClassExports, HostObject, NSZonePtr,
};
use crate::Environment;

pub mod ui_navigation_controller;

pub type UIModalTransitionStyle = i32;
pub type UIModalPresentationStyle = i32;

fn invoke_void_block(env: &mut Environment, block: id) {
    if block == nil {
        return;
    }
    let invoke_addr: u32 = env.mem.read(block.cast::<u32>() + 3u32);
    if invoke_addr == 0 {
        log!(
            "Warning: UIViewController completion block {:?} has NULL invoke pointer; skipping.",
            block
        );
        return;
    }
    use crate::abi::{CallFromHost, GuestFunction};
    let invoke = GuestFunction::from_addr_with_thumb_bit(invoke_addr);
    let _: () = invoke.call_from_host(env, (block,));
}

#[derive(Default)]
pub(crate) struct UIViewControllerHostObject {
    /// The root view.
    /// `UIView*`
    view: id,
    /// Nib name to be used at the load
    /// of the root view, may be nil.
    /// `NSString*`
    nib_name: id,
    /// Bundle to be used for load
    /// of the nib by name, may be nil.
    /// `NSBundle*`
    bundle: id,
    title: id,                  // Для хранения строки заголовка
    parent_view_controller: id, // Для связи с родительским VC
    navigation_controller: id,  // Для фикса ошибки "does not respond to selector"
    /// Currently presented modal view controller (retained), or `nil`.
    /// `UIViewController*`
    presented_view_controller: id,
    /// View controller that is presenting `self` modally (non-retained
    /// back-pointer), or `nil`.
    /// `UIViewController*`
    presenting_view_controller: id,
    /// Lazily-created `UINavigationItem` returned by `-navigationItem`.
    /// Retained while it lives in this slot.
    navigation_item: id,
    /// `UIRefreshControl*` from the iOS 6 `-refreshControl` property, or
    /// `nil`. Stored for round-tripping only: pull-to-refresh gestures are
    /// not simulated, so the control never fires.
    refresh_control: id,
    /// `-hidesBottomBarWhenPushed` flag, stored for round-tripping.
    hides_bottom_bar_when_pushed: bool,
    /// Lazily-created `UITabBarItem` returned by `-tabBarItem`, or `nil`.
    /// Retained while it lives in this slot.
    tab_bar_item: id,
    // ---------------------------
    modal_transition_style: UIModalTransitionStyle,
    modal_presentation_style: UIModalPresentationStyle,
    editing: bool,
    wants_full_screen_layout: bool,
    is_being_presented: bool,
    is_being_dismissed: bool,
    /// When non-empty, the path (relative to the bundle resource path)
    /// at which the storyboardc directory lives. Storyboard-instantiated
    /// view controllers store the path so `-loadView` knows to load the
    /// view nib from inside the storyboardc.
    pub(crate) storyboard_view_nib_dir: String,
    /// Back-pointer to the `UIStoryboard*` that produced this view
    /// controller (retained). `nil` when the VC was instantiated outside
    /// of a storyboard.
    pub(crate) storyboard: id,
    segue_templates: id,
    children: Vec<id>,
    view_nib_external_objects: id,
    /// The view that was archived together with the controller, if any
    /// (retained). `-loadView` uses it.
    archived_view: id,
    /// Backing store for `extendedLayoutIncludesOpaqueBars` (default `false`,
    /// matching UIKit). See
    /// <https://developer.apple.com/documentation/uikit/uiviewcontroller/1621515-extendedlayoutincludesopaquebars>.
    extended_layout_includes_opaque_bars: bool,
    /// Backing store for `edgesForExtendedLayout` (default
    /// `UIRectEdgeAll` = 0xF on iOS 7+). See
    /// <https://developer.apple.com/documentation/uikit/uiviewcontroller/1621515-edgesforextendedlayout>.
    edges_for_extended_layout: NSUInteger,
    /// Non-retained delegate for the game-side `-mDelegate`/`-setMDelegate:`
    /// pair (see the Rockstar account hooks below).
    m_delegate: id,
}
impl HostObject for UIViewControllerHostObject {}

pub(super) fn loaded_view(env: &Environment, controller: id) -> id {
    env.objc.borrow::<UIViewControllerHostObject>(controller).view
}

/// Whether `-loadView` has a view from the archive of the controller itself.
pub(in crate::frameworks) fn has_archived_view(env: &Environment, controller: id) -> bool {
    env.objc
        .borrow::<UIViewControllerHostObject>(controller)
        .archived_view
        != nil
}

pub(super) fn is_presenting(env: &Environment, controller: id) -> bool {
    env.objc.borrow::<UIViewControllerHostObject>(controller).is_being_presented
}

pub(super) fn is_legacy_root(env: &Environment, controller: id) -> bool {
    let host = env.objc.borrow::<UIViewControllerHostObject>(controller);
    host.parent_view_controller == nil && host.presenting_view_controller == nil
}

fn is_full_screen(style: UIModalPresentationStyle) -> bool {
    matches!(style, 0 | 5) // FullScreen and OverFullScreen.
}

pub(super) fn top_full_screen_controller(env: &Environment, window: id, root: id) -> id {
    let mut top = root;
    let mut presenter = root;
    while presenter != nil {
        let presented = env.objc.borrow::<UIViewControllerHostObject>(presenter).presented_view_controller;
        if presented == nil || presented == presenter {
            break;
        }
        let host = env.objc.borrow::<UIViewControllerHostObject>(presented);
        if is_full_screen(host.modal_presentation_style) && host.view != nil
            && env.objc.borrow::<super::ui_view::UIViewHostObject>(host.view).superview == window
        {
            top = presented;
        }
        presenter = presented;
    }
    top
}

// Apple's UIRectEdgeAll = UIRectEdgeTop|UIRectEdgeLeft|UIRectEdgeBottom|UIRectEdgeRight = 15
const UI_RECT_EDGE_ALL: NSUInteger = 15;

/// The view that view-geometry messages forwarded from the controller should
/// act on. Returns [nil] when the controller has no usable view, and never
/// returns the controller itself (which would recurse).
fn geometry_target_view(env: &mut Environment, this: id) -> id {
    let view: id = msg![env; this view];
    if view == this {
        nil
    } else {
        view
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIViewController: UIResponder

+ (id)allocWithZone:(NSZonePtr)_zone {
    let mut host_object = Box::<UIViewControllerHostObject>::default();
    host_object.edges_for_extended_layout = UI_RECT_EDGE_ALL;
    host_object.tab_bar_item = crate::objc::nil;
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())attemptRotationToDeviceOrientation {
    ui_orientation::rotate_to_device(env);
}

- (id)navigationController {
    env.objc.borrow::<UIViewControllerHostObject>(this).navigation_controller
}

- (id)refreshControl {
    env.objc.borrow::<UIViewControllerHostObject>(this).refresh_control
}

- (())setRefreshControl:(id)refresh_control {
    let old = std::mem::replace(
        &mut env.objc.borrow_mut::<UIViewControllerHostObject>(this).refresh_control,
        refresh_control,
    );
    if refresh_control != nil {
        retain(env, refresh_control);
    }
    if old != nil {
        release(env, old);
    }
}

- (id)parentViewController {
    env.objc.borrow::<UIViewControllerHostObject>(this).parent_view_controller
}

- (id)initWithNibName:(id)nib_name // NSString *
               bundle:(id)bundle { // NSBundle *
    if nib_name != nil {
        retain(env, nib_name);
    }
    if bundle != nil {
        retain(env, bundle);
    }

    log_dbg!("[(UIViewController*){:?} initWithNibName:{:?} bundle:{:?}]", this, nib_name, bundle);

    env.objc.borrow_mut::<UIViewControllerHostObject>(this).nib_name = nib_name;
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).bundle = bundle;
    this
}

- (id)initWithCoder:(id)coder {
    let key_ns_string = get_static_str(env, "UIView");
    let view: id = msg![env; coder decodeObjectForKey:key_ns_string];
    // A view that is archived in the controller counts as not loaded until it
    // is first needed, so that -viewDidLoad is called for it as well.
    // https://developer.apple.com/documentation/uikit/uiviewcontroller/viewdidload()
    let placeholder = env.objc.get_known_class("UIStoryboardPlaceholder", &mut env.mem);
    if msg![env; view isKindOfClass:placeholder] {
        () = msg![env; this setView:view];
    } else {
        retain(env, view);
        env.objc.borrow_mut::<UIViewControllerHostObject>(this).archived_view = view;
    }

    // Документация Apple: "When instantiating a view controller from a
    // storyboard/nib,
    // iOS initializes the new view controller by calling its initWithCoder:
    // method instead of this method
    // and sets the nibName property to a nib file stored inside the
    // storyboard."
    let nib_name_key = get_static_str(env, "UINibName");
    let mut nib_name: id = msg![env; coder decodeObjectForKey:nib_name_key];

    // В старых рантаймах/сторибордах ключ может быть другим
    if nib_name == nil {
        let sb_name_key = get_static_str(env, "UIStoryboardName");
        nib_name = msg![env; coder decodeObjectForKey:sb_name_key];
    }

    if nib_name != nil {
        retain(env, nib_name);
        let host_obj = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
        let old_nib_name = host_obj.nib_name;
        host_obj.nib_name = nib_name;
        release(env, old_nib_name);
    }

    let bundle_key = get_static_str(env, "UIBundleName");
    let bundle: id = msg![env; coder decodeObjectForKey:bundle_key];
    if bundle != nil {
        retain(env, bundle);
        let host_obj = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
        let old_bundle = host_obj.bundle;
        host_obj.bundle = bundle;
        release(env, old_bundle);
    }

    let key = get_static_str(env, "UINavigationItem");
    let item: id = msg![env; coder decodeObjectForKey:key];
    if item != nil {
        retain(env, item);
        let host = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
        let old = std::mem::replace(&mut host.navigation_item, item);
        release(env, old);
    }
    let key = get_static_str(env, "UITitle");
    let title: id = msg![env; coder decodeObjectForKey:key];
    if title != nil { () = msg![env; this setTitle:title]; }

    // View controllers inside a UITabBarController archive their tab item.
    let tab_bar_item_key = get_static_str(env, "UITabBarItem");
    let tab_bar_item: id = msg![env; coder decodeObjectForKey:tab_bar_item_key];
    if tab_bar_item != nil {
        () = msg![env; this setTabBarItem:tab_bar_item];
    }

    let key = get_static_str(env, "UIStoryboardSegueTemplates");
    let templates: id = msg![env; coder decodeObjectForKey:key];
    let count: NSUInteger = msg![env; templates count];
    for index in 0..count {
        let template: id = msg![env; templates objectAtIndex:index];
        () = msg![env; template setViewController:this];
    }
    let key = get_static_str(env, "UIExternalObjectsTableForViewLoading");
    let external_objects: id = msg![env; coder decodeObjectForKey:key];
    retain(env, templates);
    retain(env, external_objects);
    let host = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
    host.segue_templates = templates;
    host.view_nib_external_objects = external_objects;

    this
}

- (())dealloc {
    let (view, nib_name, bundle, title, presented, storyboard) = {
        let h = env.objc.borrow::<UIViewControllerHostObject>(this);
        (h.view, h.nib_name, h.bundle, h.title, h.presented_view_controller, h.storyboard)
    };
    if view != nil { release(env, view); }
    if nib_name != nil { release(env, nib_name); }
    if bundle != nil { release(env, bundle); }
    if title != nil { release(env, title); }
    if presented != nil {
        let presented_host = env.objc.borrow_mut::<UIViewControllerHostObject>(presented);
        if presented_host.presenting_view_controller == this {
            presented_host.presenting_view_controller = nil;
        }
        release(env, presented);
    }
    // presenting_view_controller is a non-retained back-pointer; do not
    // release.
    let (navigation_item, refresh_control, tab_bar_item) = {
        let h = env.objc.borrow::<UIViewControllerHostObject>(this);
        (h.navigation_item, h.refresh_control, h.tab_bar_item)
    };
    if navigation_item != nil { release(env, navigation_item); }
    if refresh_control != nil { release(env, refresh_control); }
    if tab_bar_item != nil { release(env, tab_bar_item); }
    if storyboard != nil { release(env, storyboard); }
    let host = env.objc.borrow::<UIViewControllerHostObject>(this);
    let (templates, external_objects) = (host.segue_templates, host.view_nib_external_objects);
    let archived_view = host.archived_view;
    let count: NSUInteger = msg![env; templates count];
    for index in 0..count {
        let template: id = msg![env; templates objectAtIndex:index];
        () = msg![env; template setViewController:nil];
    }
    release(env, templates);
    release(env, external_objects);
    release(env, archived_view);
    let children = std::mem::take(&mut env.objc.borrow_mut::<UIViewControllerHostObject>(this).children);
    for child in children {
        env.objc.borrow_mut::<UIViewControllerHostObject>(child).parent_view_controller = nil;
        release(env, child);
    }

    env.objc.dealloc_object(this, &mut env.mem);
}

- (())setParentViewController:(id)parent {
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).parent_view_controller = parent;
}

- (())setNavigationController:(id)nav_controller {
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).navigation_controller = nav_controller;
}

- (())loadView {
    let archived_view = env.objc.borrow::<UIViewControllerHostObject>(this).archived_view;
    if archived_view != nil {
        () = msg![env; this setView:archived_view];
        return;
    }

    // В этот момент msg![env; this nibName] уже резолвит и применяет правила
    // поиска (см. метод nibName ниже)
    let nib_name: id = msg![env; this nibName];

    let mut bundle: id = msg![env; this nibBundle];
    if bundle == nil {
        bundle = msg_class![env; NSBundle mainBundle];
    }

    // For storyboard-instantiated view controllers, the view nib lives
    // inside the storyboardc directory rather than at the bundle root.
    // Construct the full bundle-relative path before handing it off to
    // `+[UINib nibWithNibName:bundle:]` so its normal resource search
    // picks the right file.
    let storyboard_dir = env
        .objc
        .borrow::<UIViewControllerHostObject>(this)
        .storyboard_view_nib_dir
        .clone();
    let external_objects = env.objc.borrow::<UIViewControllerHostObject>(this).view_nib_external_objects;
    let options: id = if external_objects == nil {
        nil
    } else {
        let key = get_static_str(env, crate::frameworks::uikit::ui_nib::UINibProxiedObjectsKey);
        msg_class![env; NSDictionary dictionaryWithObject:external_objects forKey:key]
    };
    if !storyboard_dir.is_empty() && nib_name != nil {
        let nib_name_rust = to_rust_string(env, nib_name).into_owned();
        // The compiled storyboardc stores per-device variants of the view
        // nib as `<name>~iphone.nib` / `<name>~ipad.nib` next to the
        // universal `<name>.nib`. Probe both — `+[UINib
        // nibWithNibName:bundle:]` goes through NSBundle which only
        // automatically applies device suffixes at the bundle root, not
        // for files nested inside storyboardc subdirectories.
        let device_suffix = match env.options.device_family {
            Some(df) if df.is_ipad() => "~ipad",
            Some(_) => "~iphone",
            None => "",
        };
        let mut candidates: Vec<String> = Vec::new();
        if !nib_name_rust.starts_with(&storyboard_dir) {
            candidates.push(format!(
                "{}/{}{}",
                storyboard_dir, nib_name_rust, device_suffix,
            ));
            candidates.push(format!("{}/{}", storyboard_dir, nib_name_rust));
        } else {
            candidates.push(nib_name_rust.clone());
        }
        for candidate in &candidates {
            let candidate_ns = from_rust_string(env, candidate.clone());
            let nib: id = msg_class![env; UINib nibWithNibName:candidate_ns bundle:bundle];
            release(env, candidate_ns);
            if nib != nil {
                () = msg![env; nib instantiateWithOwner:this options:options];
                if env.objc.borrow::<UIViewControllerHostObject>(this).view != nil {
                    return;
                }
            }
        }
    }

    if nib_name != nil {
        let nib: id = msg_class![env; UINib nibWithNibName:nib_name bundle:bundle];
        if nib != nil {
            () = msg![env; nib instantiateWithOwner:this options:options];

            // Если NIB загружен и outlet view инициализирован:
            if env.objc.borrow::<UIViewControllerHostObject>(this).view != nil {
                return;
            }
        }
    }

    // "If the view controller does not have an associated nib file, this method
    // creates a plain UIView object instead."
    let screen = msg_class![env; UIScreen mainScreen];
    let mut bounds: CGRect = msg![env; screen bounds];
    // The view gets the size that the interface has now, and follows its
    // superview from then on. Zenonia 4 puts such a view, for its touches, in
    // one that is already on its side.
    if ui_orientation::display_pose(env).is_landscape() && bounds.size.width < bounds.size.height {
        bounds.size = CGSize {
            width: bounds.size.height,
            height: bounds.size.width,
        };
    }

    let view = msg_class![env; UIView alloc];
    let view: id = msg![env; view initWithFrame:bounds];
    // UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight
    let mask: NSUInteger = (1 << 1) | (1 << 4);
    () = msg![env; view setAutoresizingMask:mask];
    () = msg![env; this setView:view];
    release(env, view); // setView сделает retain
}

- (())setView:(id)new_view { // UIView*
    // When loading a storyboard scene nib, the scene's outlet connection
    // for `view` sends `setView:` with a `UIStoryboardPlaceholder` rather
    // than a real `UIView`. The placeholder acts as a marker: we capture
    // the storyboardc directory it carries, but do NOT store the
    // placeholder as the actual view. Once the storyboard machinery
    // finishes wiring things up, `-view` will trigger `-loadView`, which
    // can now resolve the view nib relative to that directory.
    if new_view != nil {
        let placeholder_class = env.objc.get_known_class(
            "UIStoryboardPlaceholder",
            &mut env.mem,
        );
        let view_class: Class = msg![env; new_view class];
        if env.objc.class_is_subclass_of(view_class, placeholder_class) {
            let storyboardc_dir_ns = env
                .objc
                .borrow::<crate::frameworks::uikit::ui_storyboard
                    ::UIStoryboardPlaceholderHostObject>(new_view)
                .storyboardc_relative_dir;
            if storyboardc_dir_ns != nil {
                let dir = to_rust_string(env, storyboardc_dir_ns).into_owned();
                env.objc
                    .borrow_mut::<UIViewControllerHostObject>(this)
                    .storyboard_view_nib_dir = dir;
            }
            return;
        }
    }

    let host_obj = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
    let old_view = std::mem::replace(&mut host_obj.view, new_view);
    if old_view != nil {
        set_view_controller(env, old_view, nil);
    }
    if new_view != nil {
        set_view_controller(env, new_view, this);
    }
    if new_view != nil {
        retain(env, new_view);
    }
    // A container shows the new view from its next layout on.
    let parent = env.objc.borrow::<UIViewControllerHostObject>(this).parent_view_controller;
    if parent != nil && old_view != new_view {
        let container = env.objc.borrow::<UIViewControllerHostObject>(parent).view;
        if container != nil {
            let old_superview: id = msg![env; old_view superview];
            // A navigation controller has one more view around the page.
            let shown: bool = msg![env; old_superview isDescendantOfView:container];
            if old_superview != nil && shown {
                () = msg![env; old_superview insertSubview:new_view aboveSubview:old_view];
                () = msg![env; old_view removeFromSuperview];
            }
            () = msg![env; container setNeedsLayout];
        }
    }
    if old_view != nil {
        release(env, old_view);
    }
}

- (id)storyboard {
    let host = env.objc.borrow::<UIViewControllerHostObject>(this);
    let (storyboard, parent) = (host.storyboard, host.parent_view_controller);
    if storyboard != nil { storyboard } else { msg![env; parent storyboard] }
}

- (())setStoryboard:(id)storyboard {
    set_storyboard(env, this, storyboard);
}

- (bool)shouldPerformSegueWithIdentifier:(id)_identifier sender:(id)_sender { true }
- (())prepareForSegue:(id)_segue sender:(id)_sender {}

- (())performSegueWithIdentifier:(id)identifier sender:(id)sender {
    let templates = env.objc.borrow::<UIViewControllerHostObject>(this).segue_templates;
    let count: NSUInteger = msg![env; templates count];
    for index in 0..count {
        let template: id = msg![env; templates objectAtIndex:index];
        let name: id = msg![env; template identifier];
        if msg![env; name isEqual:identifier] {
            super::ui_storyboard::perform_template(env, template, sender, false);
            return;
        }
    }
    log!("Warning: UIViewController has no segue with identifier {:?}", identifier);
}

- (id)view {
    // Apple's UIViewController.view documentation:
    // "If you access this property and its value is currently nil, the view
    // controller automatically calls the loadView method and returns the
    // resulting view."  The view *must* be re-read from the host object after
    // -viewDidLoad runs, because subclasses (e.g. ones that build an OpenGL
    // EAGL view in -viewDidLoad) commonly call -setView: from within
    // -viewDidLoad to swap out the placeholder UIView created by -loadView.
    // If we returned the value captured before -viewDidLoad, callers would
    // hold a dangling pointer to the just-released placeholder.
    let view = env.objc.borrow::<UIViewControllerHostObject>(this).view;
    if view == nil {
        () = msg![env; this loadView];
        let templates = env.objc.borrow::<UIViewControllerHostObject>(this).segue_templates;
        if templates != nil {
            super::ui_storyboard::perform_embed_segues(env, templates);
        }
        () = msg![env; this viewDidLoad];
        env.objc.borrow::<UIViewControllerHostObject>(this).view
    } else {
        view
    }
}

// Перехватываем NIB-соединение (KVC) для свойства view
- (())setValue:(id)value forKey:(id)key {
    let key_str = to_rust_string(env, key);
    if key_str == "view" {
        () = msg![env; this setView:value];
    } else {
        () = msg_super![env; this setValue:value forKey:key];
    }
}

// Usually overridden by the application
- (())viewDidLoad {
    log_dbg!("[(UIViewController*){:?} viewDidLoad]", this);
}
- (())viewWillAppear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewWillAppear:{}]", this, animated);
}
- (())viewDidAppear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewDidAppear:{}]", this, animated);
}
- (())viewWillDisappear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewWillDisappear:{}]", this, animated);
}
- (())viewDidDisappear:(bool)animated {
    log_dbg!("[(UIViewController*){:?} viewDidDisappear:{}]", this, animated);
}

- (())setTitle:(id)title {
    let old_title = env.objc.borrow::<UIViewControllerHostObject>(this).title;
    if title != nil {
        retain(env, title);
    }
    if old_title != nil {
        release(env, old_title);
    }
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).title = title;
    let item = env.objc.borrow::<UIViewControllerHostObject>(this).navigation_item;
    if item != nil {
        () = msg![env; item setTitle:title];
    }
}

- (())setEditing:(bool)editing {
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).editing = editing;
}
- (bool)isEditing {
    env.objc.borrow::<UIViewControllerHostObject>(this).editing
}
- (bool)isBeingPresented {
    env.objc.borrow::<UIViewControllerHostObject>(this).is_being_presented
}
- (bool)isBeingDismissed {
    env.objc.borrow::<UIViewControllerHostObject>(this).is_being_dismissed
}

- (())setWantsFullScreenLayout:(bool)wants {
    // Legacy UIKit's default is NO. Containers also consider bar opacity
    // before extending the content view under their bars.
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).wants_full_screen_layout = wants;
}
- (bool)wantsFullScreenLayout {
    env.objc.borrow::<UIViewControllerHostObject>(this).wants_full_screen_layout
}
- (())setExtendedLayoutIncludesOpaqueBars:(bool)value {
    // iOS 7+ layout hint: whether the extended layout includes the area
    // behind opaque bars. touchHLE renders full-screen and does not model
    // bar opacity insets, so we faithfully store the value (for the getter)
    // but it has no layout effect.
    env.objc
        .borrow_mut::<UIViewControllerHostObject>(this)
        .extended_layout_includes_opaque_bars = value;
}
- (bool)extendedLayoutIncludesOpaqueBars {
    env.objc
        .borrow::<UIViewControllerHostObject>(this)
        .extended_layout_includes_opaque_bars
}

// =========================================================================
// MARK: - edgesForExtendedLayout (iOS 7+)
// Reference: <https://developer.apple.com/documentation/uikit/uiviewcontroller/1621515-edgesforextendedlayout>
// =========================================================================

- (())setEdgesForExtendedLayout:(NSUInteger)edges {
    // UIRectEdge bitmask: specifies which edges the view controller's view
    // should extend beneath bars (status bar, navigation bar, tab bar, toolbar).
    // touchHLE renders full-screen without system bars, so this has no visual
    // effect, but we store the value faithfully for the getter.
    env.objc
        .borrow_mut::<UIViewControllerHostObject>(this)
        .edges_for_extended_layout = edges;
}

- (NSUInteger)edgesForExtendedLayout {
    env.objc
        .borrow::<UIViewControllerHostObject>(this)
        .edges_for_extended_layout
}

- (())dismissModalViewControllerAnimated:(bool)animated {
    () = msg![env; this dismissViewControllerAnimated:animated completion:nil];
}
// Presents an MPMoviePlayerViewController modally.
// https://developer.apple.com/documentation/mediaplayer/uiviewcontroller/1619166-presentmovieplayerviewcontroller
- (())presentMoviePlayerViewControllerAnimated:(id)moviePlayerViewController {
    () = msg![env; this presentModalViewController:moviePlayerViewController animated:false];
}

// Apple's documentation: "Dismisses a movie player view controller using
// the standard movie player transition."
// https://developer.apple.com/documentation/uikit/uiviewcontroller/1619163-dismissmovieplayerviewcontroller
- (())dismissMoviePlayerViewControllerAnimated {
    () = msg![env; this dismissModalViewControllerAnimated:true];
}

- (bool)shouldAutorotateToInterfaceOrientation:(UIInterfaceOrientation)interface_orientation {
    interface_orientation == UIInterfaceOrientationPortrait
}

- (id)nextResponder {
    let view = msg![env; this view];
    let next_responder = msg![env; view superview];
    log_dbg!("[(UIView*){:?} nextResponder] => {:?}", this, next_responder);
    next_responder
}

- (id)title {
    env.objc.borrow::<UIViewControllerHostObject>(this).title
}

- (bool)isViewLoaded {
    env.objc.borrow::<UIViewControllerHostObject>(this).view != nil
}

- (id)nibName {
    let host = env.objc.borrow::<UIViewControllerHostObject>(this);
    if host.nib_name != nil {
        return host.nib_name;
    }

    // Если bundle равен nil, Apple использует [NSBundle mainBundle] для поиска
    let mut bundle: id = msg![env; this nibBundle];
    if bundle == nil {
        bundle = msg_class![env; NSBundle mainBundle];
    }

    let class: Class = msg![env; this class];
    let class_name: id = NSStringFromClass(env, class);

    let resolved = resolve_nib_name_from_class(env, bundle, class_name);
    release(env, class_name);

    if resolved != nil {
        retain(env, resolved);
        env.objc.borrow_mut::<UIViewControllerHostObject>(this).nib_name = resolved;
    }
    resolved
}

- (id)nibBundle {
    env.objc.borrow::<UIViewControllerHostObject>(this).bundle
}

- (())viewDidUnload {
    log_dbg!("[(UIViewController*){:?} viewDidUnload]", this);
}

- (())viewWillLayoutSubviews {
    log_dbg!("[(UIViewController*){:?} viewWillLayoutSubviews]", this);
}

- (())viewDidLayoutSubviews {
    log_dbg!("[(UIViewController*){:?} viewDidLayoutSubviews]", this);
}

- (())setEditing:(bool)editing animated:(bool)_animated {
    msg![env; this setEditing:editing]
}

- (id)editButtonItem {
    msg_class![env; UIBarButtonItem new]
}

- (())presentModalViewController:(id)modal_vc animated:(bool)animated {
    let modal_class_name = if modal_vc == nil {
        "<nil>".to_string()
    } else {
        let modal_class: Class = msg![env; modal_vc class];
        env.objc.get_class_name(modal_class).to_owned()
    };
    let presenter_class: Class = msg![env; this class];
    let presenter_class_name = env.objc.get_class_name(presenter_class).to_owned();
    log!(
        "[(UIViewController*){:?} {} presentModalViewController:{:?} {} animated:{}]",
        this,
        presenter_class_name,
        modal_vc,
        modal_class_name,
        animated
    );
    if modal_vc == nil || modal_vc == this {
        return;
    }
    let old_modal = env.objc.borrow::<UIViewControllerHostObject>(this)
        .presented_view_controller;
    // Do not replace a modal in the middle of its dismissal callbacks or
    // present the same modal twice. UIKit transitions are not reentrant.
    if old_modal == modal_vc || (old_modal != nil
        && env.objc.borrow::<UIViewControllerHostObject>(old_modal).is_being_dismissed)
    {
        return;
    }

    // The presenting view controller retains the presented one until it is
    // dismissed. The reverse pointer (`presenting_view_controller`) is a weak
    // back-reference per Apple's UIViewController documentation.
    retain(env, modal_vc);
    let host_obj = env.objc.borrow_mut::<UIViewControllerHostObject>(this);
    let old_modal = std::mem::replace(&mut host_obj.presented_view_controller, modal_vc);
    if old_modal != nil {
        log!(
            "WARNING: presentModalViewController: replacing existing presented vc {:?} on {:?}",
            old_modal, this
        );
        let old_view = env.objc.borrow::<UIViewControllerHostObject>(old_modal).view;
        if old_view != nil {
            () = msg![env; old_view removeFromSuperview];
        }
        let old_host = env.objc.borrow_mut::<UIViewControllerHostObject>(old_modal);
        if old_host.presenting_view_controller == this {
            old_host.presenting_view_controller = nil;
        }
        release(env, old_modal);
    }
    env.objc.borrow_mut::<UIViewControllerHostObject>(modal_vc).presenting_view_controller = this;

    // Loading the view can itself run guest callbacks that dismiss it.
    retain(env, this);
    retain(env, modal_vc);
    let still_presented = |env: &Environment| {
        env.objc.borrow::<UIViewControllerHostObject>(this)
            .presented_view_controller == modal_vc
    };
    // Trigger -loadView/-viewDidLoad if the view hasn't been instantiated yet.
    let modal_view: id = msg![env; modal_vc view];
    if !still_presented(env) {
        release(env, modal_vc);
        release(env, this);
        return;
    }
    if modal_view == nil {
        log!(
            "WARNING: presentModalViewController: modal vc {:?} has no view",
            modal_vc
        );
        release(env, modal_vc);
        release(env, this);
        return;
    }

    if modal_class_name == "AgeGateView" {
        if let Some(callback) = env.objc.lookup_selector("ageGateDidCompleted") {
            let app: id = msg_class![env; UIApplication sharedApplication];
            let delegate: id = msg![env; app delegate];
            if delegate != nil
                && env
                    .objc
                    .object_has_method_named(&env.mem, delegate, "ageGateDidCompleted")
            {
                log!("AgeGateView detected: completing age gate automatically on app delegate {:?}", delegate);
                // The app hosts its age gate in a dedicated UIWindow which it
                // makes key *before* presenting the gate. Because we complete
                // the gate synchronously instead of running the real
                // present/dismiss cycle, that helper window would otherwise
                // stay key, visible and empty on top of the game window,
                // swallowing every touch forever. Capture it first, run the
                // completion callback, then hide it and hand key back to the
                // presenter's (game) window so the UI underneath is reachable.
                let gate_window: id = msg![env; app keyWindow];
                let presenter_view: id = msg![env; this view];
                let presenter_window: id = if presenter_view != nil {
                    msg![env; presenter_view window]
                } else {
                    nil
                };
                let _: () = crate::objc::msg_send_no_type_checking(env, (delegate, callback));
                if gate_window != nil && gate_window != presenter_window {
                    () = msg![env; gate_window setHidden:true];
                    let restore: id = if presenter_window != nil {
                        presenter_window
                    } else {
                        // Fall back to the first other visible window.
                        let windows: id = msg![env; app windows];
                        let count: NSUInteger = msg![env; windows count];
                        let mut found: id = nil;
                        let mut idx: NSUInteger = 0;
                        while idx < count {
                            let candidate: id = msg![env; windows objectAtIndex:idx];
                            let hidden: bool = msg![env; candidate isHidden];
                            if !hidden && candidate != gate_window {
                                found = candidate;
                                break;
                            }
                            idx += 1;
                        }
                        found
                    };
                    if restore != nil {
                        () = msg![env; restore makeKeyWindow];
                    }
                }
                release(env, modal_vc);
                release(env, this);
                return;
            }
            log!("WARNING: UIApplication delegate is nil; cannot complete age gate");
        }
        log!("WARNING: AgeGateView callback ageGateDidCompleted is unavailable");
    }

    // Locate a window to host the modal view. Prefer the presenting view's
    // window, but if the controller isn't attached yet fall back to the app's
    // key window or, failing that, the first visible window.
    let presenter_view: id = msg![env; this view];
    let mut window: id = if presenter_view != nil {
        msg![env; presenter_view window]
    } else {
        nil
    };
    if window == nil {
        let app: id = msg_class![env; UIApplication sharedApplication];
        window = msg![env; app keyWindow];
    }
    if window == nil {
        let app: id = msg_class![env; UIApplication sharedApplication];
        let windows: id = msg![env; app windows];
        let count: NSUInteger = msg![env; windows count];
        let mut idx: NSUInteger = 0;
        while idx < count {
            let candidate: id = msg![env; windows objectAtIndex:idx];
            let hidden: bool = msg![env; candidate isHidden];
            if !hidden {
                window = candidate;
                break;
            }
            idx += 1;
        }
    }
    if window == nil {
        log!(
            "WARNING: presentModalViewController: no window found for {:?}",
            this
        );
        release(env, modal_vc);
        release(env, this);
        return;
    }
    if !still_presented(env) {
        release(env, modal_vc);
        release(env, this);
        return;
    }

    retain(env, modal_view);
    env.objc
        .borrow_mut::<UIViewControllerHostObject>(modal_vc)
        .is_being_presented = true;
    // UIKit sizes a full-screen modal to its presentation container, not to
    // the design-time frame in its nib. UIWindow applies orientation below.
    // https://developer.apple.com/library/archive/featuredarticles/ViewControllerPGforiPhoneOS/PresentingaViewController.html
    let style: UIModalPresentationStyle = msg![env; modal_vc modalPresentationStyle];
    if is_full_screen(style) {
        let mut bounds: CGRect = msg![env; window bounds];
        let fullscreen: bool = msg![env; modal_vc wantsFullScreenLayout];
        if !fullscreen {
            let inset = super::legacy::status_height(env, window);
            bounds.origin.y += inset;
            bounds.size.height = (bounds.size.height - inset).max(0.0);
        }
        () = msg![env; modal_view setFrame:bounds];
    }
    // Any guest lifecycle callback can dismiss the modal synchronously.
    // Hold the objects alive and never attach a view after its dismissal.
    'presentation: {
        if !still_presented(env) {
            break 'presentation;
        }
        if style == 0 {
            () = msg![env; this viewWillDisappear:animated];
            if !still_presented(env) {
                break 'presentation;
            }
        }
        () = msg![env; modal_vc viewWillAppear:animated];
        if !still_presented(env) {
            break 'presentation;
        }
        () = msg![env; window addSubview:modal_view];
        if !still_presented(env) {
            break 'presentation;
        }
        if is_full_screen(style) {
            ui_orientation::full_screen_presented(env, window, animated);
            if !still_presented(env) {
                break 'presentation;
            }
        }
        () = msg![env; modal_view layoutIfNeeded];
        if !still_presented(env) {
            break 'presentation;
        }
        if style == 0 {
            () = msg![env; this viewDidDisappear:animated];
            if !still_presented(env) {
                break 'presentation;
            }
        }
        () = msg![env; modal_vc viewDidAppear:animated];
        if still_presented(env) {
            crate::frameworks::uikit::ui_view::ui_web_view::retry_pending_loads_in_subtree(
                env, modal_view,
            );
        }
    }
    env.objc.borrow_mut::<UIViewControllerHostObject>(modal_vc)
        .is_being_presented = false;
    release(env, modal_view);
    release(env, modal_vc);
    release(env, this);
}

- (id)modalViewController {
    env.objc.borrow::<UIViewControllerHostObject>(this).presented_view_controller
}

- (id)presentingViewController {
    env.objc.borrow::<UIViewControllerHostObject>(this).presenting_view_controller
}

- (id)presentedViewController {
    env.objc.borrow::<UIViewControllerHostObject>(this).presented_view_controller
}

- (())presentViewController:(id)vc
                  animated:(bool)animated
                completion:(id)completion {
    () = msg![env; this presentModalViewController:vc animated:animated];
    if vc != nil {
        invoke_void_block(env, completion);
    }
}

- (())dismissViewControllerAnimated:(bool)animated
                         completion:(id)completion {
    // Apple docs: "If you call this method on the modal view controller
    // itself, it automatically forwards the message to the presenting view
    // controller."
    if env.objc.borrow::<UIViewControllerHostObject>(this).is_being_dismissed {
        return;
    }
    let presented = env
        .objc
        .borrow::<UIViewControllerHostObject>(this)
        .presented_view_controller;
    if presented == nil {
        let presenter = env
            .objc
            .borrow::<UIViewControllerHostObject>(this)
            .presenting_view_controller;
        if presenter != nil {
            () = msg![env; presenter dismissViewControllerAnimated:animated completion:completion];
            return;
        }
        log_dbg!(
            "[(UIViewController*){:?} dismissViewControllerAnimated:{}] no presented vc",
            this,
            animated
        );
        return;
    }

    // viewWillDisappear: can call an app's stopMovie method, which can
    // synchronously request dismissal of this very same controller again.
    // Keep the relationship intact for callbacks, but run teardown once.
    if env.objc.borrow::<UIViewControllerHostObject>(presented).is_being_dismissed {
        log_dbg!("Ignoring reentrant modal dismissal of {:?}", presented);
        return;
    }
    env.objc.borrow_mut::<UIViewControllerHostObject>(presented).is_being_dismissed = true;
    retain(env, this);
    () = msg![env; presented viewWillDisappear:animated];
    let style: UIModalPresentationStyle = msg![env; presented modalPresentationStyle];
    if style == 0 {
        () = msg![env; this viewWillAppear:animated];
    }

    let presented_view: id = msg![env; presented view];
    let window: id = msg![env; presented_view window];
    if presented_view != nil {
        () = msg![env; presented_view removeFromSuperview];
    }

    env.objc
        .borrow_mut::<UIViewControllerHostObject>(presented)
        .presenting_view_controller = nil;
    env.objc
        .borrow_mut::<UIViewControllerHostObject>(this)
        .presented_view_controller = nil;
    // Clear both links before callbacks can present another controller.
    () = msg![env; presented viewDidDisappear:animated];
    if style == 0 {
        () = msg![env; this viewDidAppear:animated];
    }
    env.objc.borrow_mut::<UIViewControllerHostObject>(presented).is_being_dismissed = false;
    release(env, presented);
    ui_orientation::controller_attached(env, window);
    invoke_void_block(env, completion);
    release(env, this);
}

// Apple docs: The style used to transition the receiver's modal view controller
// (its modalViewController property) to the screen.
- (UIModalTransitionStyle)modalTransitionStyle {
    env.objc.borrow::<UIViewControllerHostObject>(this).modal_transition_style
}
- (())setModalTransitionStyle:(UIModalTransitionStyle)style {
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).modal_transition_style = style;
}

// Apple docs: The presentation style for modally presented view controllers.
- (UIModalPresentationStyle)modalPresentationStyle {
    env.objc.borrow::<UIViewControllerHostObject>(this).modal_presentation_style
}
- (())setModalPresentationStyle:(UIModalPresentationStyle)style {
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).modal_presentation_style = style;
}

// =========================================================================
// MARK: - Preferred content size (iOS 7+, replaces deprecated
//         contentSizeForViewInPopover)
// =========================================================================

- (CGSize)preferredContentSize {
    // Return zero — the caller (UIPopoverController) uses a default size when
    // this is zero.
    CGSize { width: 0.0, height: 0.0 }
}

- (())setPreferredContentSize:(CGSize)_size {
    // Stub — we don't render popovers, so we just swallow the value.
}

// Deprecated predecessor (iOS 3.2–7.0)
- (CGSize)contentSizeForViewInPopover {
    msg![env; this preferredContentSize]
}

- (())setContentSizeForViewInPopover:(CGSize)size {
    let _: () = msg![env; this setPreferredContentSize:size];
}

- (bool)hidesBottomBarWhenPushed {
    env.objc
        .borrow::<UIViewControllerHostObject>(this)
        .hides_bottom_bar_when_pushed
}

- (())setHidesBottomBarWhenPushed:(bool)value {
    env.objc
        .borrow_mut::<UIViewControllerHostObject>(this)
        .hides_bottom_bar_when_pushed = value;
}

- (id)tabBarItem {
    let item = env.objc.borrow::<UIViewControllerHostObject>(this).tab_bar_item;
    if item != crate::objc::nil {
        return item;
    }
    // Like UIKit, create the item lazily on first access and keep it around
    // for subsequent queries.
    let new_item: id = msg_class![env; UITabBarItem new];
    // The slot owns the +1 from -new; the getter returns +0, matching
    // Apple's autoreleased lazy item.
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).tab_bar_item = new_item;
    new_item
}

- (())setTabBarItem:(id)item {
    let slot = &mut env
        .objc
        .borrow_mut::<UIViewControllerHostObject>(this)
        .tab_bar_item;
    let old = std::mem::replace(slot, item);
    if old != crate::objc::nil {
        release(env, old);
    }
    if item != crate::objc::nil {
        retain(env, item);
    }
}

- (id)tabBarController {
    nil
}

- (UIInterfaceOrientation)interfaceOrientation {
    ui_orientation::current(env)
}

- (id)navigationItem {
    let existing = env.objc.borrow::<UIViewControllerHostObject>(this).navigation_item;
    if existing != nil {
        return existing;
    }
    // Match Apple: lazily create an item whose title is the controller's
    // current `title`, initially nil. Retain it
    // on the host object so subsequent property writes (e.g.
    // `self.navigationItem.rightBarButtonItem = ...`) are not lost.
    let title: id = msg![env; this title];
    let item: id = msg_class![env; UINavigationItem alloc];
    let item: id = msg![env; item initWithTitle:title];
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).navigation_item = item;
    item
}

- (())didReceiveMemoryWarning {
    log_dbg!("[(UIViewController*){:?} didReceiveMemoryWarning]", this);
    let view = env.objc.borrow::<UIViewControllerHostObject>(this).view;
    if view != nil {
        let superview: id = msg![env; view superview];
        if superview == nil {
            () = msg![env; this viewDidUnload];
            () = msg![env; this setView:nil];
        }
    }
}

- (bool)shouldAutorotate {
    true
}

- (NSUInteger)supportedInterfaceOrientations {
    ui_orientation::default_controller_mask(env)
}

- (UIInterfaceOrientation)preferredInterfaceOrientationForPresentation {
    ui_orientation::current(env)
}

// Rotation notifications. The defaults do nothing, but they must exist:
// Unity's trampoline (ObjCSetKnownInstanceMethod) asserts that the method it
// overrides is already there, so a missing one ends the app at launch.
- (())willRotateToInterfaceOrientation:(UIInterfaceOrientation)_orientation
                              duration:(f64)_duration {
}

- (())willAnimateRotationToInterfaceOrientation:(UIInterfaceOrientation)_orientation
                                     duration:(f64)_duration {
}

- (())didRotateFromInterfaceOrientation:(UIInterfaceOrientation)_orientation {
}

// UIContentContainer (iOS 8+).
- (())viewWillTransitionToSize:(CGSize)_size
     withTransitionCoordinator:(id)_coordinator {
}

- (id)childViewControllers {
    let children = env.objc.borrow::<UIViewControllerHostObject>(this).children.clone();
    for &child in &children { retain(env, child); }
    let array = crate::frameworks::foundation::ns_array::from_vec(env, children);
    autorelease(env, array)
}

- (())addChildViewController:(id)child {
    if child == nil || child == this {
        return;
    }
    let parent = env.objc.borrow::<UIViewControllerHostObject>(child).parent_view_controller;
    if parent == this {
        return;
    }
    retain(env, child);
    if parent != nil {
        () = msg![env; child willMoveToParentViewController:nil];
        // The will-move hook may already have cleared the back-pointer.
        let children = &mut env.objc.borrow_mut::<UIViewControllerHostObject>(parent).children;
        if let Some(index) = children.iter().position(|&item| item == child) {
            children.remove(index);
            release(env, child);
        }
        () = msg![env; child didMoveToParentViewController:nil];
    }
    () = msg![env; child willMoveToParentViewController:this];
    env.objc.borrow_mut::<UIViewControllerHostObject>(child).parent_view_controller = this;
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).children.push(child);
}

- (())removeFromParentViewController {
    let parent = env.objc.borrow::<UIViewControllerHostObject>(this).parent_view_controller;
    if parent == nil { return; }
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).parent_view_controller = nil;
    let children = &mut env.objc.borrow_mut::<UIViewControllerHostObject>(parent).children;
    let contained = children.iter().position(|&item| item == this).map(|index| children.remove(index));
    () = msg![env; this didMoveToParentViewController:nil];
    if let Some(child) = contained { release(env, child); }
}

- (())showViewController:(id)controller sender:(id)_sender {
    let navigation: id = msg![env; this navigationController];
    if navigation != nil {
        () = msg![env; navigation pushViewController:controller animated:true];
    } else {
        () = msg![env; this presentModalViewController:controller animated:true];
    }
}

- (())showDetailViewController:(id)controller sender:(id)_sender {
    () = msg![env; this presentModalViewController:controller animated:true];
}

- (())willMoveToParentViewController:(id)parent {
    // UIKit only allows nil (removal) or an actual view controller here.
    // touchHLE has no public way to query an object's class here, so trust
    // the caller (containers always pass a UIViewController subclass).
    if parent != nil {
        env.objc.borrow_mut::<UIViewControllerHostObject>(this).parent_view_controller = parent;
    }
}

- (())didMoveToParentViewController:(id)parent {
    // Per Apple's docs the parent pointer passed here is informational;
    // -willMoveToParentViewController: already stored it. If a container
    // skips the will-move call, honour the parent given here instead.
    if parent != crate::objc::nil {
        let current = env
            .objc
            .borrow::<UIViewControllerHostObject>(this)
            .parent_view_controller;
        if current == crate::objc::nil {
            env.objc
                .borrow_mut::<UIViewControllerHostObject>(this)
                .parent_view_controller = parent;
        }
    }
}

- (())beginAppearanceTransition:(bool)appearing animated:(bool)_animated {
    // Forward the transition to the view's `isHidden` state, which drives
    // the appearance callbacks elsewhere in touchHLE's UIView
    // implementation. `appearing == true` means the views are about to
    // become visible.
    let view: id = env.objc.borrow::<UIViewControllerHostObject>(this).view;
    if view != crate::objc::nil {
        let hidden: bool = !appearing;
        () = msg![env; view setHidden:hidden];
    }
}

- (())endAppearanceTransition {
    // The transition was already applied in
    // -beginAppearanceTransition:animated:, so nothing to do here.
}

- (bool)automaticallyForwardAppearanceAndRotationMethodsToChildViewControllers {
    true
}

- (bool)shouldAutomaticallyForwardAppearanceMethods {
    true
}

@end

// --- Умные заглушки для пропуска видео и камеры ---

@implementation VideoViewController: UIViewController

- (())viewDidAppear:(bool)animated {
    () = msg_super![env; this viewDidAppear:animated];
    log!("[HACK] VideoViewController auto-closing!");

    () = msg![env; this dismissModalViewControllerAnimated:false];
    let view: id = msg![env; this view];
    if view != nil {
        () = msg![env; view removeFromSuperview];
    }
}

@end

@implementation BarcodeReaderViewController: UIViewController

- (())viewDidAppear:(bool)animated {
    () = msg_super![env; this viewDidAppear:animated];
    log!("[HACK] BarcodeReaderViewController auto-closing!");

    () = msg![env; this dismissModalViewControllerAnimated:false];
    let view: id = msg![env; this view];
    if view != nil {
        () = msg![env; view removeFromSuperview];
    }
}

// MARK: - View geometry sent to a controller
//
// A handful of apps keep a view controller and a view in the same variable and
// then treat the value as a view: GTA: San Andreas lays out its Rockstar Social
// Club screen that way (it asks for `isHidden`/`alpha`, sets a frame, removes
// the object from its superview and reads its autoresizing mask). On iOS those
// messages belong to the view, so forward them to this controller's view
// instead of answering every call with "does not respond to selector".
//
// https://developer.apple.com/documentation/uikit/uiviewcontroller/1621460-view

- (bool)isHidden {
    let view = geometry_target_view(env, this);
    if view == nil { return false; }
    msg![env; view isHidden]
}

- (())setHidden:(bool)hidden {
    let view = geometry_target_view(env, this);
    if view == nil { return; }
    () = msg![env; view setHidden:hidden];
}

- (CGFloat)alpha {
    let view = geometry_target_view(env, this);
    if view == nil { return 1.0; }
    msg![env; view alpha]
}

- (())setAlpha:(CGFloat)alpha {
    let view = geometry_target_view(env, this);
    if view == nil { return; }
    () = msg![env; view setAlpha:alpha];
}

- (CGRect)frame {
    let view = geometry_target_view(env, this);
    if view == nil { return CGRect::default(); }
    msg![env; view frame]
}

- (())setFrame:(CGRect)frame {
    let view = geometry_target_view(env, this);
    if view == nil { return; }
    () = msg![env; view setFrame:frame];
}

- (())removeFromSuperview {
    let view = geometry_target_view(env, this);
    if view == nil { return; }
    () = msg![env; view removeFromSuperview];
}

- (NSUInteger)autoresizingMask {
    let view = geometry_target_view(env, this);
    if view == nil { return 0; }
    msg![env; view autoresizingMask]
}

- (())setAutoresizingMask:(NSUInteger)mask {
    let view = geometry_target_view(env, this);
    if view == nil { return; }
    () = msg![env; view setAutoresizingMask:mask];
}

// MARK: - Rockstar Social Club account hooks
//
// GTA: San Andreas drives its Social Club sign-in through
// `SocialClubViewController`, a plain `UIViewController` subclass, and sends it
// these selectors. They are not UIKit API, but the app treats them as part of
// the object's contract, and every one of them used to end in a "does not
// respond to selector" warning. Keep the sign-in offline: the SDK has no
// network backend here, so the hooks are no-ops and the game falls back to its
// signed-out path.

- (())startRunningInBackground {
    log_dbg!("[(UIViewController*){:?} startRunningInBackground] (stubbed: Social Club is offline)", this);
}

- (())stopRunningInBackground {
}

- (())attemptAutoSignIn {
    log_dbg!("[(UIViewController*){:?} attemptAutoSignIn] (stubbed: Social Club is offline)", this);
}

- (id)mDelegate {
    env.objc.borrow::<UIViewControllerHostObject>(this).m_delegate
}

- (())setMDelegate:(id)delegate {
    // UIKit convention: delegates are not retained.
    env.objc.borrow_mut::<UIViewControllerHostObject>(this).m_delegate = delegate;
}

@end

};

fn check_and_resolve_nib(env: &mut Environment, bundle: id, base_name: id) -> id {
    if base_name == nil {
        return nil;
    }
    let type_: id = get_static_str(env, "nib");
    let base_name_str = to_rust_string(env, base_name);
    let candidate_ns = from_rust_string(env, base_name_str.into_owned());
    // NSBundle handles localization and the current device's ~iphone/~ipad
    // resource variant. Do not load the other device's nib as a fallback.
    let path: id = msg![env; bundle pathForResource:candidate_ns ofType:type_];
    if path != nil {
        return autorelease(env, candidate_ns);
    }
    release(env, candidate_ns);
    nil
}

fn resolve_nib_name_from_class(env: &mut Environment, bundle: id, class_name: id) -> id {
    if class_name == nil {
        return nil;
    }

    // UIKit checks the class name without "Controller" first, then the full
    // class name. Choosing the full name first can load an unrelated nib.
    // https://developer.apple.com/documentation/uikit/uiviewcontroller/nibname
    // https://github.com/touchHLE/touchHLE/blob/trunk/src/frameworks/uikit/ui_view_controller.rs
    let class_str = to_rust_string(env, class_name);
    if let Some(short_name) = class_str.strip_suffix("Controller") {
        let short_ns = from_rust_string(env, short_name.to_string());
        let res = check_and_resolve_nib(env, bundle, short_ns);
        release(env, short_ns);
        if res != nil {
            return res;
        }
    }

    check_and_resolve_nib(env, bundle, class_name)
}

// Helpers used by `ui_storyboard.rs` to attach storyboard state to a
// freshly-instantiated view controller. They live here so the
// `UIViewControllerHostObject` private fields don't have to be exposed.

/// Attach the storyboardc directory (bundle-relative) that should be
/// consulted when the view controller's `-loadView` looks up its view
/// nib. Promoted from a `UIStoryboardPlaceholder` that was set as the
/// view via the scene nib's outlet connection.
pub(crate) fn promote_storyboard_placeholder(
    env: &mut Environment,
    vc: id,
    storyboardc_relative_dir: &str,
) {
    let host = env.objc.borrow_mut::<UIViewControllerHostObject>(vc);
    if host.storyboard_view_nib_dir.is_empty() {
        host.storyboard_view_nib_dir = storyboardc_relative_dir.to_string();
    }
}

/// Set the `UIStoryboard*` back-pointer on the view controller. The
/// storyboard is retained so the view controller can be returned without
/// the user having to keep a reference to it themselves.
pub(crate) fn set_storyboard(env: &mut Environment, vc: id, storyboard: id) {
    if storyboard != nil {
        retain(env, storyboard);
    }
    let host = env.objc.borrow_mut::<UIViewControllerHostObject>(vc);
    let old = host.storyboard;
    host.storyboard = storyboard;
    if old != nil {
        release(env, old);
    }
}

#[cfg(test)]
mod modal_dismissal_tests {
    use super::*;
    use crate::objc::{class_addMethod, objc_allocateClassPair, objc_registerClassPair, SEL};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DISAPPEAR_CALLS: AtomicUsize = AtomicUsize::new(0);

    fn view_will_disappear(env: &mut Environment, this: id, _sel: SEL, _animated: bool) {
        assert_eq!(DISAPPEAR_CALLS.fetch_add(1, Ordering::Relaxed), 0);
        // A movie controller can call its stop/dismiss method during teardown.
        () = msg![env; this dismissModalViewControllerAnimated:false];
    }

    #[test]
    fn reentrant_modal_dismiss_removes_view_once() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let mut env = Environment::new_without_app(options, icon).unwrap();
        let env = &mut env;
        let pool: id = msg_class![env; NSAutoreleasePool new];
        let presenter: id = msg_class![env; UIViewController new];
        let parent = env.objc.get_known_class("UIViewController", &mut env.mem);
        let name = env
            .mem
            .alloc_and_write_cstr(b"ReentrantDismissTestController");
        let class = objc_allocateClassPair(env, parent, name.cast_const(), 0);
        objc_registerClassPair(env, class);
        let selector = env
            .objc
            .lookup_selector_or_register("viewWillDisappear:", &mut env.mem);
        let types = env.mem.alloc_and_write_cstr(b"v@:c");
        let imp = env.dyld.create_guest_function(
            &mut env.mem,
            "[test reentrant dismiss]",
            &(view_will_disappear as fn(&mut Environment, id, SEL, bool)),
        );
        assert!(class_addMethod(
            env,
            class,
            selector,
            imp.to_ptr(),
            types.cast_const()
        ));
        let modal: id = msg![env; class new];
        let parent_view: id = msg_class![env; UIView new];
        let modal_view: id = msg_class![env; UIView new];
        () = msg![env; presenter setView:parent_view];
        () = msg![env; modal setView:modal_view];
        () = msg![env; parent_view addSubview:modal_view];

        // Model an already-attached modal without creating a host window.
        retain(env, modal);
        env.objc
            .borrow_mut::<UIViewControllerHostObject>(presenter)
            .presented_view_controller = modal;
        env.objc
            .borrow_mut::<UIViewControllerHostObject>(modal)
            .presenting_view_controller = presenter;
        DISAPPEAR_CALLS.store(0, Ordering::Relaxed);
        () = msg![env; presenter dismissModalViewControllerAnimated:false];

        assert_eq!(DISAPPEAR_CALLS.load(Ordering::Relaxed), 1);
        let superview: id = msg![env; modal_view superview];
        assert_eq!(superview, nil);
        let presented: id = msg![env; presenter presentedViewController];
        let presenting: id = msg![env; modal presentingViewController];
        assert_eq!(presented, nil);
        assert_eq!(presenting, nil);
        release(env, modal);
        release(env, presenter);
        release(env, modal_view);
        release(env, parent_view);
        release(env, pool);
    }
}
