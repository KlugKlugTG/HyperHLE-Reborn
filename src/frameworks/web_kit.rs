/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, you can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! WebKit framework registration and compatibility exports.
//!
//! Public application-facing web content is represented by UIKit's UIWebView
//! implementation in this emulator. Older iOS applications can nevertheless
//! link the private WebKit framework because UIKit's web view implementation
//! depended on it. Registering both historical framework paths lets dyld
//! resolve that dependency without exporting private WebKit classes into the
//! Objective-C runtime.

use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::{ConstPtr, MutPtr};
use crate::objc::{id, msg, msg_class, nil};
use crate::Environment;

// https://github.com/appcelerator-archive/webkit_titanium/blob/master/Source/WebKit/mac/Misc/WebLocalizableStrings.mm
// WebLocalizableStringsBundle contains an identifier and a cached NSBundle.
fn WebLocalizedString(env: &mut Environment, info: MutPtr<id>, key: ConstPtr<u8>) -> id {
    let key: id = msg_class![env; NSString stringWithUTF8String:key];
    let bundle: id = if info.is_null() {
        msg_class![env; NSBundle mainBundle]
    } else {
        let cached = env.mem.read(info + 1);
        if cached != nil {
            cached
        } else {
            let name = env.mem.read(info.cast::<ConstPtr<u8>>());
            let identifier: id = msg_class![env; NSString stringWithUTF8String:name];
            let bundle: id = msg_class![env; NSBundle bundleWithIdentifier:identifier];
            env.mem.write(info + 1, bundle);
            bundle
        }
    };
    if bundle == nil {
        return key;
    }
    msg![env; bundle localizedStringForKey:key value:key table:nil]
}

pub const FUNCTIONS: FunctionExports = &[export_c_func!(WebLocalizedString(_, _))];

pub const DYLIB: crate::dyld::HostDylib = crate::dyld::HostDylib {
    path: "/System/Library/PrivateFrameworks/WebKit.framework/WebKit",
    aliases: &["/System/Library/Frameworks/WebKit.framework/WebKit"],
    class_exports: &[],
    constant_exports: &[],
    function_exports: &[FUNCTIONS],
};
