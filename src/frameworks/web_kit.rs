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
use crate::objc::{autorelease, id, msg, msg_class, msg_super, nil, objc_classes, ClassExports};
use crate::frameworks::core_graphics::CGRect;
use crate::abi::{CallFromHost, GuestFunction};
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

// Basic navigation through the existing UIWebView host. The full WebKit2
// navigation process, policy delegates and configuration are not emulated.
pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);
@implementation WKNavigation: NSObject
@end
@implementation WKWebViewConfiguration: NSObject
@end
@implementation WKWebView: UIWebView
- (id)initWithFrame:(CGRect)frame configuration:(id)_configuration {
    msg_super![env; this initWithFrame:frame]
}
- (id)loadRequest:(id)request {
    () = msg_super![env; this loadRequest:request];
    let navigation: id = msg_class![env; WKNavigation new];
    autorelease(env,navigation)
}
- (id)loadHTMLString:(id)html baseURL:(id)url {
    () = msg_super![env; this loadHTMLString:html baseURL:url];
    let navigation: id = msg_class![env; WKNavigation new];
    autorelease(env,navigation)
}
- (id)URL {
    let request: id = msg_super![env; this request];
    if request == nil { nil } else { msg![env; request URL] }
}
- (())evaluateJavaScript:(id)script completionHandler:(id)block {
    let result: id = msg_super![env; this stringByEvaluatingJavaScriptFromString:script];
    if block != nil {
        let code = env.mem.read(block.cast::<u32>() + 3);
        if code != 0 {
            let f = GuestFunction::from_addr_with_thumb_bit(code);
            let _: () = f.call_from_host(env,(block,result,nil));
        }
    }
}
@end
};

pub const FUNCTIONS: FunctionExports = &[export_c_func!(WebLocalizedString(_, _))];

pub const DYLIB: crate::dyld::HostDylib = crate::dyld::HostDylib {
    path: "/System/Library/PrivateFrameworks/WebKit.framework/WebKit",
    aliases: &["/System/Library/Frameworks/WebKit.framework/WebKit"],
    class_exports: &[CLASSES],
    constant_exports: &[],
    function_exports: &[FUNCTIONS],
};
