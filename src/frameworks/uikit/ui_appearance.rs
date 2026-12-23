/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Class-wide UIKit appearance customizations.

use super::ui_geometry::UIOffset;
use crate::frameworks::foundation::ns_string::get_static_str;
use crate::objc::{id, msg, msg_class, msg_send_no_type_checking, nil, objc_classes, release, retain, Class, ClassExports, HostObject, NSZonePtr, SEL};
use crate::Environment;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct State {
    proxies: HashMap<Class, id>,
}

#[derive(Clone, Copy)]
enum Value {
    Object(id),
    Offset(UIOffset),
    Scalar(f32),
}

#[derive(Clone, Copy)]
struct Setting {
    selector: SEL,
    value: Value,
    axes: [u32; 3],
    axis_count: usize,
}

#[derive(Default)]
struct Proxy {
    settings: Vec<Setting>,
}
impl HostObject for Proxy {}

pub(super) fn proxy(env: &mut Environment, class: Class) -> id {
    if let Some(&existing) = env.framework_state.uikit.ui_appearance.proxies.get(&class) {
        return existing;
    }
    let proxy: id = msg_class![env; _touchHLE_UIAppearanceProxy new];
    env.framework_state.uikit.ui_appearance.proxies.insert(class, proxy);
    proxy
}

fn record(env: &mut Environment, proxy: id, selector: SEL, value: Value, axes: &[u32]) {
    if let Value::Object(object) = value {
        retain(env, object);
    }
    let mut setting = Setting { selector, value, axes: [0; 3], axis_count: axes.len() };
    setting.axes[..axes.len()].copy_from_slice(axes);
    let settings = &mut env.objc.borrow_mut::<Proxy>(proxy).settings;
    let old = settings.iter().position(|entry| {
        entry.selector == selector && entry.axis_count == setting.axis_count && entry.axes == setting.axes
    }).map(|index| settings.remove(index));
    settings.push(setting);
    if let Some(Setting { value: Value::Object(object), .. }) = old {
        release(env, object);
    }
}

pub(super) fn apply(env: &mut Environment, view: id) {
    if env.framework_state.uikit.ui_appearance.proxies.is_empty() {
        return;
    }
    let mut class: Class = msg![env; view class];
    let mut proxies = Vec::new();
    while class != nil {
        if let Some(&proxy) = env.framework_state.uikit.ui_appearance.proxies.get(&class) {
            proxies.push(proxy);
        }
        class = env.objc.get_superclass(class);
    }
    for proxy in proxies.into_iter().rev() {
        let settings = env.objc.borrow::<Proxy>(proxy).settings.clone();
        for setting in &settings {
            if let Value::Object(object) = setting.value { retain(env, object); }
        }
        for Setting { selector, value, axes: [a, b, c], axis_count } in settings {
            if msg![env; view respondsToSelector:selector] {
                // State and metrics are 32-bit words, with signedness
                // depending on the UIKit setter's declared argument type.
                match (value, axis_count) {
                    (Value::Object(object), 0) => msg_send_no_type_checking::<(), _>(env, (view, selector, object)),
                    (Value::Object(object), 1) => msg_send_no_type_checking::<(), _>(env, (view, selector, object, a)),
                    (Value::Object(object), 2) => msg_send_no_type_checking::<(), _>(env, (view, selector, object, a, b)),
                    (Value::Object(object), 3) => msg_send_no_type_checking::<(), _>(env, (view, selector, object, a, b, c)),
                    (Value::Offset(offset), 1) => msg_send_no_type_checking::<(), _>(env, (view, selector, offset, a)),
                    (Value::Offset(offset), 2) => msg_send_no_type_checking::<(), _>(env, (view, selector, offset, a, b)),
                    (Value::Scalar(value), 1) => msg_send_no_type_checking::<(), _>(env, (view, selector, value, a)),
                    _ => unreachable!(),
                }
            }
            if let Value::Object(object) = value { release(env, object); }
        }
    }
}

pub(super) fn title_font_and_color(env: &mut Environment, attrs: id) -> (id, id) {
    let font_key = get_static_str(env, "NSFont");
    let color_key = get_static_str(env, "NSColor");
    let mut font: id = msg![env; attrs objectForKey:font_key];
    let mut color: id = msg![env; attrs objectForKey:color_key];
    if font == nil {
        let key = get_static_str(env, "UITextAttributeFont");
        font = msg![env; attrs objectForKey:key];
    }
    if color == nil {
        let key = get_static_str(env, "UITextAttributeTextColor");
        color = msg![env; attrs objectForKey:key];
    }
    (font, color)
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation _touchHLE_UIAppearanceProxy: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::<Proxy>::default(), &mut env.mem)
}

- (())setTintColor:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setBarTintColor:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setShadowImage:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setTitleTextAttributes:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setProgressImage:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setTrackImage:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setProgressTintColor:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setTrackTintColor:(id)value  {
    record(env, this, _cmd, Value::Object(value), &[]);
}

- (())setBackgroundImage:(id)value forBarMetrics:(u32)a {
    record(env, this, _cmd, Value::Object(value), &[a]);
}

- (())setTitleTextAttributes:(id)value forState:(u32)a {
    record(env, this, _cmd, Value::Object(value), &[a]);
}

- (())setBackgroundImage:(id)value forState:(u32)a barMetrics:(u32)b {
    record(env, this, _cmd, Value::Object(value), &[a, b]);
}

- (())setBackButtonBackgroundImage:(id)value forState:(u32)a barMetrics:(u32)b {
    record(env, this, _cmd, Value::Object(value), &[a, b]);
}

- (())setDividerImage:(id)value forLeftSegmentState:(u32)a rightSegmentState:(u32)b barMetrics:(u32)c {
    record(env, this, _cmd, Value::Object(value), &[a, b, c]);
}

- (())setTitleVerticalPositionAdjustment:(f32)value forBarMetrics:(u32)a {
    record(env, this, _cmd, Value::Scalar(value), &[a]);
}

- (())setBackButtonTitlePositionAdjustment:(UIOffset)value forBarMetrics:(u32)a {
    record(env, this, _cmd, Value::Offset(value), &[a]);
}

- (())setBackButtonBackgroundVerticalPositionAdjustment:(f32)value forBarMetrics:(u32)a {
    record(env, this, _cmd, Value::Scalar(value), &[a]);
}

- (())setBackgroundVerticalPositionAdjustment:(f32)value forBarMetrics:(u32)a {
    record(env, this, _cmd, Value::Scalar(value), &[a]);
}

- (())setContentPositionAdjustment:(UIOffset)value forSegmentType:(u32)a barMetrics:(u32)b {
    record(env, this, _cmd, Value::Offset(value), &[a, b]);
}

@end

};
