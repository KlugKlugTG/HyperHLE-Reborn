/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Browser integration for the emscripten build.
//!
//! The browser only renders frames and delivers input while WebAssembly code
//! isn't running, so the emulator's main loop must regularly give control back.
//! These functions do that using Asyncify, which unwinds the stack to the
//! browser event loop and later rewinds it. They must only be called on the
//! main stack (outside guest-thread coroutines), which is where
//! [crate::Environment::run] schedules threads.
//!
//! The JavaScript side is `web/touchhle_lib.js`.

use std::cell::Cell;
use std::time::{Duration, Instant};

extern "C" {
    fn emscripten_sleep(ms: u32);
    /// Return to the event loop and resume as soon as possible, without the
    /// 4ms minimum delay of nested `setTimeout` calls.
    fn touchhle_yield();
}

/// How long the emulator may run before letting the browser handle input and
/// render.
const MAX_BUSY_TIME: Duration = Duration::from_millis(12);

thread_local! {
    static LAST_YIELD: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn mark_yielded() {
    LAST_YIELD.with(|c| c.set(Some(Instant::now())));
}

/// Sleep without blocking the browser.
pub fn sleep(duration: Duration) {
    let ms = duration.as_millis().min(u32::MAX as u128) as u32;
    // Log enough of the first calls to reconstruct a stalled main loop.
    {
        use std::sync::atomic::{AtomicU32, Ordering};
        static CALLS: AtomicU32 = AtomicU32::new(0);
        let n = CALLS.fetch_add(1, Ordering::Relaxed) + 1;
        if n <= 40 || ms >= 1000 {
            log!("web: sleeping {} ms (#{})", ms, n);
        }
    }
    unsafe {
        if ms == 0 {
            touchhle_yield();
        } else {
            emscripten_sleep(ms);
        }
    }
    mark_yielded();
}

/// Current size of the wasm heap, in bytes. Used by diagnostics that need to
/// tell a plain panic apart from running out of memory.
pub fn heap_size() -> usize {
    #[cfg(target_os = "emscripten")]
    unsafe {
        extern "C" {
            fn emscripten_get_heap_size() -> usize;
        }
        emscripten_get_heap_size()
    }
    #[cfg(not(target_os = "emscripten"))]
    0
}

/// Yield to the browser if the emulator has been busy for too long.
pub fn maybe_yield() {
    let due = LAST_YIELD.with(|c| c.get().is_none_or(|t| t.elapsed() >= MAX_BUSY_TIME));
    if due {
        unsafe { touchhle_yield() };
        mark_yielded();
    }
}
