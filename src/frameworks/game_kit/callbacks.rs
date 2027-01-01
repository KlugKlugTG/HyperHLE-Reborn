/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Calls the completion handlers of GameKit's asynchronous methods.
//!
//! GameKit never calls a handler before the method that got it has returned,
//! and it calls them on the main thread. Games rely on both.
//! <https://developer.apple.com/library/archive/documentation/NetworkingInternet/Conceptual/GameKit_Guide/GameKitConcepts/GameKitConcepts.html>

use super::State;
use crate::abi::{CallFromHost, GuestFunction};
use crate::frameworks::foundation::{ns_string, NSInteger};
use crate::libc::blocks::{_Block_copy, _Block_release};
use crate::mem::{ConstPtr, ConstVoidPtr};
use crate::objc::{id, msg_class, nil, objc_classes, release, retain, ClassExports, NSZonePtr};
use crate::Environment;
use std::sync::mpsc;
use std::time::{Duration, Instant};

// GKError.h
pub const GKErrorNotAuthenticated: NSInteger = 6;
pub const GKErrorScoreNotSet: NSInteger = 9;
pub const GKErrorInvalidParameter: NSInteger = 17;

pub(super) type Requests = Vec<Online>;

pub struct Pending {
    block: ConstVoidPtr,
    arguments: [id; 3],
}

/// Something that is done away from the thread of the game. It returns `false`
/// until it has finished.
type Online = Box<dyn FnMut(&mut Environment) -> bool>;

/// How long a handler waits for the server, before it gets what is known
/// without one.
const PATIENCE: Duration = Duration::from_secs(12);

/// Does `work` on another thread, and then `finish` on the main one. That gets
/// `None` if it took too long.
pub fn in_background<T: Send + 'static>(
    env: &mut Environment,
    work: impl FnOnce() -> T + Send + 'static,
    finish: impl FnOnce(&mut Environment, Option<T>) + 'static,
) {
    let (sender, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new().name("Game Center".to_string());
    if let Err(error) = thread.spawn(move || sender.send(work())) {
        log!("Warning: Game Center can't ask the server: {error}");
    }
    let (started, mut finish) = (Instant::now(), Some(finish));
    let online: Online = Box::new(move |env| {
        let result = match receiver.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) if started.elapsed() < PATIENCE => return false,
            Err(_) => None,
        };
        if let Some(finish) = finish.take() {
            finish(env, result);
        }
        true
    });
    env.framework_state.game_kit.online.push(online);
}

/// Called regularly on the main thread.
pub fn tick(env: &mut Environment) {
    if env.framework_state.game_kit.online.is_empty() {
        return;
    }
    let online = std::mem::take(&mut env.framework_state.game_kit.online);
    for mut request in online {
        if !request(env) {
            env.framework_state.game_kit.online.push(request);
        }
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation _touchHLE_GKCallbacks: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    nil
}

+ (())deliver {
    let Some(pending) = env.framework_state.game_kit.callbacks.pop_front() else {
        return;
    };
    let Pending { block, arguments: [a, b, c] } = pending;
    // The function pointer of a block is after its "isa", flags and a
    // reserved word. <https://clang.llvm.org/docs/Block-ABI-Apple.html>
    let words: ConstPtr<u32> = block.cast();
    let invoke = GuestFunction::from_addr_with_thumb_bit(env.mem.read(words + 3));
    () = invoke.call_from_host(env, (block, a, b, c));
    for argument in [a, b, c] {
        release(env, argument);
    }
    _Block_release(env, block);
}

@end

};

/// Calls a block soon, on the main thread. Arguments that the block doesn't
/// have must be `nil`; they are in registers that it ignores.
pub fn call_later(env: &mut Environment, block: id, arguments: [id; 3]) {
    if block == nil {
        return;
    }
    let block = _Block_copy(env, block.cast().cast_const());
    for argument in arguments {
        retain(env, argument);
    }
    let state: &mut State = &mut env.framework_state.game_kit;
    state.callbacks.push_back(Pending { block, arguments });
    let deliver = env
        .objc
        .register_host_selector("deliver".to_string(), &mut env.mem);
    () = msg_class![env; _touchHLE_GKCallbacks performSelectorOnMainThread:deliver
                                                                withObject:nil
                                                             waitUntilDone:false];
}

/// An autoreleased error of `GKErrorDomain`.
pub fn error(env: &mut Environment, code: NSInteger, description: &'static str) -> id {
    let domain = ns_string::get_static_str(env, "GKErrorDomain");
    let key = ns_string::get_static_str(env, "NSLocalizedDescription");
    let value = ns_string::get_static_str(env, description);
    let info: id = msg_class![env; NSDictionary dictionaryWithObject:value forKey:key];
    msg_class![env; NSError errorWithDomain:domain code:code userInfo:info]
}

/// The error for a request that needs a signed-in player, or `nil` if there is
/// one.
pub fn authentication_error(env: &mut Environment) -> id {
    if env.options.game_center_authenticated {
        nil
    } else {
        error(
            env,
            GKErrorNotAuthenticated,
            "The requested operation could not be completed because local player \
             has not been authenticated.",
        )
    }
}
