/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CFRunLoop`.
//!
//! This is not even toll-free bridged to `NSRunLoop` in Apple's implementation,
//! but here it is the same type.

use crate::abi::CallFromHost;
use crate::abi::GuestFunction;
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::core_foundation::cf_allocator::{kCFAllocatorDefault, CFAllocatorRef};
use crate::frameworks::core_foundation::time::{CFAbsoluteTime, CFTimeInterval};
use crate::frameworks::core_foundation::{CFIndex, CFRelease, CFRetain, CFTypeRef};
use crate::frameworks::foundation::ns_run_loop;
use crate::frameworks::foundation::ns_string;
use crate::mem::{ConstVoidPtr, MutPtr, MutVoidPtr, SafeRead};
use crate::objc::{
    id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
};
use crate::Environment;

pub type CFRunLoopRef = CFTypeRef;
pub type CFRunLoopMode = super::cf_string::CFStringRef;
pub type CFRunLoopSourceRef = CFTypeRef;
pub type CFRunLoopObserverRef = CFTypeRef;
pub type CFRunLoopTimerRef = CFTypeRef;

/// `CFRunLoopSourceContext` (version 0). Mirrors the public C declaration in
/// `<CoreFoundation/CFRunLoop.h>`.
#[repr(C, packed)]
pub struct CFRunLoopSourceContext {
    pub version: CFIndex,
    pub info: MutVoidPtr,
    pub retain: GuestFunction,
    pub release: GuestFunction,
    pub copyDescription: GuestFunction,
    pub equal: GuestFunction,
    pub hash: GuestFunction,
    pub schedule: GuestFunction,
    pub cancel: GuestFunction,
    pub perform: GuestFunction,
}
unsafe impl SafeRead for CFRunLoopSourceContext {}

#[derive(Default)]
pub struct CFRunLoopSourceHostObject {
    pub version: CFIndex,
    pub info: MutVoidPtr,
    pub retain: GuestFunction,
    pub release: GuestFunction,
    pub copy_description: GuestFunction,
    pub equal: GuestFunction,
    pub hash: GuestFunction,
    pub schedule: GuestFunction,
    pub cancel: GuestFunction,
    pub perform: GuestFunction,
    pub order: i32,
    pub valid: bool,
    pub signaled: bool,
}
impl HostObject for CFRunLoopSourceHostObject {}

/// `CFRunLoopObserverContext` (version 0), from `<CoreFoundation/CFRunLoop.h>`.
#[repr(C, packed)]
pub struct CFRunLoopObserverContext {
    pub version: CFIndex,
    pub info: MutVoidPtr,
    pub retain: GuestFunction,
    pub release: GuestFunction,
    pub copyDescription: GuestFunction,
}
unsafe impl SafeRead for CFRunLoopObserverContext {}

#[derive(Default)]
pub struct CFRunLoopObserverHostObject {
    block: ConstVoidPtr,
    pub activities: CFRunLoopActivity,
    pub repeats: bool,
    pub order: i32,
    pub callout: GuestFunction,
    pub release: GuestFunction,
    pub info: MutVoidPtr,
    pub valid: bool,
}
impl HostObject for CFRunLoopObserverHostObject {}

// CFRunLoopRunResult
const kCFRunLoopRunFinished: i32 = 1;
const kCFRunLoopRunStopped: i32 = 2;
const kCFRunLoopRunTimedOut: i32 = 3;
const kCFRunLoopRunHandledSource: i32 = 4;

// CFRunLoopActivity flags
pub(crate) type CFRunLoopActivity = u32;
pub(crate) const kCFRunLoopEntry: CFRunLoopActivity = 1 << 0;
pub(crate) const kCFRunLoopBeforeTimers: CFRunLoopActivity = 1 << 1;
pub(crate) const kCFRunLoopBeforeSources: CFRunLoopActivity = 1 << 2;
pub(crate) const kCFRunLoopBeforeWaiting: CFRunLoopActivity = 1 << 5;
pub(crate) const kCFRunLoopAfterWaiting: CFRunLoopActivity = 1 << 6;
pub(crate) const kCFRunLoopExit: CFRunLoopActivity = 1 << 7;

pub const kCFRunLoopCommonModes: &str = "kCFRunLoopCommonModes";
pub const kCFRunLoopDefaultMode: &str = "kCFRunLoopDefaultMode";

pub const CONSTANTS: ConstantExports = &[
    (
        "_kCFRunLoopCommonModes",
        HostConstant::NSString(kCFRunLoopCommonModes),
    ),
    (
        "_kCFRunLoopDefaultMode",
        HostConstant::NSString(kCFRunLoopDefaultMode),
    ),
];

// MARK: - Helpers

fn is_known_mode(_env: &mut Environment, mode: CFRunLoopMode) -> bool {
    // Accept ALL non-nil modes. iOS apps frequently use custom run loop modes
    // (UITrackingRunLoopMode, GSEventReceiveRunLoopMode, etc.) which are all
    // valid. Since our run loop implementation doesn't actually partition
    // sources/timers by mode, every mode is effectively equivalent to the
    // default mode — but rejecting unknown modes caused Astro Shark and other
    // Unity-based games to spin-loop with "unknown mode, skipping" flooding
    // the log.
    if mode.is_null() {
        return false;
    }
    true
}

// MARK: - Retain / Release

pub fn CFRunLoopRetain(env: &mut Environment, rl: CFRunLoopRef) -> CFRunLoopRef {
    if !rl.is_null() {
        CFRetain(env, rl)
    } else {
        rl
    }
}

pub fn CFRunLoopRelease(env: &mut Environment, rl: CFRunLoopRef) {
    if !rl.is_null() {
        CFRelease(env, rl);
    }
}

// MARK: - Accessors

fn CFRunLoopGetCurrent(env: &mut Environment) -> CFRunLoopRef {
    msg_class![env; NSRunLoop currentRunLoop]
}

pub fn CFRunLoopGetMain(env: &mut Environment) -> CFRunLoopRef {
    msg_class![env; NSRunLoop mainRunLoop]
}

fn CFRunLoopCopyCurrentMode(env: &mut Environment, rl: CFRunLoopRef) -> CFRunLoopMode {
    let mode = env
        .objc
        .borrow::<ns_run_loop::NSRunLoopHostObject>(rl)
        .current_mode
        .clone();
    mode.map_or(nil, |mode| ns_string::from_rust_string(env, mode))
}

fn CFRunLoopCopyAllModes(env: &mut Environment, _rl: CFRunLoopRef) -> CFTypeRef {
    // Return an array containing only the default mode.
    let mode = ns_string::get_static_str(env, kCFRunLoopDefaultMode);
    let arr: id = msg_class![env; NSArray arrayWithObject:mode];
    arr
}

fn CFRunLoopContainsSource(
    env: &mut Environment,
    rl: CFRunLoopRef,
    source: CFRunLoopSourceRef,
    mode: CFRunLoopMode,
) -> bool {
    if rl == nil || mode == nil || !CFRunLoopSourceIsValid(env, source) {
        return false;
    }
    let mode = ns_string::to_rust_string(env, mode);
    env.objc
        .borrow::<ns_run_loop::NSRunLoopHostObject>(rl)
        .sources
        .iter()
        .any(|(s, m)| *s == source && m == mode.as_ref())
}

fn CFRunLoopContainsObserver(
    env: &mut Environment,
    rl: CFRunLoopRef,
    observer: CFRunLoopObserverRef,
    _mode: CFRunLoopMode,
) -> bool {
    if rl.is_null() || observer.is_null() {
        return false;
    }
    env.objc
        .borrow::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .observers
        .contains(&observer)
}

/// `Boolean CFRunLoopContainsTimer(CFRunLoopRef rl, CFRunLoopTimerRef timer,
///     CFRunLoopMode mode)`
///
/// Returns whether `timer` is scheduled in `rl`. touchHLE's run loop keeps a
/// single timer list and ignores modes (see [CFRunLoopRunInMode] and
/// `-[NSRunLoop addTimer:forMode:]`), so the mode is ignored here too.
///
/// This used to be a stub that always answered `false`. Apps use it to decide
/// whether a timer still has to be invalidated: HYBRID (#424) only invalidates
/// and releases its per-stream audio poll timer when the run loop still
/// contains it, so the stub left the timer scheduled. It then fired after the
/// stream had been freed, the poll queried the deleted source (source 0),
/// OpenAL reported `AL_INVALID_NAME`, and the app's own error check called
/// `assert(0)` — the reported random in-game crash.
fn CFRunLoopContainsTimer(
    env: &mut Environment,
    rl: CFRunLoopRef,
    timer: CFRunLoopTimerRef,
    _mode: CFRunLoopMode,
) -> bool {
    ns_run_loop::contains_timer(env, rl, timer)
}

fn CFRunLoopIsWaiting(_env: &mut Environment, _rl: CFRunLoopRef) -> bool {
    false
}

// MARK: - Run

fn CFRunLoopRun(env: &mut Environment) {
    let rl = CFRunLoopGetCurrent(env);
    let _: () = msg![env; rl run];
}

fn CFRunLoopRunInMode(
    env: &mut Environment,
    mode: CFRunLoopMode,
    seconds: CFTimeInterval,
    return_after_source_handled: bool,
) -> i32 {
    // touchHLE's run loop is mode-agnostic: NSRunLoop stores its timers and
    // sources in a single global list and `addTimer:forMode:` ignores the mode
    // entirely. Engines like Unity drive their main loop through a private
    // run-loop mode, so bailing out for any non-default mode used to make every
    // such call a no-op. That both spammed the log and, more importantly,
    // starved the run loop: CATransactions never committed, UIKit events and
    // timers never fired, and scene/asset-load completion handlers scheduled on
    // the run loop never ran (e.g. My Talking Tom never rendering its room
    // background, only the clear colour). Treat an unknown mode the same as the
    // default mode instead of skipping.
    if !is_known_mode(env, mode) {
        return kCFRunLoopRunFinished;
    }
    let current = CFRunLoopGetCurrent(env);
    let mode = ns_string::to_rust_string(env, mode).into_owned();
    // A nonpositive timeout polls ready sources without waiting. Keep
    // this distinct from a single app-picker iteration with no deadline.
    let limit = ns_run_loop::guest_unix_seconds(env) + seconds.max(0.0);
    let host = env
        .objc
        .borrow_mut::<ns_run_loop::NSRunLoopHostObject>(current);
    let previous = host.current_mode.replace(mode);
    let result = ns_run_loop::run_activation(
        env,
        current,
        false,
        Some(limit),
        return_after_source_handled,
    );
    env.objc
        .borrow_mut::<ns_run_loop::NSRunLoopHostObject>(current)
        .current_mode = previous;
    match result {
        ns_run_loop::RunResult::Stopped => kCFRunLoopRunStopped,
        ns_run_loop::RunResult::TimedOut => kCFRunLoopRunTimedOut,
        ns_run_loop::RunResult::HandledSource => kCFRunLoopRunHandledSource,
    }
}

fn CFRunLoopStop(env: &mut Environment, rl: CFRunLoopRef) {
    if rl.is_null() {
        return;
    }
    let host = env.objc.borrow_mut::<ns_run_loop::NSRunLoopHostObject>(rl);
    if env.options.ignore_main_runloop_stop && host.owner_thread == 0 {
        return;
    }
    if host.activations.stop() {
        log_dbg!(
            "CFRunLoopStop: ending active invocation on thread {}",
            host.owner_thread
        );
        CFRunLoopWakeUp(env, rl);
    }
}

fn CFRunLoopWakeUp(env: &mut Environment, rl: CFRunLoopRef) {
    let thread = env
        .objc
        .borrow::<ns_run_loop::NSRunLoopHostObject>(rl)
        .owner_thread;
    if matches!(
        env.threads[thread].blocked_by,
        crate::environment::ThreadBlock::Sleeping(_)
    ) {
        env.threads[thread].blocked_by = crate::environment::ThreadBlock::NotBlocked;
    }
}

fn CFRunLoopAddCommonMode(env: &mut Environment, rl: CFRunLoopRef, mode: CFRunLoopMode) {
    let mode = ns_string::to_rust_string(env, mode).into_owned();
    env.objc
        .borrow_mut::<ns_run_loop::NSRunLoopHostObject>(rl)
        .common_modes
        .insert(mode);
}

// Blocks are copied at submission and run on the specified run loop in one
// of the requested modes. Submission itself does not wake the run loop.
// https://github.com/swiftlang/swift-corelibs-foundation/blob/main/Sources/CoreFoundation/CFRunLoop.c
fn CFRunLoopPerformBlock(
    env: &mut Environment,
    rl: CFRunLoopRef,
    modes: CFTypeRef,
    block: MutVoidPtr,
) {
    if block.is_null() {
        return;
    }
    let string = env.objc.get_known_class("NSString", &mut env.mem);
    let is_string: bool = msg![env; modes isKindOfClass:string];
    let modes = if is_string {
        vec![ns_string::to_rust_string(env, modes).into_owned()]
    } else {
        let count: i32 = msg![env; modes count];
        (0..count)
            .map(|index| {
                let mode: id = msg![env; modes objectAtIndex:(index as u32)];
                ns_string::to_rust_string(env, mode).into_owned()
            })
            .collect()
    };
    let block = crate::libc::blocks::_Block_copy(env, block.cast_const()).cast_mut();
    env.objc
        .borrow_mut::<ns_run_loop::NSRunLoopHostObject>(rl)
        .blocks
        .push((modes, block));
}

// MARK: - Sources

fn CFRunLoopAddSource(
    env: &mut Environment,
    rl: CFRunLoopRef,
    source: CFRunLoopSourceRef,
    mode: CFRunLoopMode,
) {
    if rl.is_null() || source.is_null() {
        return;
    }
    if !is_known_mode(env, mode) {
        log_dbg!("CFRunLoopAddSource: ignoring unknown mode");
        return;
    }
    if !CFRunLoopSourceIsValid(env, source) || CFRunLoopContainsSource(env, rl, source, mode) {
        return;
    }
    let name = ns_string::to_rust_string(env, mode).into_owned();
    CFRetain(env, source);
    env.objc
        .borrow_mut::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .sources
        .push((source, name));
    let schedule = env
        .objc
        .borrow::<CFRunLoopSourceHostObject>(source)
        .schedule;
    let info = env.objc.borrow::<CFRunLoopSourceHostObject>(source).info;
    if !schedule.to_ptr().is_null() {
        let _: () = schedule.call_from_host(env, (info, rl, mode));
    }
}

fn CFRunLoopRemoveSource(
    env: &mut Environment,
    rl: CFRunLoopRef,
    source: CFRunLoopSourceRef,
    mode: CFRunLoopMode,
) {
    if rl.is_null() || source.is_null() {
        return;
    }
    if mode == nil {
        return;
    }
    let name = ns_string::to_rust_string(env, mode);
    let pos = env
        .objc
        .borrow::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .sources
        .iter()
        .position(|(s, m)| *s == source && m == name.as_ref());
    let Some(pos) = pos else { return };
    env.objc
        .borrow_mut::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .sources
        .remove(pos);
    let cancel = env.objc.borrow::<CFRunLoopSourceHostObject>(source).cancel;
    let info = env.objc.borrow::<CFRunLoopSourceHostObject>(source).info;
    if !cancel.to_ptr().is_null() {
        let _: () = cancel.call_from_host(env, (info, rl, mode));
    }
    CFRelease(env, source);
}

fn CFRunLoopSourceCreate(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    order: i32,
    context_ptr: MutPtr<CFRunLoopSourceContext>,
) -> CFRunLoopSourceRef {
    if !(allocator == kCFAllocatorDefault || env.mem.read(allocator).is_system_default()) {
        log!("CFRunLoopSourceCreate: non-default allocator unsupported, returning null");
        return nil;
    }
    if context_ptr.is_null() {
        log!("CFRunLoopSourceCreate: NULL context, returning null");
        return nil;
    }
    let context = env.mem.read(context_ptr);
    let version = context.version;
    if version != 0 {
        log!(
            "CFRunLoopSourceCreate: unsupported context version {}, returning null",
            version
        );
        return nil;
    }
    let host = Box::new(CFRunLoopSourceHostObject {
        version,
        info: context.info,
        retain: context.retain,
        release: context.release,
        copy_description: context.copyDescription,
        equal: context.equal,
        hash: context.hash,
        schedule: context.schedule,
        cancel: context.cancel,
        perform: context.perform,
        order,
        valid: true,
        signaled: false,
    });
    let class = env
        .objc
        .get_known_class("_touchHLE_CFRunLoopSource", &mut env.mem);
    let source = env.objc.alloc_object(class, host, &mut env.mem);
    // Retain `info` if the context provides a retain callback (Apple docs).
    let retain_cb = env.objc.borrow::<CFRunLoopSourceHostObject>(source).retain;
    let info = env.objc.borrow::<CFRunLoopSourceHostObject>(source).info;
    if !retain_cb.to_ptr().is_null() {
        let retained: MutVoidPtr = retain_cb.call_from_host(env, (info,));
        env.objc
            .borrow_mut::<CFRunLoopSourceHostObject>(source)
            .info = retained;
    }
    source
}

fn CFRunLoopSourceRetain(env: &mut Environment, source: CFRunLoopSourceRef) -> CFRunLoopSourceRef {
    if !source.is_null() {
        CFRetain(env, source)
    } else {
        source
    }
}

fn CFRunLoopSourceRelease(env: &mut Environment, source: CFRunLoopSourceRef) {
    if !source.is_null() {
        CFRelease(env, source);
    }
}

fn CFRunLoopSourceInvalidate(env: &mut Environment, source: CFRunLoopSourceRef) {
    if source.is_null() {
        return;
    }
    env.objc
        .borrow_mut::<CFRunLoopSourceHostObject>(source)
        .valid = false;
}

fn CFRunLoopSourceIsValid(env: &mut Environment, source: CFRunLoopSourceRef) -> bool {
    if source.is_null() {
        return false;
    }
    env.objc.borrow::<CFRunLoopSourceHostObject>(source).valid
}

fn CFRunLoopSourceSignal(env: &mut Environment, source: CFRunLoopSourceRef) {
    if source.is_null() {
        return;
    }
    env.objc
        .borrow_mut::<CFRunLoopSourceHostObject>(source)
        .signaled = true;
}

// Snapshot only ready sources. Callbacks may remove or signal sources
// (including themselves) and enter a nested loop.
pub(crate) fn perform_sources(env: &mut Environment, rl: id, once: bool) -> bool {
    let ready = |source: &CFRunLoopSourceHostObject| {
        source.valid && source.signaled && !source.perform.to_ptr().is_null()
    };
    let mut pending = Vec::new();
    let state = env.objc.borrow::<ns_run_loop::NSRunLoopHostObject>(rl);
    for (source, mode) in &state.sources {
        let host = env.objc.borrow::<CFRunLoopSourceHostObject>(*source);
        if ready(host) && state.accepts_mode(mode) && !pending.contains(&(host.order, *source)) {
            pending.push((host.order, *source));
        }
    }
    pending.sort_by_key(|&(order, _)| order);
    for &(_, source) in &pending {
        retain(env, source);
    }
    let mut handled = false;
    for (_, source) in pending {
        let state = env.objc.borrow::<ns_run_loop::NSRunLoopHostObject>(rl);
        if !(once && handled)
            && !env.is_guest_termination_requested()
            && state
                .sources
                .iter()
                .any(|(s, m)| *s == source && state.accepts_mode(m))
        {
            let host = env.objc.borrow_mut::<CFRunLoopSourceHostObject>(source);
            if ready(host) {
                host.signaled = false;
                let (perform, info) = (host.perform, host.info);
                let _: () = perform.call_from_host(env, (info,));
                handled = true;
            }
        }
        release(env, source);
    }
    handled
}

fn CFRunLoopSourceGetOrder(env: &mut Environment, source: CFRunLoopSourceRef) -> i32 {
    if source.is_null() {
        return 0;
    }
    env.objc.borrow::<CFRunLoopSourceHostObject>(source).order
}

fn CFRunLoopSourceGetContext(
    env: &mut Environment,
    source: CFRunLoopSourceRef,
    ctx_out: MutPtr<CFRunLoopSourceContext>,
) {
    if source.is_null() || ctx_out.is_null() {
        return;
    }
    let host = env.objc.borrow::<CFRunLoopSourceHostObject>(source);
    let ctx = CFRunLoopSourceContext {
        version: host.version,
        info: host.info,
        retain: host.retain,
        release: host.release,
        copyDescription: host.copy_description,
        equal: host.equal,
        hash: host.hash,
        schedule: host.schedule,
        cancel: host.cancel,
        perform: host.perform,
    };
    env.mem.write(ctx_out, ctx);
}

// MARK: - Observers

fn CFRunLoopAddObserver(
    env: &mut Environment,
    rl: CFRunLoopRef,
    observer: CFRunLoopObserverRef,
    mode: CFRunLoopMode,
) {
    if rl.is_null() || observer.is_null() {
        return;
    }
    if !is_known_mode(env, mode) {
        log_dbg!("CFRunLoopAddObserver: ignoring unknown mode");
        return;
    }
    let already_contains = env
        .objc
        .borrow::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .observers
        .contains(&observer);
    if already_contains {
        return;
    }
    CFRetain(env, observer);
    env.objc
        .borrow_mut::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .observers
        .push(observer);
}

fn CFRunLoopRemoveObserver(
    env: &mut Environment,
    rl: CFRunLoopRef,
    observer: CFRunLoopObserverRef,
    _mode: CFRunLoopMode,
) {
    if rl.is_null() || observer.is_null() {
        return;
    }
    let pos = env
        .objc
        .borrow::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .observers
        .iter()
        .position(|&o| o == observer);
    let Some(pos) = pos else { return };
    env.objc
        .borrow_mut::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(rl)
        .observers
        .remove(pos);
    CFRelease(env, observer);
}

fn CFRunLoopObserverCreate(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    activities: CFRunLoopActivity,
    repeats: bool,
    order: i32,
    callout: MutVoidPtr, // CFRunLoopObserverCallBack
    context: MutPtr<CFRunLoopObserverContext>,
) -> CFRunLoopObserverRef {
    if !(allocator == kCFAllocatorDefault
        || (!allocator.is_null() && env.mem.read(allocator).is_system_default()))
    {
        log!("CFRunLoopObserverCreate: non-default allocator unsupported, returning null");
        return nil;
    }
    if callout.is_null() {
        log!("CFRunLoopObserverCreate: NULL callout, returning null");
        return nil;
    }
    let (info, retain_cb, release_cb) = if context.is_null() {
        (
            MutVoidPtr::null(),
            GuestFunction::null_ptr(),
            GuestFunction::null_ptr(),
        )
    } else {
        let context = env.mem.read(context);
        // The context is `#[repr(C, packed)]`; copy each field before using
        // it so no unaligned reference is formed (e.g. by the log macro).
        let version = context.version;
        let info = context.info;
        let retain_cb = context.retain;
        let release_cb = context.release;
        if version != 0 {
            log!(
                "CFRunLoopObserverCreate: unsupported context version {}, returning null",
                version
            );
            return nil;
        }
        (info, retain_cb, release_cb)
    };
    let class = env
        .objc
        .get_known_class("_touchHLE_CFRunLoopObserver", &mut env.mem);
    let observer = env.objc.alloc_object(
        class,
        Box::new(CFRunLoopObserverHostObject {
            block: ConstVoidPtr::null(),
            activities,
            repeats,
            order,
            callout: GuestFunction::from_addr_with_thumb_bit(callout.to_bits()),
            release: release_cb,
            info,
            valid: true,
        }),
        &mut env.mem,
    );
    if !retain_cb.to_ptr().is_null() {
        let retained: MutVoidPtr = retain_cb.call_from_host(env, (info,));
        env.objc
            .borrow_mut::<CFRunLoopObserverHostObject>(observer)
            .info = retained;
    }
    observer
}

fn CFRunLoopObserverCreateWithHandler(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    activities: CFRunLoopActivity,
    repeats: bool,
    order: i32,
    handler: ConstVoidPtr,
) -> CFRunLoopObserverRef {
    if handler.is_null() || !(allocator == kCFAllocatorDefault
        || env.mem.read(allocator).is_system_default())
    {
        return nil;
    }
    let block = crate::libc::blocks::_Block_copy(env, handler);
    let invoke = env.mem.read(block.cast::<u32>() + 3u32);
    let class = env.objc.get_known_class("_touchHLE_CFRunLoopObserver", &mut env.mem);
    env.objc.alloc_object(class, Box::new(CFRunLoopObserverHostObject {
        activities,
        repeats,
        order,
        block,
        callout: GuestFunction::from_addr_with_thumb_bit(invoke),
        valid: true,
        ..Default::default()
    }), &mut env.mem)
}

/// Invokes the observers attached to `run_loop` for one run-loop activity, in
/// the order Apple describes (registration order is a close enough stand-in
/// for `order`). Non-repeating observers are invalidated after their first
/// call.
pub(crate) fn fire_observers(env: &mut Environment, run_loop: id, activity: CFRunLoopActivity) {
    let observers = env
        .objc
        .borrow::<crate::frameworks::foundation::ns_run_loop::NSRunLoopHostObject>(run_loop)
        .observers
        .clone();
    for observer in observers {
        retain(env, observer);
        let (valid, activities, repeats, callout, info, block) = {
            let host = env.objc.borrow::<CFRunLoopObserverHostObject>(observer);
            (
                host.valid,
                host.activities,
                host.repeats,
                host.callout,
                host.info,
                host.block,
            )
        };
        if valid && activities & activity != 0 && !callout.to_ptr().is_null() {
            if !repeats {
                env.objc
                    .borrow_mut::<CFRunLoopObserverHostObject>(observer)
                    .valid = false;
            }
            if block.is_null() {
                let _: () = callout.call_from_host(env, (observer, activity, info));
            } else {
                let _: () = callout.call_from_host(env, (block, observer, activity));
            }
        }
        release(env, observer);
    }
}

fn CFRunLoopObserverRetain(
    env: &mut Environment,
    observer: CFRunLoopObserverRef,
) -> CFRunLoopObserverRef {
    if !observer.is_null() {
        CFRetain(env, observer)
    } else {
        observer
    }
}

fn CFRunLoopObserverRelease(env: &mut Environment, observer: CFRunLoopObserverRef) {
    if !observer.is_null() {
        CFRelease(env, observer);
    }
}

fn CFRunLoopObserverIsValid(env: &mut Environment, observer: CFRunLoopObserverRef) -> bool {
    if observer.is_null() {
        return false;
    }
    env.objc
        .borrow::<CFRunLoopObserverHostObject>(observer)
        .valid
}

fn CFRunLoopObserverInvalidate(env: &mut Environment, observer: CFRunLoopObserverRef) {
    if observer.is_null() {
        return;
    }
    env.objc
        .borrow_mut::<CFRunLoopObserverHostObject>(observer)
        .valid = false;
}

fn CFRunLoopObserverGetActivities(
    env: &mut Environment,
    observer: CFRunLoopObserverRef,
) -> CFRunLoopActivity {
    if observer.is_null() {
        return 0;
    }
    env.objc
        .borrow::<CFRunLoopObserverHostObject>(observer)
        .activities
}

fn CFRunLoopObserverDoesRepeat(env: &mut Environment, observer: CFRunLoopObserverRef) -> bool {
    if observer.is_null() {
        return false;
    }
    env.objc
        .borrow::<CFRunLoopObserverHostObject>(observer)
        .repeats
}

fn CFRunLoopObserverGetOrder(env: &mut Environment, observer: CFRunLoopObserverRef) -> i32 {
    if observer.is_null() {
        return 0;
    }
    env.objc
        .borrow::<CFRunLoopObserverHostObject>(observer)
        .order
}

// MARK: - Timers

fn CFRunLoopAddTimer(
    env: &mut Environment,
    rl: CFRunLoopRef,
    timer: CFRunLoopTimerRef,
    mode: CFRunLoopMode,
) {
    if rl.is_null() || timer.is_null() {
        return;
    }

    // Как сказано в заголовке файла: в touchHLE CFRunLoop и NSRunLoop — это
    // один и тот же тип.
    // Поэтому мы честно пробрасываем вызов напрямую в NSRunLoop, который умеет
    // работать с таймерами.
    let _: () = msg![env; rl addTimer:timer forMode:mode];
}

fn CFRunLoopRemoveTimer(
    env: &mut Environment,
    rl: CFRunLoopRef,
    timer: CFRunLoopTimerRef,
    _mode: CFRunLoopMode,
) {
    // TODO: modes. Removing a timer from a run loop doesn't invalidate it.
    if rl.is_null() || timer.is_null() {
        return;
    }
    ns_run_loop::remove_timer(env, rl, timer);
}

fn CFRunLoopTimerRetain(env: &mut Environment, timer: CFRunLoopTimerRef) -> CFRunLoopTimerRef {
    if !timer.is_null() {
        CFRetain(env, timer)
    } else {
        timer
    }
}

fn CFRunLoopTimerRelease(env: &mut Environment, timer: CFRunLoopTimerRef) {
    if !timer.is_null() {
        CFRelease(env, timer);
    }
}

// CFRunLoopTimer is toll-free bridged to NSTimer, and CFRunLoopTimerCreate
// returns an NSTimer, so the accessors below just message the timer.

fn CFRunLoopTimerIsValid(env: &mut Environment, timer: CFRunLoopTimerRef) -> bool {
    msg![env; timer isValid]
}

fn CFRunLoopTimerInvalidate(env: &mut Environment, timer: CFRunLoopTimerRef) {
    let _: () = msg![env; timer invalidate];
}

/// `CFAbsoluteTime CFRunLoopTimerGetNextFireDate(CFRunLoopTimerRef timer)`
fn CFRunLoopTimerGetNextFireDate(
    env: &mut Environment,
    timer: CFRunLoopTimerRef,
) -> CFAbsoluteTime {
    let date: id = msg![env; timer fireDate];
    msg![env; date timeIntervalSinceReferenceDate]
}

/// `void CFRunLoopTimerSetNextFireDate(CFRunLoopTimerRef timer,
///     CFAbsoluteTime fireDate)`
///
/// Equivalent to `-[NSTimer setFireDate:]` for a date given as seconds since
/// the reference date (1 January 2001). See CFRunLoop.h and
/// https://developer.apple.com/documentation/corefoundation/1543570-cfrunlooptimersetnextfiredate
/// PAC-MAN Remix schedules every frame this way on an NSTimer whose interval
/// is effectively infinite.
fn CFRunLoopTimerSetNextFireDate(
    env: &mut Environment,
    timer: CFRunLoopTimerRef,
    fire_date: CFAbsoluteTime,
) {
    let date: id = msg_class![env; NSDate dateWithTimeIntervalSinceReferenceDate:fire_date];
    let _: () = msg![env; timer setFireDate:date];
}

fn CFRunLoopTimerGetInterval(env: &mut Environment, timer: CFRunLoopTimerRef) -> CFTimeInterval {
    msg![env; timer timeInterval]
}

fn CFRunLoopTimerDoesRepeat(env: &mut Environment, timer: CFRunLoopTimerRef) -> bool {
    // CF reports a timer as repeating when its interval is positive, and
    // -[NSTimer timeInterval] is 0 for non-repeating timers.
    CFRunLoopTimerGetInterval(env, timer) > 0.0
}

fn CFRunLoopTimerGetOrder(_env: &mut Environment, _timer: CFRunLoopTimerRef) -> i32 {
    0
}

pub const FUNCTIONS: FunctionExports = &[
    // Run loop lifecycle
    export_c_func!(CFRunLoopRetain(_)),
    export_c_func!(CFRunLoopRelease(_)),
    export_c_func!(CFRunLoopGetCurrent()),
    export_c_func!(CFRunLoopGetMain()),
    export_c_func!(CFRunLoopCopyCurrentMode(_)),
    export_c_func!(CFRunLoopCopyAllModes(_)),
    export_c_func!(CFRunLoopIsWaiting(_)),
    export_c_func!(CFRunLoopContainsSource(_, _, _)),
    export_c_func!(CFRunLoopContainsObserver(_, _, _)),
    export_c_func!(CFRunLoopContainsTimer(_, _, _)),
    // Running
    export_c_func!(CFRunLoopRun()),
    export_c_func!(CFRunLoopRunInMode(_, _, _)),
    export_c_func!(CFRunLoopStop(_)),
    export_c_func!(CFRunLoopWakeUp(_)),
    export_c_func!(CFRunLoopAddCommonMode(_, _)),
    export_c_func!(CFRunLoopPerformBlock(_, _, _)),
    // Sources
    export_c_func!(CFRunLoopAddSource(_, _, _)),
    export_c_func!(CFRunLoopRemoveSource(_, _, _)),
    export_c_func!(CFRunLoopSourceCreate(_, _, _)),
    export_c_func!(CFRunLoopSourceRetain(_)),
    export_c_func!(CFRunLoopSourceRelease(_)),
    export_c_func!(CFRunLoopSourceSignal(_)),
    export_c_func!(CFRunLoopSourceIsValid(_)),
    export_c_func!(CFRunLoopSourceInvalidate(_)),
    export_c_func!(CFRunLoopSourceGetOrder(_)),
    export_c_func!(CFRunLoopSourceGetContext(_, _)),
    // Observers
    export_c_func!(CFRunLoopAddObserver(_, _, _)),
    export_c_func!(CFRunLoopRemoveObserver(_, _, _)),
    export_c_func!(CFRunLoopObserverCreate(_, _, _, _, _, _)),
    export_c_func!(CFRunLoopObserverCreateWithHandler(_, _, _, _, _)),
    export_c_func!(CFRunLoopObserverRetain(_)),
    export_c_func!(CFRunLoopObserverRelease(_)),
    export_c_func!(CFRunLoopObserverIsValid(_)),
    export_c_func!(CFRunLoopObserverInvalidate(_)),
    export_c_func!(CFRunLoopObserverGetActivities(_)),
    export_c_func!(CFRunLoopObserverDoesRepeat(_)),
    export_c_func!(CFRunLoopObserverGetOrder(_)),
    // Timers
    export_c_func!(CFRunLoopAddTimer(_, _, _)),
    export_c_func!(CFRunLoopRemoveTimer(_, _, _)),
    // CFRunLoopTimerCreate is exported from cf_run_loop_timer.
    export_c_func!(CFRunLoopTimerRetain(_)),
    export_c_func!(CFRunLoopTimerRelease(_)),
    export_c_func!(CFRunLoopTimerIsValid(_)),
    export_c_func!(CFRunLoopTimerInvalidate(_)),
    export_c_func!(CFRunLoopTimerGetNextFireDate(_)),
    export_c_func!(CFRunLoopTimerSetNextFireDate(_, _)),
    export_c_func!(CFRunLoopTimerGetInterval(_)),
    export_c_func!(CFRunLoopTimerDoesRepeat(_)),
    export_c_func!(CFRunLoopTimerGetOrder(_)),
];

// At the bottom of the file, append (still inside the same Rust module) a
// CLASSES const that declares `_touchHLE_CFRunLoopSource: NSObject` so the
// runtime can dispatch retain/release through env.objc.
pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation _touchHLE_CFRunLoopObserver: NSObject

- (())dealloc {
    let release_cb = env
        .objc
        .borrow::<CFRunLoopObserverHostObject>(this)
        .release;
    let host = env.objc.borrow::<CFRunLoopObserverHostObject>(this);
    let (info, block) = (host.info, host.block);
    if !block.is_null() {
        crate::libc::blocks::_Block_release(env, block);
    }
    if !release_cb.to_ptr().is_null() {
        let _: () = release_cb.call_from_host(env, (info,));
    }
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

@implementation _touchHLE_CFRunLoopSource: NSObject

- (())dealloc {
    // If a release callback was supplied, call it on `info` per Apple docs.
    let release_cb = env
        .objc
        .borrow::<CFRunLoopSourceHostObject>(this)
        .release;
    let info = env.objc.borrow::<CFRunLoopSourceHostObject>(this).info;
    if !release_cb.to_ptr().is_null() {
        let _: () = release_cb.call_from_host(env, (info,));
    }
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

};
