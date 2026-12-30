/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! `TWTweetComposeViewController`.

use crate::abi::CallFromHost;
use crate::frameworks::foundation::NSInteger;
use crate::frameworks::uikit::ui_activity::block_invoke;
use crate::frameworks::uikit::ui_view_controller::UIViewControllerHostObject;
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_super, nil, objc_classes, objc_retainBlock,
    release, retain, ClassExports, HostObject, NSZonePtr,
};

// Константы результатов, которые Twitter возвращает в completionHandler
const TWTweetComposeViewControllerResultCancelled: NSInteger = 0;
const TWTweetComposeViewControllerResultDone: NSInteger = 1;

// MARK: - TWTweetComposeViewControllerHostObject

#[derive(Default)]
struct TWTweetComposeViewControllerHostObject {
    superclass: UIViewControllerHostObject,
    /// TWTweetComposeViewControllerCompletionHandler (блок)
    completion_handler: id,
    /// NSString*
    initial_text: id,
}
impl_HostObject_with_superclass!(TWTweetComposeViewControllerHostObject);

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// =========================================================================
// TWTweetComposeViewController
// =========================================================================

@implementation TWTweetComposeViewController: UIViewController

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<TWTweetComposeViewControllerHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

// `+ (BOOL)canSendTweet` — Apple: "Returns whether the user has access to
// Twitter on the device." Real iPhone OS gates this on the user having
// added a Twitter account in Settings → Twitter (iOS 5+). touchHLE has
// no Accounts framework backing and no system Twitter login, so we
// report `NO`; apps then take their documented "Twitter is not
// configured" branch instead of crashing inside `+[TWTweetComposeViewController alloc]`.
// https://developer.apple.com/documentation/twitter/twtweetcomposeviewcontroller/1622184-cansendtweet
+ (bool)canSendTweet {
    false
}

- (())dealloc {
    let host = env.objc.borrow::<TWTweetComposeViewControllerHostObject>(this);
    let text = host.initial_text;
    let handler = host.completion_handler;

    release(env, text);
    release(env, handler);
    env.objc.dealloc_object(this, &mut env.mem)
}

// MARK: Настройка контента

- (bool)setInitialText:(id)text {
    let old = env.objc.borrow::<TWTweetComposeViewControllerHostObject>(this).initial_text;
    release(env, old);
    retain(env, text);
    env.objc.borrow_mut::<TWTweetComposeViewControllerHostObject>(this).initial_text = text;
    true
}

- (bool)addImage:(id)_image {
    // Сохранение картинки не критично для логики эмулятора, просто возвращаем
    // успешный статус
    true
}

- (bool)addURL:(id)_url {
    true
}

- (bool)removeAllImages {
    true
}

- (bool)removeAllURLs {
    true
}

// MARK: Completion Handler (Блоки)

- (id)completionHandler {
    env.objc.borrow::<TWTweetComposeViewControllerHostObject>(this).completion_handler
}

- (())setCompletionHandler:(id)handler {
    // В Objective-C блоки всегда должны копироваться (copy), а не просто
    // удерживаться (retain)
    let copied_handler: id = if handler != nil {
        objc_retainBlock(env, handler)
    } else {
        nil
    };
    let old = env.objc.borrow::<TWTweetComposeViewControllerHostObject>(this).completion_handler;
    release(env, old);
    env.objc.borrow_mut::<TWTweetComposeViewControllerHostObject>(this).completion_handler = copied_handler;
}

// MARK: Жизненный цикл (Presentation)

- (())viewDidLoad {
    log!("TWTweetComposeViewController viewDidLoad: (UI not shown)");
}

- (())viewDidAppear:(bool)animated {
    () = msg_super![env; this viewDidAppear:animated];
    // There is no Twitter account, so act as if the user cancelled.
    // https://developer.apple.com/documentation/twitter/twtweetcomposeviewcontroller/completionhandler
    retain(env, this);
    let handler = std::mem::replace(
        &mut env
            .objc
            .borrow_mut::<TWTweetComposeViewControllerHostObject>(this)
            .completion_handler,
        nil,
    );
    let presenter: id = msg![env; this presentingViewController];
    if presenter != nil {
        () = msg![env; presenter dismissViewControllerAnimated:animated completion:nil];
    }
    if let Some(invoke) = block_invoke(env, handler) {
        let _: () = invoke.call_from_host(
            env,
            (handler, TWTweetComposeViewControllerResultCancelled),
        );
    }
    release(env, handler);
    release(env, this);
}

@end

};
