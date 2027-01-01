/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSRunLoop`.
//!
//! Resources:
//! - Apple's [Threading Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/Multithreading/Introduction/Introduction.html)

use super::{ns_port, ns_string, ns_timer, NSTimeInterval};
use crate::dyld::{ConstantExports, HostConstant};
use crate::environment::ThreadId;
use crate::frameworks::audio_toolbox::audio_queue::{handle_audio_queue, AudioQueueRef};
use crate::frameworks::audio_toolbox::audio_services::tick_system_sound_completions;
use crate::frameworks::audio_toolbox::audio_unit::{render_audio_unit_on_run_loop, AudioUnit};
use crate::frameworks::core_animation::ca_transaction;
use crate::frameworks::core_foundation::cf_run_loop::{
    kCFRunLoopCommonModes, kCFRunLoopDefaultMode, CFRunLoopRef,
};
use crate::frameworks::{core_animation, media_player, uikit};
use crate::objc::{
    id, msg, nil, objc_classes, release, retain, Class, ClassExports, HostObject, SEL,
};
use crate::Environment;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// `NSString*`
pub type NSRunLoopMode = id;
// FIXME: Maybe this shouldn't be the same value? See: https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/Multithreading/RunLoopManagement/RunLoopManagement.html
pub const NSRunLoopCommonModes: &str = kCFRunLoopCommonModes;
pub const NSDefaultRunLoopMode: &str = kCFRunLoopDefaultMode;

pub const CONSTANTS: ConstantExports = &[
    (
        "_NSRunLoopCommonModes",
        HostConstant::NSString(NSRunLoopCommonModes),
    ),
    (
        "_NSDefaultRunLoopMode",
        HostConstant::NSString(NSDefaultRunLoopMode),
    ),
];

#[derive(Default)]
pub struct ThreadLocalState {
    run_loop: id,
}

#[derive(Default)]
pub(crate) struct NSRunLoopHostObject {
    audio_units: Vec<AudioUnit>,
    /// Weak reference. Audio queue must remove itself when destroyed (TODO).
    /// They are in no particular order.
    audio_queues: Vec<AudioQueueRef>,
    /// Strong references to `NSTimer*` in no particular order. Timers are owned
    /// by the run loop. The timer must remove itself when invalidated.
    timers: Vec<id>,
    /// Strong references to `CFRunLoopSourceRef` objects (toll-free bridged
    /// via `_touchHLE_CFRunLoopSource`) currently registered in this run
    /// loop, per Apple's CFRunLoopAddSource semantics.
    pub(crate) sources: Vec<(id, String)>,
    /// Strong references to `CFRunLoopObserverRef` objects registered with
    /// this run loop (per CFRunLoopAddObserver semantics).
    pub(crate) observers: Vec<id>,
    /// Strong references to `NSPort*` objects registered via
    /// `-[NSRunLoop addPort:forMode:]`. The run loop owns its scheduled ports
    /// (per Apple's docs), so we retain them here and release on removal.
    /// touchHLE has no Mach message sources, so these ports never deliver
    /// input, but tracking them keeps ownership correct and lets apps that
    /// attach a port purely to keep `-[NSRunLoop run]` alive work.
    ports: Vec<id>,
    pub(crate) activations: Activations,
    pub(crate) owner_thread: ThreadId,
    pub(crate) current_mode: Option<String>,
    pub(crate) common_modes: std::collections::HashSet<String>,
    pub(crate) blocks: Vec<(Vec<String>, crate::mem::MutVoidPtr)>,
}
impl HostObject for NSRunLoopHostObject {}

impl NSRunLoopHostObject {
    pub(crate) fn accepts_mode(&self, candidate: &str) -> bool {
        let mode = self
            .current_mode
            .as_deref()
            .unwrap_or(kCFRunLoopDefaultMode);
        candidate == mode
            || (candidate == kCFRunLoopCommonModes
                && (mode == kCFRunLoopDefaultMode || self.common_modes.contains(mode)))
    }
}

// CFRunLoopStop only affects the innermost active invocation.
// https://developer.apple.com/documentation/corefoundation/cfrunloopstop(_:)
#[derive(Default)]
pub(crate) struct Activations(Vec<bool>);

impl Activations {
    fn enter(&mut self) {
        self.0.push(false);
    }

    fn leave(&mut self) {
        self.0.pop().expect("unbalanced run loop activation");
    }

    pub(crate) fn stop(&mut self) -> bool {
        if let Some(flag) = self.0.last_mut() {
            *flag = true;
            true
        } else {
            false
        }
    }

    fn stopped(&self) -> bool {
        self.0.last() == Some(&true)
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSRunLoop: NSObject

+ (id)mainRunLoop {
    run_loop_for_thread(env, this, 0)
}

+ (id)currentRunLoop {
    run_loop_for_thread(env, this, env.current_thread)
}

// TODO: more accessors

- (id) retain { this }
- (()) release {}
- (id) autorelease { this }

- (bool)runMode:(id)mode beforeDate:(id)limit_date {
    // Run the run loop for one iteration, honouring the caller's time limit.
    // Apps frequently call this in a synchronous spin like:
    //
    //     while (!flag) {
    //         [[NSRunLoop currentRunLoop] runMode:NSDefaultRunLoopMode
    //                                  beforeDate:[NSDate distantFuture]];
    //     }
    //
    // expecting each pass to drain timers/sources (in particular the
    // `performSelectorOnMainThread:withObject:waitUntilDone:` timers we
    // queue with `afterDelay:0.0`). A no-op stub here causes any such app
    // to spin forever in the guest, never letting the scheduled selectors
    // fire (e.g. Angry Birds 1.0 hangs after preloading INGAME_*.pvr
    // because the asset-load completion handler never gets a chance to
    // run). Returning `true` matches the docs ("the input source was
    // processed").
    let time_limit: Option<NSTimeInterval> = if limit_date == nil {
        None
    } else {
        Some(msg![env; limit_date timeIntervalSince1970])
    };
    log_dbg!(
        "[(NSRunLoop*){:?} runMode:_ beforeDate:{:?}] limit={:?}",
        this,
        limit_date,
        time_limit
    );
    let mode = ns_string::to_rust_string(env, mode).into_owned();
    let previous = env.objc.borrow_mut::<NSRunLoopHostObject>(this).current_mode.replace(mode);
    run_run_loop(env, this, /* single_iteration: */ true, time_limit);
    env.objc.borrow_mut::<NSRunLoopHostObject>(this).current_mode = previous;
    true
}

- (CFRunLoopRef)getCFRunLoop {
    // In our implementation these are the same type (they aren't in Apple's).
    this
}

// Adds a port as an input source to the run loop. See:
// https://developer.apple.com/documentation/foundation/nsrunloop/1417511-addport
// touchHLE has no Mach message delivery, so the port never fires an input
// source, but the run loop takes ownership of it (retains it) exactly as
// Cocoa does. Many old games attach a port only to keep `-[NSRunLoop run]`
// from returning immediately; our `run_run_loop` already loops until stopped,
// so this just needs to retain/track the port without crashing.
- (())addPort:(id)port // NSPort*
      forMode:(NSRunLoopMode)mode {
    if port == nil {
        log!("Warning: -[NSRunLoop addPort:nil forMode:] ignored");
        return;
    }
    log_dbg!(
        "[(NSRunLoop*){:?} addPort:{:?} forMode:{:?}]",
        this,
        port,
        mode,
    );
    // Avoid double-retaining the same port for the same run loop.
    if env.objc.borrow::<NSRunLoopHostObject>(this).ports.contains(&port) {
        return;
    }
    ns_port::retain_port(env, port);
    env.objc.borrow_mut::<NSRunLoopHostObject>(this).ports.push(port);
}

// Removes a port previously added with `addPort:forMode:`. See:
// https://developer.apple.com/documentation/foundation/nsrunloop/1408625-removeport
- (())removePort:(id)port // NSPort*
         forMode:(NSRunLoopMode)mode {
    if port == nil {
        return;
    }
    log_dbg!(
        "[(NSRunLoop*){:?} removePort:{:?} forMode:{:?}]",
        this,
        port,
        mode,
    );
    let maybe_idx = env
        .objc
        .borrow::<NSRunLoopHostObject>(this)
        .ports
        .iter()
        .position(|&p| p == port);
    if let Some(idx) = maybe_idx {
        env.objc.borrow_mut::<NSRunLoopHostObject>(this).ports.remove(idx);
        ns_port::release_port(env, port);
    }
}

- (())addTimer:(id)timer // NSTimer*
       forMode:(NSRunLoopMode)mode {
    let _default_mode = ns_string::get_static_str(env, NSDefaultRunLoopMode);
    let _common_modes = ns_string::get_static_str(env, NSRunLoopCommonModes);
    // TODO: handle other modes
    // assert!(msg![env; mode isEqualToString:default_mode] || msg![env; mode
    // isEqualToString:common_modes]);

    log_dbg!(
        "Adding timer {:?} to run loop {:?} with mode {:?}",
        timer,
        this,
        ns_string::to_rust_string(env, mode),
    );

    // FIX: Check if the timer is already in the list. If it is, exit early to
    // prevent duplicate entries and subsequent assertion panics on removal.
    if env.objc.borrow::<NSRunLoopHostObject>(this).timers.contains(&timer) {
        log_dbg!("Timer {:?} is already in run loop {:?}, ignoring duplicate addition.", timer, this);
        return;
    }

    retain(env, timer);

    let host_object = env.objc.borrow_mut::<NSRunLoopHostObject>(this);
    host_object.timers.push(timer);
    ns_timer::set_run_loop(env, timer, this);
}

// `-cancelPerformSelector:target:argument:` removes one request queued by
// `-performSelector:target:argument:order:modes:`. touchHLE does not queue
// such requests (they are dispatched immediately via NSTimer based scheduling
// in NSObject), so there is nothing to cancel here.
- (())cancelPerformSelector:(SEL)_selector target:(id)_target argument:(id)_argument {}

- (())cancelPerformSelectorsWithTarget:(id)target {
        if target == nil {
            return;
        }

        log_dbg!("NSRunLoop: cancelPerformSelectorsWithTarget: {:?}", target);

        // Клонируем список таймеров, так как вызов invalidate приведет к
        // удалению таймера из списка (через remove_timer), что изменит массив.
        let timers = env.objc.borrow::<NSRunLoopHostObject>(this).timers.clone();

        // Делаем локальный retain всех таймеров, чтобы избежать use-after-free,
        // аналогично тому, как это сделано ниже в функции `run_run_loop`.
        for &timer in &timers {
            retain(env, timer);
        }

        for &timer in &timers {
            // Запрашиваем целевой объект у таймера напрямую через сообщение.
            let timer_target: id = msg![env; timer target];

            // Если цель совпадает, инвалидируем таймер (он сам удалится из run
            // loop)
            if timer_target == target {
                log_dbg!("NSRunLoop: invalidating timer {:?} for target {:?}", timer, target);
                let _: () = msg![env; timer invalidate];
            }

            // Отпускаем локальный retain
            release(env, timer);
        }
}

- (())run {
    run_run_loop(env, this, /* single_iteration: */ false, None);
}

- (())runUntilDate:(id)date {
    let time_limit: NSTimeInterval = msg![env; date timeIntervalSince1970];
    run_run_loop(env, this, /* single_iteration: */ false, Some(time_limit));
}

// TODO: other run methods

@end

};

/// For use by Audio Toolbox.
pub fn add_audio_unit(env: &mut Environment, run_loop: id, unit: AudioUnit) {
    env.objc
        .borrow_mut::<NSRunLoopHostObject>(run_loop)
        .audio_units
        .push(unit);
}

/// For use by Audio Toolbox.
pub fn remove_audio_unit(env: &mut Environment, run_loop: id, unit: AudioUnit) -> Result<(), ()> {
    let units = &mut env
        .objc
        .borrow_mut::<NSRunLoopHostObject>(run_loop)
        .audio_units;
    if let Some(unit_idx) = units.iter().position(|&item| item == unit) {
        units.remove(unit_idx);
        Ok(())
    } else {
        Err(())
    }
}

/// For use by Audio Toolbox.
/// TODO: Maybe replace this with a `CFRunLoopObserver` or some other generic
/// mechanism?
/// TODO: Handle run loop modes. Currently assumes the common modes.
pub fn add_audio_queue(env: &mut Environment, run_loop: id, queue: AudioQueueRef) {
    let queues = &mut env
        .objc
        .borrow_mut::<NSRunLoopHostObject>(run_loop)
        .audio_queues;
    if !queues.contains(&queue) {
        queues.push(queue);
    }
}

/// For use by Audio Toolbox.
pub fn remove_audio_queue(env: &mut Environment, run_loop: id, queue: AudioQueueRef) {
    let queues = &mut env
        .objc
        .borrow_mut::<NSRunLoopHostObject>(run_loop)
        .audio_queues;
    if let Some(queue_idx) = queues.iter().position(|&item| item == queue) {
        queues.remove(queue_idx);
    }
}

/// Cancel only requests already pending on this loop. Snapshot and retain
/// them before isEqual: or invalidate can reenter and mutate the timer list.
/// https://developer.apple.com/documentation/objectivec/nsobject-swift.class/cancelpreviousperformrequests(withtarget:selector:object:)
pub(super) fn cancel_delayed_performs(
    env: &mut Environment,
    run_loop: id,
    target: id,
    matching: Option<(SEL, id)>,
) {
    let pending: Vec<_> = env
        .objc
        .borrow::<NSRunLoopHostObject>(run_loop)
        .timers
        .iter()
        .filter_map(|&timer| {
            let host = env.objc.borrow::<ns_timer::NSTimerHostObject>(timer);
            let (selector, argument) = host.delayed_perform?;
            (host.target == target && !host.is_running_callback)
                .then_some((timer, selector, argument))
        })
        .collect();
    for &(timer, _, _) in &pending {
        retain(env, timer);
    }
    for (timer, selector, argument) in pending {
        let matches = match matching {
            None => true,
            Some((sel, object)) if sel == selector => {
                argument == object || (argument != nil && msg![env; argument isEqual:object])
            }
            _ => false,
        };
        if matches {
            let _: () = msg![env; timer invalidate];
        }
        release(env, timer);
    }
}

/// For use by Core Foundation: is `timer` currently scheduled in `run_loop`?
///
/// touchHLE's run loop keeps a single timer list and ignores modes, exactly
/// like `-[NSRunLoop addTimer:forMode:]` above, so callers that pass a mode
/// (e.g. `CFRunLoopContainsTimer`) don't need to match it.
pub(crate) fn contains_timer(env: &Environment, run_loop: id, timer: id) -> bool {
    if run_loop == nil || timer == nil {
        return false;
    }
    env.objc
        .borrow::<NSRunLoopHostObject>(run_loop)
        .timers
        .contains(&timer)
}

/// For use by NSTimer so it can remove itself once it's invalidated.
pub(crate) fn remove_timer(env: &mut Environment, run_loop: id, timer: id) {
    log_dbg!("Removing timer {:?} from run loop {:?}", timer, run_loop);

    // Честная логика Objective-C: если run_loop равен nil, нам не откуда
    // удалять таймер.
    if run_loop == nil {
        return;
    }

    let NSRunLoopHostObject { timers, .. } = env.objc.borrow_mut(run_loop);

    let mut i = 0;
    let mut release_count = 0;
    while i < timers.len() {
        if timers[i] == timer {
            timers.swap_remove(i);
            release_count += 1;
        } else {
            i += 1;
        }
    }

    // Убираем жесткий assert!(release_count == 1);
    // В iOS таймер мог быть отменен до добавления в цикл или отменен дважды.
    // Мы просто делаем release столько раз, сколько реально удалили из массива.
    for _ in 0..release_count {
        release(env, timer);
    }
}

/// Run the run loop for just a single iteration. Used by the app picker and
/// by `-[NSRunLoop runMode:beforeDate:]`.
pub(crate) fn drain_blocks(env: &mut Environment, run_loop: id) {
    let state = env.objc.borrow_mut::<NSRunLoopHostObject>(run_loop);
    let mut pending = Vec::new();
    let mut ready = Vec::new();
    for (modes, block) in std::mem::take(&mut state.blocks) {
        if modes.iter().any(|candidate| state.accepts_mode(candidate)) {
            ready.push(block);
        } else {
            pending.push((modes, block));
        }
    }
    state.blocks = pending;
    for block in ready {
        crate::libc::dispatch::call_void_block(env, block);
        crate::libc::blocks::_Block_release(env, block.cast_const());
    }
}

pub fn run_run_loop_single_iteration(env: &mut Environment, run_loop: id) {
    run_run_loop(env, run_loop, /* single_iteration: */ true, None);
}

pub fn run_run_loop(
    env: &mut Environment,
    run_loop: id,
    single_iteration: bool,
    unix_time_limit: Option<f64>,
) {
    run_activation(env, run_loop, single_iteration, unix_time_limit, false);
}

#[derive(Debug, PartialEq)]
pub(crate) enum RunResult {
    Stopped,
    TimedOut,
    HandledSource,
}

pub(crate) fn guest_unix_seconds(env: &Environment) -> f64 {
    env.guest_clock
        .system_time()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

// https://github.com/apple-oss-distributions/CF/blob/main/CFRunLoop.c
// __CFRunLoopRun polls ready sources even for an instant timeout.
fn bounded_wait(wait: Duration, remaining: f64, speed: f64) -> Option<Duration> {
    if remaining <= 0.0 || remaining.is_nan() {
        return None;
    }
    // Clamp before converting distant dates to avoid Duration overflow.
    let seconds = (remaining / speed).min(wait.as_secs_f64());
    Some(Duration::from_secs_f64(seconds))
}

pub(crate) fn run_activation(
    env: &mut Environment,
    run_loop: id,
    single_iteration: bool,
    unix_time_limit: Option<f64>,
    return_after_source: bool,
) -> RunResult {
    env.objc
        .borrow_mut::<NSRunLoopHostObject>(run_loop)
        .activations
        .enter();
    let inserted_default_mode = env
        .objc
        .borrow::<NSRunLoopHostObject>(run_loop)
        .current_mode
        .is_none();
    if inserted_default_mode {
        env.objc
            .borrow_mut::<NSRunLoopHostObject>(run_loop)
            .current_mode = Some(kCFRunLoopDefaultMode.to_owned());
    }
    // Temporary vectors used to track things without needing a reference to the
    // environment or to lock the object. Re-used each iteration for efficiency.
    let mut timers_tmp = Vec::new();
    let mut audio_queues_tmp = Vec::new();
    let mut audio_units_tmp = Vec::new();

    fn limit_sleep_time(current: &mut Option<Instant>, new: Option<Instant>) {
        if let Some(new) = new {
            *current = Some(current.map_or(new, |i| i.min(new)));
        }
    }

    let is_main_run_loop = env.current_thread == 0;

    if is_main_run_loop && !single_iteration {
        // Diagnostic: everything the app's UI does — event delivery,
        // composition, timers — is dispatched from this loop. If this line
        // never appears in the log, the app hung before its run loop ever
        // started (e.g. somewhere inside applicationDidFinishLaunching).
        log_once!("Main run loop: now dispatching events, timers and composition");
    }

    let mut first_iteration = true;
    let result = loop {
        let mut sleep_until = None;

        if first_iteration {
            crate::frameworks::core_foundation::cf_run_loop::fire_observers(
                env,
                run_loop,
                crate::frameworks::core_foundation::cf_run_loop::kCFRunLoopEntry,
            );
            first_iteration = false;
        }
        crate::frameworks::core_foundation::cf_run_loop::fire_observers(
            env,
            run_loop,
            crate::frameworks::core_foundation::cf_run_loop::kCFRunLoopBeforeTimers,
        );

        // Commit implicit CATransactions
        // From the CATransaction docs:
        //  "Implicit transactions are created automatically when the layer
        //  tree is modified by a thread without an active transaction and are
        //  committed automatically when the thread’s runloop next iterates."
        ca_transaction::State::commit_implicit_transaction(env);

        // We want to process those only on the main run loop
        drain_blocks(env, run_loop);
        if is_main_run_loop {
            crate::libc::dispatch::drain_main_queue(env);

            let next_due = uikit::handle_events(env);
            limit_sleep_time(&mut sleep_until, next_due);

            // Apply decoded movie frames before drawing the layer tree. An
            // active video already disables the fullscreen EAGL fast path;
            // it must still respect the compositor's 60 Hz deadline.
            media_player::handle_players(env);
            crate::achievements::tick(env);
            let next_due = core_animation::recomposite_if_necessary(env, false);
            limit_sleep_time(&mut sleep_until, next_due);
        }

        assert!(timers_tmp.is_empty());
        timers_tmp.extend_from_slice(&env.objc.borrow::<NSRunLoopHostObject>(run_loop).timers);
        // Retain the timers in case a timer cancels another timer
        // (which releases it)
        for timer in timers_tmp.iter() {
            retain(env, *timer);
        }

        for timer in timers_tmp.drain(..) {
            let next_due = ns_timer::handle_timer(env, timer);
            // Timer deadlines are virtual; audio/UI deadlines remain real.
            let host_due = next_due.map(|due| env.guest_clock.host_deadline(due));
            limit_sleep_time(&mut sleep_until, host_due);
            release(env, timer);
        }

        // TODO: We currently don't properly handle if an audio queue or audio
        // unit gets deleted while inside another queue's handler. Fixing this
        // would be best done by implementing a more general run loop source
        // system that can handle invalidation.
        assert!(audio_queues_tmp.is_empty());
        audio_queues_tmp.extend_from_slice(
            &env.objc
                .borrow::<NSRunLoopHostObject>(run_loop)
                .audio_queues,
        );

        for audio_queue in audio_queues_tmp.drain(..) {
            handle_audio_queue(env, audio_queue);
        }

        crate::frameworks::openal::refresh_static_buffers(env);

        // TODO: not clear if audio units should be processed in the run loop
        assert!(audio_units_tmp.is_empty());
        audio_units_tmp
            .extend_from_slice(&env.objc.borrow::<NSRunLoopHostObject>(run_loop).audio_units);

        for audio_unit in audio_units_tmp.drain(..) {
            render_audio_unit_on_run_loop(env, audio_unit);
        }

        // Process Audio Services completion callbacks. Apple's
        // `AudioServicesAddSystemSoundCompletion` fires its registered
        // routine on the run loop that owned it; touchHLE only models a
        // single run loop, so we poll OpenAL source state once per tick
        // and dispatch finished completions here.
        tick_system_sound_completions(env);

        if env.is_guest_termination_requested() {
            break RunResult::Stopped;
        }
        let handled = crate::frameworks::core_foundation::cf_run_loop::perform_sources(
            env,
            run_loop,
            return_after_source,
        );
        if handled && return_after_source {
            break RunResult::HandledSource;
        }
        if env
            .objc
            .borrow::<NSRunLoopHostObject>(run_loop)
            .activations
            .stopped()
        {
            break RunResult::Stopped;
        }

        // Unfortunately, touchHLE has to poll for certain things repeatedly;
        // it can't just wait until the next event appears.
        //
        // For optimal responsiveness we could poll as often as possible, but
        // this results in 100% usage of a CPU core and excessive energy use.
        // On the other hand, for optimal energy use we could always sleep until
        // the next scheduled event (e.g. the next timer), but this would lead
        // to late handling of unscheduled events (e.g. a finger movement) and
        // events that are scheduled but we can't get the time for currently
        // (audio queue buffer exhaustion).
        //
        // The compromise used here is that we will wait for a 60th of a second,
        // or until the next scheduled event, whichever is sooner. iPhone OS
        // apps can't do more than 60fps so this should be fine.
        let limit = Duration::from_millis(1000 / 60);
        let mut wait = sleep_until.map_or(limit, |i| i.duration_since(Instant::now()).min(limit));
        if let Some(deadline) = unix_time_limit {
            let remaining = deadline - guest_unix_seconds(env);
            let speed = env.guest_clock.speed().multiplier();
            let Some(bounded) = bounded_wait(wait, remaining, speed) else {
                break RunResult::TimedOut;
            };
            wait = bounded;
        }
        env.sleep(wait);
        // Flush the opt-in runtime profile from the run loop as well as from
        // presentRenderbuffer::. An app that is stuck between two frames (or
        // that draws without presenting) is exactly the case the profile is
        // there to explain, and it would otherwise never be reported.
        crate::runtime_profile::report();
        crate::frameworks::core_foundation::cf_run_loop::fire_observers(
            env,
            run_loop,
            crate::frameworks::core_foundation::cf_run_loop::kCFRunLoopAfterWaiting,
        );

        if env
            .objc
            .borrow::<NSRunLoopHostObject>(run_loop)
            .activations
            .stopped()
        {
            break RunResult::Stopped;
        }
        if single_iteration {
            break RunResult::TimedOut;
        }

        if unix_time_limit.is_some_and(|limit| guest_unix_seconds(env) >= limit) {
            break RunResult::TimedOut;
        }
    };
    if !env.is_guest_termination_requested() {
        crate::frameworks::core_foundation::cf_run_loop::fire_observers(
            env,
            run_loop,
            crate::frameworks::core_foundation::cf_run_loop::kCFRunLoopExit,
        );
    }
    let host = env.objc.borrow_mut::<NSRunLoopHostObject>(run_loop);
    host.activations.leave();
    if inserted_default_mode {
        host.current_mode = None;
    }
    result
}

/// Helper method for `mainRunLoop` and `currentRunLoop` NSThread class methods
pub(crate) fn run_loop_for_thread(env: &mut Environment, this: Class, thread_id: ThreadId) -> id {
    if env.threads[thread_id]
        .thread_local_framework_state
        .foundation
        .ns_run_loop
        .run_loop
        == nil
    {
        let host_object = Box::new(NSRunLoopHostObject {
            audio_units: Vec::new(),
            audio_queues: Vec::new(),
            timers: Vec::new(),
            sources: Vec::new(),
            observers: Vec::new(),
            ports: Vec::new(),
            activations: Activations::default(),
            owner_thread: thread_id,
            current_mode: None,
            common_modes: Default::default(),
            blocks: Vec::new(),
        });
        // TODO: is it OK to allocate static object for all threads,
        // not only main one?
        let new = env
            .objc
            .alloc_static_object(this, host_object, &mut env.mem);
        env.threads[thread_id]
            .thread_local_framework_state
            .foundation
            .ns_run_loop
            .run_loop = new;
    }
    env.threads[thread_id]
        .thread_local_framework_state
        .foundation
        .ns_run_loop
        .run_loop
}

#[cfg(test)]
mod tests {
    use super::{bounded_wait, Activations, Duration};

    #[test]
    fn polling_and_short_deadlines_do_not_wait_a_display_tick() {
        let tick = Duration::from_millis(16);
        assert_eq!(bounded_wait(tick, 0.0, 1.0), None);
        assert_eq!(bounded_wait(tick, -1.0, 1.0), None);
        assert_eq!(bounded_wait(tick, 0.002, 2.0), Some(Duration::from_millis(1)));
        assert_eq!(bounded_wait(tick, f64::INFINITY, 1.0), Some(tick));
        assert_eq!(bounded_wait(Duration::ZERO, 1.0, 1.0), Some(Duration::ZERO));
    }

    #[test]
    fn stop_is_local_to_the_active_invocation() {
        let mut runs = Activations::default();
        assert!(!runs.stop());
        runs.enter();
        runs.enter();
        assert!(runs.stop());
        assert!(runs.stopped());
        runs.leave();
        assert!(!runs.stopped());
        assert!(runs.stop());
        runs.enter();
        assert!(!runs.stopped());
        runs.leave();
        assert!(runs.stopped());
        runs.leave();
        assert!(!runs.stop());
    }
}
