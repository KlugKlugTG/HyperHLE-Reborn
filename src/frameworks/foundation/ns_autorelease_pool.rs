/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSAutoreleasePool`.

use crate::objc::{id, msg, msg_super, objc_classes, release, ClassExports, HostObject, NSZonePtr};
use crate::{Environment, ThreadId};
use std::collections::HashMap;

#[derive(Default)]
pub struct State {
    pool_stacks: HashMap<ThreadId, Vec<id>>,
}
impl State {
    fn get(env: &mut Environment) -> &mut Self {
        &mut env.framework_state.foundation.ns_autorelease_pool
    }
}

#[derive(Default)]
struct NSAutoreleasePoolHostObject {
    original_thread: ThreadId,
    /// This is allowed to contain duplicates, which get released several times!
    objects: Vec<id>,
}
impl HostObject for NSAutoreleasePoolHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSAutoreleasePool: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSAutoreleasePoolHostObject {
        original_thread: env.current_thread,
        objects: Vec::new(),
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())addObject:(id)obj {
    let current_thread = env.current_thread;
    if let Some(current_pool) = State::get(env)
        .pool_stacks
        .get(&current_thread)
        .and_then(|pool_stack| pool_stack.last().copied())
    {
        msg![env; current_pool addObject:obj]
    } else {
        log_dbg!(
            "Warning: no active NSAutoreleasePool, leaking {:?}, current thread {}",
            obj,
            current_thread
        );
    }
}

- (id)init {
    let current_thread = env.current_thread;
    env.objc.borrow_mut::<NSAutoreleasePoolHostObject>(this).original_thread = current_thread;
    let pool_stack = State::get(env).pool_stacks
        .entry(current_thread)
        .or_default();
    pool_stack.push(this);
    log_dbg!("New pool: {:?}, current thread {}", this, current_thread);
    this
}

- (())addObject:(id)obj {
    env.objc.borrow_mut::<NSAutoreleasePoolHostObject>(this).objects.push(obj);
    crate::mem::trace_event(obj.to_bits(), "autorelease", 0);
}

- (id)retain {
    // Per Cocoa docs, sending retain to an NSAutoreleasePool throws an
    // exception. We don't have full exception support; log and return self
    // without bumping the refcount so the guest stays alive.
    log!(
        "Warning: -[{:?} (NSAutoreleasePool) retain] is not allowed; returning self.",
        this
    );
    this
}
- (id)autorelease {
    // Same situation as `retain` above — Cocoa would raise here. Log and
    // return self instead of panicking the host.
    log!(
        "Warning: -[{:?} (NSAutoreleasePool) autorelease] is not allowed; returning self.",
        this
    );
    this
}

- (i32)intValue {
    // Workaround: Некоторые старые игры имеют баги с висячими указателями
    // (dangling pointers).
    // Они обращаются к пулу автоосвобождения, думая, что это NSNumber.
    // Мы возвращаем 0, чтобы игра корректно продолжила работу без спама в
    // логах.
    0
}

- (())drain {
    msg![env; this release]
}

- (())release {
    // A stale release on another thread must not pop the owner's stack.
    // Check before NSObject decrements the pool's retain count.
    let owner = env.objc.borrow::<NSAutoreleasePoolHostObject>(this).original_thread;
    if owner != env.current_thread {
        log!("Ignoring release of pool {:?} owned by thread {} on thread {}",
             this, owner, env.current_thread);
        return;
    }
    msg_super![env; this release]
}

- (())dealloc {
    let thread = env.current_thread;
    let stack = State::get(env).pool_stacks.entry(thread).or_default();
    let Some(index) = stack.iter().rposition(|&pool| pool == this) else {
        // An allocated but uninitialized pool has no stack entry.
        env.objc.dealloc_object(this, &mut env.mem);
        return;
    };

    // Like objc4's releaseUntil, revisit the top after every release.
    // A deallocator can autorelease more objects or create another pool.
    // Keep the pool alive until its last release has returned.
    loop {
        let stack = &State::get(env).pool_stacks[&thread];
        if stack.get(index) != Some(&this) {
            break;
        }
        let pool = *stack.last().unwrap();
        let host = env.objc.borrow_mut::<NSAutoreleasePoolHostObject>(pool);
        if let Some(object) = host.objects.pop() {
            release(env, object);
            continue;
        }
        State::get(env).pool_stacks.get_mut(&thread).unwrap().pop();
        if pool != this {
            _ = env.objc.decrement_refcount(pool);
        }
        env.objc.dealloc_object(pool, &mut env.mem);
        if pool == this {
            break;
        }
    }
}

@end

};
