/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIActionSheet`.
//!
//! Resources:
//! - Apple's [UIActionSheet](https://developer.apple.com/documentation/uikit/uiactionsheet)
//!   and [UIActionSheetDelegate](https://developer.apple.com/documentation/uikit/uiactionsheetdelegate)

use super::ui_view::ui_alert_panel::{self, Button, ButtonStyle, Contents, Kind};
use crate::frameworks::core_graphics::CGRect;
use crate::frameworks::foundation::{NSInteger, NSUInteger};
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes, release,
    retain, ClassExports, NSZonePtr,
};

type UIActionSheetStyle = NSInteger;
const UIActionSheetStyleAutomatic: UIActionSheetStyle = -1;

#[derive(Default)]
struct UIActionSheetHostObject {
    superclass: super::ui_view::UIViewHostObject,
    /// Weak reference
    delegate: id,
    /// `NSString*`, copied
    title: id,
    /// `NSMutableArray<NSString*>*`
    button_titles: id,
    cancel_button_index: NSInteger,
    destructive_button_index: NSInteger,
    visible: bool,
    style: UIActionSheetStyle,
    /// Labels, buttons and so on. They are subviews, so these are weak
    /// references, and the app may have removed some.
    views: Vec<id>,
}
impl_HostObject_with_superclass!(UIActionSheetHostObject);

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIActionSheet: UIView

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(UIActionSheetHostObject {
        cancel_button_index: -1,
        destructive_button_index: -1,
        style: UIActionSheetStyleAutomatic,
        ..Default::default()
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithTitle:(id)title // NSString*
           delegate:(id)delegate
  cancelButtonTitle:(id)cancel_title // NSString*
destructiveButtonTitle:(id)destructive_title // NSString*
  otherButtonTitles:(id)other_titles, ...rest { // NSString*, ..., nil
    let this: id = msg_super![env; this init];
    if this == nil {
        return nil;
    }
    () = msg![env; this setTitle:title];
    () = msg![env; this setDelegate:delegate];
    // The indices follow the order on screen.
    if destructive_title != nil {
        let index: NSInteger = msg![env; this addButtonWithTitle:destructive_title];
        () = msg![env; this setDestructiveButtonIndex:index];
    }
    if other_titles != nil {
        let _: NSInteger = msg![env; this addButtonWithTitle:other_titles];
        let mut rest = rest.start();
        loop {
            let title: id = rest.next(env);
            if title == nil {
                break;
            }
            let _: NSInteger = msg![env; this addButtonWithTitle:title];
        }
    }
    if cancel_title != nil {
        let index: NSInteger = msg![env; this addButtonWithTitle:cancel_title];
        () = msg![env; this setCancelButtonIndex:index];
    }
    this
}

- (())dealloc {
    let host = env.objc.borrow::<UIActionSheetHostObject>(this);
    let (title, titles) = (host.title, host.button_titles);
    release(env, title);
    release(env, titles);
    msg_super![env; this dealloc]
}

- (id)delegate { env.objc.borrow::<UIActionSheetHostObject>(this).delegate }
- (())setDelegate:(id)delegate {
    env.objc.borrow_mut::<UIActionSheetHostObject>(this).delegate = delegate;
}
- (id)title { env.objc.borrow::<UIActionSheetHostObject>(this).title }
- (())setTitle:(id)title {
    let title: id = msg![env; title copy];
    let host = env.objc.borrow_mut::<UIActionSheetHostObject>(this);
    let old = std::mem::replace(&mut host.title, title);
    release(env, old);
}
- (UIActionSheetStyle)actionSheetStyle {
    env.objc.borrow::<UIActionSheetHostObject>(this).style
}
- (())setActionSheetStyle:(UIActionSheetStyle)style {
    env.objc.borrow_mut::<UIActionSheetHostObject>(this).style = style;
}
- (bool)isVisible { env.objc.borrow::<UIActionSheetHostObject>(this).visible }

// MARK: - Buttons

- (NSInteger)addButtonWithTitle:(id)title { // NSString*
    if env.objc.borrow::<UIActionSheetHostObject>(this).button_titles == nil {
        let titles: id = msg_class![env; NSMutableArray new];
        env.objc.borrow_mut::<UIActionSheetHostObject>(this).button_titles = titles;
    }
    let titles = env.objc.borrow::<UIActionSheetHostObject>(this).button_titles;
    let index: NSUInteger = msg![env; titles count];
    let title = if title == nil {
        crate::frameworks::foundation::ns_string::get_static_str(env, "")
    } else {
        title
    };
    () = msg![env; titles addObject:title];
    index as NSInteger
}
- (NSInteger)numberOfButtons {
    let titles = env.objc.borrow::<UIActionSheetHostObject>(this).button_titles;
    let count: NSUInteger = msg![env; titles count];
    count as NSInteger
}
- (id)buttonTitleAtIndex:(NSInteger)index { // NSString*
    let count: NSInteger = msg![env; this numberOfButtons];
    if !(0..count).contains(&index) {
        return nil;
    }
    let titles = env.objc.borrow::<UIActionSheetHostObject>(this).button_titles;
    msg![env; titles objectAtIndex:(index as NSUInteger)]
}
- (NSInteger)cancelButtonIndex {
    env.objc.borrow::<UIActionSheetHostObject>(this).cancel_button_index
}
- (())setCancelButtonIndex:(NSInteger)index {
    env.objc.borrow_mut::<UIActionSheetHostObject>(this).cancel_button_index = index;
}
- (NSInteger)destructiveButtonIndex {
    env.objc.borrow::<UIActionSheetHostObject>(this).destructive_button_index
}
- (())setDestructiveButtonIndex:(NSInteger)index {
    env.objc.borrow_mut::<UIActionSheetHostObject>(this).destructive_button_index = index;
}
- (NSInteger)firstOtherButtonIndex {
    let count: NSInteger = msg![env; this numberOfButtons];
    let host = env.objc.borrow::<UIActionSheetHostObject>(this);
    let special = [host.cancel_button_index, host.destructive_button_index];
    (0..count).find(|index| !special.contains(index)).unwrap_or(-1)
}

// MARK: - Presentation

- (())showInView:(id)_view { // UIView*
    () = msg![env; this _touchHLE_show];
}
- (())showFromToolbar:(id)_toolbar { // UIToolbar*
    () = msg![env; this _touchHLE_show];
}
- (())showFromTabBar:(id)_tab_bar { // UITabBar*
    () = msg![env; this _touchHLE_show];
}
- (())showFromBarButtonItem:(id)_item animated:(bool)_animated { // UIBarButtonItem*
    () = msg![env; this _touchHLE_show];
}
- (())showFromRect:(CGRect)_rect inView:(id)_view animated:(bool)_animated {
    () = msg![env; this _touchHLE_show];
}

- (())_touchHLE_show {
    let host = env.objc.borrow_mut::<UIActionSheetHostObject>(this);
    if std::mem::replace(&mut host.visible, true) {
        return;
    }
    let old = std::mem::take(&mut host.views);
    let (title, titles, delegate) = (host.title, host.button_titles, host.delegate);
    let (cancel, destructive) = (host.cancel_button_index, host.destructive_button_index);
    let subviews = env
        .objc
        .borrow::<super::ui_view::UIViewHostObject>(this)
        .subviews
        .clone();
    for view in old {
        if subviews.contains(&view) {
            () = msg![env; view removeFromSuperview];
        }
    }
    let contents = Contents {
        kind: Kind::Sheet,
        title: ui_alert_panel::text(env, title),
        message: String::new(),
        fields: Vec::new(),
        buttons: ui_alert_panel::titles(env, titles)
            .into_iter()
            .enumerate()
            .map(|(index, title)| Button {
                title,
                style: match index as NSInteger {
                    index if index == cancel => ButtonStyle::Cancel,
                    index if index == destructive => ButtonStyle::Destructive,
                    _ => ButtonStyle::Normal,
                },
                enabled: true,
            })
            .collect(),
        target: this,
        action: "_touchHLE_sheetButtonTapped:",
    };
    log!("UIActionSheet show: {:?}", contents.title);
    let views = ui_alert_panel::lay_out(env, this, &contents);
    env.objc.borrow_mut::<UIActionSheetHostObject>(this).views = views;
    ui_alert_panel::open(env, this, Kind::Sheet);
    ui_alert_panel::notify_shown(env, delegate, "willPresentActionSheet:", this);
    let presented = env
        .objc
        .register_host_selector("_touchHLE_didPresent".to_string(), &mut env.mem);
    () = msg![env; this performSelector:presented withObject:nil afterDelay:0.0f64];
}
- (())_touchHLE_didPresent {
    let host = env.objc.borrow::<UIActionSheetHostObject>(this);
    if host.visible {
        let delegate = host.delegate;
        ui_alert_panel::notify_shown(env, delegate, "didPresentActionSheet:", this);
    }
}

- (())_touchHLE_sheetButtonTapped:(id)sender {
    let index: NSInteger = msg![env; sender tag];
    retain(env, this);
    let delegate = env.objc.borrow::<UIActionSheetHostObject>(this).delegate;
    let selector = "actionSheet:clickedButtonAtIndex:";
    ui_alert_panel::notify(env, delegate, selector, this, index);
    // The delegate may have dismissed it itself.
    () = msg![env; this dismissWithClickedButtonIndex:index animated:true];
    release(env, this);
}

- (())dismissWithClickedButtonIndex:(NSInteger)index animated:(bool)_animated {
    let host = env.objc.borrow::<UIActionSheetHostObject>(this);
    if !host.visible {
        return;
    }
    let delegate = host.delegate;
    retain(env, this);
    let selector = "actionSheet:willDismissWithButtonIndex:";
    ui_alert_panel::notify(env, delegate, selector, this, index);
    let host = env.objc.borrow_mut::<UIActionSheetHostObject>(this);
    if std::mem::replace(&mut host.visible, false) {
        let delegate = host.delegate;
        ui_alert_panel::close(env, this);
        let selector = "actionSheet:didDismissWithButtonIndex:";
        ui_alert_panel::notify(env, delegate, selector, this, index);
    }
    release(env, this);
}

@end

};
