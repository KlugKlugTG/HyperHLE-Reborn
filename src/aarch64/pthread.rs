/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `pthread`, for a guest that runs on one thread.
//!
//! The 64-bit runtime executes guest code on the thread that started it. A
//! mutex that only one thread can reach is therefore always uncontended, so
//! `lock` and `unlock` are the operations that take and release nothing. This
//! is not a stub that pretends: it is the correct behaviour for the execution
//! model, and apps that need real concurrency would need a second machine per
//! thread, which is a larger piece of work than a lock.
//!
//! `pthread_create` is the exception. Starting the routine inline would turn a
//! worker that waits on a condition variable into a hang, because nothing else
//! can ever run while it waits. The request is recorded and reported instead,
//! and `pthread_join` answers immediately, so an app that loads assets on a
//! worker thread keeps running on its main thread.

use super::host::{set_errno, HostCall};
use crate::libc::errno;

/// `pthread_self()`, which only has to be stable and distinct from zero.
fn self_thread(_call: &mut HostCall<'_>) -> u64 {
    1
}

/// `pthread_mutex_init`, `_destroy`, `_lock`, `_trylock`, `_unlock`.
fn succeed(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `pthread_mutexattr_*` and `pthread_attr_*`: nothing to configure.
fn configure(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `pthread_create(thread, attr, routine, argument)`.
///
/// The routine is not run: see the module documentation. Reporting success
/// would claim a thread exists that `pthread_join` then waits for, so this
/// reports the failure it is.
fn create(call: &mut HostCall<'_>) -> u64 {
    static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !REPORTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log_dbg!(
            "64-bit guest asked for a thread at {:#x}; the runtime runs guest \
             code on one thread, so it was not started",
            call.arg(2)
        );
    }
    set_errno(call, errno::ENOTSUP);
    60
}

/// `pthread_join(thread, value)`, which succeeds because the thread that was
/// never started has nothing to deliver.
fn join(call: &mut HostCall<'_>) -> u64 {
    let value = call.arg(1);
    if value != 0 {
        let _ = call.write_bytes(value, &[0u8; 8]);
    }
    0
}

/// `pthread_once(once, routine)`: the first caller runs the routine, later
/// callers do not. The flag is host state, which is the same as the guest's
/// because both live as long as the process.
fn once(call: &mut HostCall<'_>) -> u64 {
    let flag = call.arg(0);
    let routine = call.arg(1);
    if flag == 0 || routine == 0 {
        return 0;
    }
    let state = {
        let mut guest_mem = super::memory::GuestMem::new(call.mem);
        guest_mem.read::<i64>(flag).unwrap_or(0)
    };
    if state != 0 {
        return 0;
    }
    let _ = call.write_bytes(flag, &1i64.to_le_bytes());
    // The routine takes no arguments and returns nothing, so running it means
    // asking the CPU to continue there and come back to the caller of `once`.
    call.jump = Some(routine);
    0
}

/// `pthread_cond_*`: with one thread there is nobody to signal and nothing to
/// wait for, so waiting is a no-op rather than a block.
fn wait(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// The entry points, by the names the guest imports them under.
pub const FUNCTIONS: &[(&str, super::host::HostFn)] = &[
    ("_pthread_self", self_thread),
    ("_pthread_mutex_init", succeed),
    ("_pthread_mutex_destroy", succeed),
    ("_pthread_mutex_lock", succeed),
    ("_pthread_mutex_trylock", succeed),
    ("_pthread_mutex_unlock", succeed),
    ("_pthread_mutexattr_init", configure),
    ("_pthread_mutexattr_destroy", configure),
    ("_pthread_mutexattr_settype", configure),
    ("_pthread_attr_init", configure),
    ("_pthread_attr_destroy", configure),
    ("_pthread_attr_setdetachstate", configure),
    ("_pthread_attr_setstacksize", configure),
    ("_pthread_attr_setschedparam", configure),
    ("_pthread_cond_init", succeed),
    ("_pthread_cond_destroy", succeed),
    ("_pthread_cond_signal", succeed),
    ("_pthread_cond_broadcast", succeed),
    ("_pthread_cond_wait", wait),
    ("_pthread_cond_timedwait", wait),
    ("_pthread_condattr_init", configure),
    ("_pthread_condattr_destroy", configure),
    ("_pthread_create", create),
    ("_pthread_join", join),
    ("_pthread_detach", succeed),
    ("_pthread_exit", super::host::abort_now),
    ("_pthread_once", once),
    ("_pthread_key_create", configure),
    ("_pthread_setspecific", configure),
    ("_pthread_getspecific", succeed),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::Mem;

    #[test]
    fn a_lock_is_uncontended() {
        let mut mem = Mem::new();
        let mut call = HostCall::for_test(&mut mem, [0; 8]);
        assert_eq!(succeed(&mut call), 0);
    }

    #[test]
    fn a_thread_request_reports_that_it_was_not_started() {
        let mut mem = Mem::new();
        let mut call = HostCall::for_test(&mut mem, [0, 0, 0x1234, 0, 0, 0, 0, 0]);
        assert_eq!(create(&mut call), 60);
    }
}
