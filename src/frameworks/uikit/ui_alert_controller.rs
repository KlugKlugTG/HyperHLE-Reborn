/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIAlertController` and `UIAlertAction`.
//!
//! Apple documentation:
//! * https://developer.apple.com/documentation/uikit/uialertcontroller
//! * https://developer.apple.com/documentation/uikit/uialertaction

use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use super::ui_view::ui_alert_panel::{self, Button, ButtonStyle, Contents, Kind};
use crate::frameworks::foundation::{NSInteger, NSUInteger};
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes,
    objc_retainBlock, release, retain, Class, ClassExports, HostObject, NSZonePtr,
};

pub type UIAlertActionStyle = NSInteger;
pub const UIAlertActionStyleDefault: UIAlertActionStyle = 0;
pub const UIAlertActionStyleCancel: UIAlertActionStyle = 1;
pub const UIAlertActionStyleDestructive: UIAlertActionStyle = 2;

pub type UIAlertControllerStyle = NSInteger;
pub const UIAlertControllerStyleActionSheet: UIAlertControllerStyle = 0;
pub const UIAlertControllerStyleAlert: UIAlertControllerStyle = 1;

/// `UIModalPresentationCustom`
const UIModalPresentationCustom: NSInteger = 4;

#[derive(Default)]
struct UIAlertActionHostObject {
    title: id,
    style: UIAlertActionStyle,
    handler: id,
    enabled: bool,
    /// Weak reference to the view that shows this action's button, if any.
    card: id,
}
impl HostObject for UIAlertActionHostObject {}

#[derive(Default)]
struct UIAlertControllerHostObject {
    superclass: super::ui_view_controller::UIViewControllerHostObject,
    title: id,
    message: id,
    preferred_style: UIAlertControllerStyle,
    actions: id,
    text_fields: id,
    preferred_action: id,
    /// The view that shows the alert while it is on screen. Strong reference.
    card: id,
}
impl_HostObject_with_superclass!(UIAlertControllerHostObject);

fn invoke_block(env: &mut crate::Environment, block: id, object: id) {
    if block == nil {
        return;
    }
    let invoke_ptr: u32 = env.mem.read(block.cast::<u32>() + 3u32);
    if invoke_ptr == 0 {
        log!(
            "Warning: block {:?} has NULL invoke pointer; skipping.",
            block
        );
        return;
    }
    use crate::abi::CallFromHost;
    let invoke = crate::abi::GuestFunction::from_addr_with_thumb_bit(invoke_ptr);
    let block_arg: crate::mem::ConstVoidPtr =
        crate::mem::Ptr::from_bits(block.to_bits()).cast_const();
    let _: () = invoke.call_from_host(env, (block_arg, object));
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIAlertAction: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(UIAlertActionHostObject {
        title: nil,
        style: UIAlertActionStyleDefault,
        handler: nil,
        enabled: true,
        card: nil,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)actionWithTitle:(id)title style:(UIAlertActionStyle)style handler:(id)handler {
    let action: id = msg_class![env; UIAlertAction alloc];
    let action: id = msg![env; action initWithTitle:title style:style handler:handler];
    crate::objc::autorelease(env, action)
}

- (id)initWithTitle:(id)title style:(UIAlertActionStyle)style handler:(id)handler {
    let title = retain(env, title);
    let handler = objc_retainBlock(env, handler);
    let host = env.objc.borrow_mut::<UIAlertActionHostObject>(this);
    host.title = title;
    host.style = style;
    host.handler = handler;
    host.enabled = true;
    this
}

- (())dealloc {
    let UIAlertActionHostObject { title, handler, .. } =
        std::mem::take(env.objc.borrow_mut::<UIAlertActionHostObject>(this));
    release(env, title);
    release(env, handler);
    env.objc.dealloc_object(this, &mut env.mem);
}

- (id)title {
    env.objc.borrow::<UIAlertActionHostObject>(this).title
}

- (UIAlertActionStyle)style {
    env.objc.borrow::<UIAlertActionHostObject>(this).style
}

- (bool)isEnabled {
    env.objc.borrow::<UIAlertActionHostObject>(this).enabled
}

- (())setEnabled:(bool)enabled {
    let host = env.objc.borrow_mut::<UIAlertActionHostObject>(this);
    host.enabled = enabled;
    let (card, title) = (host.card, host.title);
    if card == nil {
        return;
    }
    let button_class: Class = msg_class![env; UIButton class];
    let subviews: id = msg![env; card subviews];
    let count: NSUInteger = msg![env; subviews count];
    for index in 0..count {
        let view: id = msg![env; subviews objectAtIndex:index];
        if !msg![env; view isKindOfClass:button_class] {
            continue;
        }
        let button_title: id = msg![env; view currentTitle];
        if msg![env; button_title isEqual:title] {
            () = msg![env; view setEnabled:enabled];
        }
    }
}

- (id)handler {
    env.objc.borrow::<UIAlertActionHostObject>(this).handler
}

@end

@implementation UIAlertController: UIViewController

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(UIAlertControllerHostObject {
        superclass: Default::default(),
        title: nil,
        message: nil,
        preferred_style: UIAlertControllerStyleAlert,
        actions: nil,
        text_fields: nil,
        preferred_action: nil,
        card: nil,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)alertControllerWithTitle:(id)title message:(id)message preferredStyle:(UIAlertControllerStyle)style {
    let controller: id = msg_class![env; UIAlertController alloc];
    let controller: id = msg![env; controller initWithTitle:title message:message preferredStyle:style];
    crate::objc::autorelease(env, controller)
}

- (id)initWithTitle:(id)title message:(id)message preferredStyle:(UIAlertControllerStyle)style {
    let this: id = msg_super![env; this init];
    if this == nil {
        return nil;
    }
    // Not a full-screen presentation: the presenting view stays visible.
    () = msg![env; this setModalPresentationStyle:UIModalPresentationCustom];
    let title = retain(env, title);
    let message = retain(env, message);
    let actions: id = msg_class![env; NSMutableArray new];
    let host = env.objc.borrow_mut::<UIAlertControllerHostObject>(this);
    host.title = title;
    host.message = message;
    host.preferred_style = style;
    host.actions = actions;
    this
}

- (())dealloc {
    let host = env.objc.borrow::<UIAlertControllerHostObject>(this);
    let objects = [
        host.title,
        host.message,
        host.actions,
        host.text_fields,
        host.preferred_action,
        host.card,
    ];
    ui_alert_panel::close(env, objects[5]);
    for object in objects {
        release(env, object);
    }
    msg_super![env; this dealloc]
}

- (id)title {
    env.objc.borrow::<UIAlertControllerHostObject>(this).title
}

- (id)message {
    env.objc.borrow::<UIAlertControllerHostObject>(this).message
}

- (UIAlertControllerStyle)preferredStyle {
    env.objc.borrow::<UIAlertControllerHostObject>(this).preferred_style
}

- (id)preferredAction {
    env.objc.borrow::<UIAlertControllerHostObject>(this).preferred_action
}

- (())setPreferredAction:(id)action {
    let action = retain(env, action);
    let host = env.objc.borrow_mut::<UIAlertControllerHostObject>(this);
    let old = host.preferred_action;
    host.preferred_action = action;
    release(env, old);
}

- (())addAction:(id)action {
    if action == nil {
        return;
    }
    let actions = env.objc.borrow::<UIAlertControllerHostObject>(this).actions;
    let _: () = msg![env; actions addObject:action];
}

- (id)actions {
    let actions = env.objc.borrow::<UIAlertControllerHostObject>(this).actions;
    if actions == nil {
        return nil;
    }
    let copy: id = msg![env; actions copy];
    crate::objc::autorelease(env, copy)
}

- (())addTextFieldWithConfigurationHandler:(id)handler {
    let text_fields = {
        let host = env.objc.borrow::<UIAlertControllerHostObject>(this);
        host.text_fields
    };
    let text_fields = if text_fields == nil {
        let new_fields: id = msg_class![env; NSMutableArray new];
        env.objc.borrow_mut::<UIAlertControllerHostObject>(this).text_fields = new_fields;
        new_fields
    } else {
        text_fields
    };

    let frame = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize { width: 0.0, height: 0.0 },
    };
    let text_field: id = msg_class![env; UITextField alloc];
    let text_field: id = msg![env; text_field initWithFrame:frame];
    let _: () = msg![env; text_fields addObject:text_field];
    if handler != nil {
        invoke_block(env, handler, text_field);
    }
    release(env, text_field);
}

- (id)textFields {
    let text_fields = env.objc.borrow::<UIAlertControllerHostObject>(this).text_fields;
    if text_fields == nil {
        return nil;
    }
    let copy: id = msg![env; text_fields copy];
    crate::objc::autorelease(env, copy)
}

- (())viewDidLoad {
    // The card is in a window of its own. This view only has to exist.
    let view: id = msg![env; this view];
    () = msg![env; view setHidden:true];
}

- (())viewDidAppear:(bool)animated {
    () = msg_super![env; this viewDidAppear:animated];
    let host = env.objc.borrow::<UIAlertControllerHostObject>(this);
    if host.card != nil {
        return;
    }
    let (title, message, actions, text_fields, style) = (
        host.title,
        host.message,
        host.actions,
        host.text_fields,
        host.preferred_style,
    );
    let kind = if style == UIAlertControllerStyleActionSheet {
        Kind::Sheet
    } else {
        Kind::Alert
    };
    let mut buttons = Vec::new();
    let count: NSUInteger = msg![env; actions count];
    for index in 0..count {
        let action: id = msg![env; actions objectAtIndex:index];
        let title: id = msg![env; action title];
        let style: UIAlertActionStyle = msg![env; action style];
        buttons.push(Button {
            title: ui_alert_panel::text(env, title),
            style: match style {
                UIAlertActionStyleCancel => ButtonStyle::Cancel,
                UIAlertActionStyleDestructive => ButtonStyle::Destructive,
                _ => ButtonStyle::Normal,
            },
            enabled: msg![env; action isEnabled],
        });
    }
    let mut fields = Vec::new();
    let count: NSUInteger = msg![env; text_fields count];
    for index in 0..count {
        fields.push(msg![env; text_fields objectAtIndex:index]);
    }
    let first_field = fields.first().copied().unwrap_or(nil);
    let contents = Contents {
        kind,
        title: ui_alert_panel::text(env, title),
        message: ui_alert_panel::text(env, message),
        fields,
        buttons,
        target: this,
        action: "_touchHLE_actionTapped:",
    };
    log!("UIAlertController: {:?}: {:?}", contents.title, contents.message);
    let card: id = msg_class![env; UIView new];
    ui_alert_panel::lay_out(env, card, &contents);
    env.objc.borrow_mut::<UIAlertControllerHostObject>(this).card = card;
    ui_alert_panel::open(env, card, kind);
    for index in 0..contents.buttons.len() {
        // Lets -[UIAlertAction setEnabled:] update the button.
        let action: id = msg![env; actions objectAtIndex:(index as NSUInteger)];
        env.objc.borrow_mut::<UIAlertActionHostObject>(action).card = card;
    }
    if first_field != nil {
        let _: bool = msg![env; first_field becomeFirstResponder];
    }
}

- (())viewDidDisappear:(bool)animated {
    () = msg_super![env; this viewDidDisappear:animated];
    let host = env.objc.borrow_mut::<UIAlertControllerHostObject>(this);
    let actions = host.actions;
    let card = std::mem::replace(&mut host.card, nil);
    if card == nil {
        return;
    }
    let count: NSUInteger = msg![env; actions count];
    for index in 0..count {
        let action: id = msg![env; actions objectAtIndex:index];
        env.objc.borrow_mut::<UIAlertActionHostObject>(action).card = nil;
    }
    ui_alert_panel::close(env, card);
    release(env, card);
}

- (())_touchHLE_actionTapped:(id)sender {
    let index: NSInteger = msg![env; sender tag];
    let actions = env.objc.borrow::<UIAlertControllerHostObject>(this).actions;
    let action: id = msg![env; actions objectAtIndex:(index as NSUInteger)];
    retain(env, action);
    () = msg![env; this dismissViewControllerAnimated:true completion:nil];
    let handler: id = msg![env; action handler];
    invoke_block(env, handler, action);
    release(env, action);
}

@end

};
