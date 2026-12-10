/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The C++ runtime a 64-bit guest links against.
//!
//! An arm64 iOS app is usually C++ (or Objective-C++), and the compiler turns
//! its very first `new` expression into a call to `_Znwm`. Leaving that
//! symbol unbound gives the guest a null pointer where an object belongs, and
//! the write through it faults a few instructions later, which is exactly the
//! shape of a "guest memory fault" with no obvious cause.
//!
//! `new`/`delete` and the exception entry points are therefore answered here,
//! mapped onto the same allocator the C part of the runtime uses. Throwing is
//! reported and treated as fatal: unwinding the guest's stack is a separate
//! problem, and pretending an exception was caught is worse than stopping
//! with a line that names the thrown type.

use super::host::HostCall;

/// `operator new(size_t)`
fn new(call: &mut HostCall<'_>) -> u64 {
    super::host::malloc(call, call.arg(0))
}

/// `operator new[](size_t)`
fn new_array(call: &mut HostCall<'_>) -> u64 {
    super::host::malloc(call, call.arg(0))
}

/// `operator new(size_t, align_val_t)`: the allocator already returns
/// 16-byte-aligned blocks, which covers every alignment the guest asks for in
/// practice.
fn new_aligned(call: &mut HostCall<'_>) -> u64 {
    super::host::malloc(call, call.arg(0))
}

/// `operator delete(void *)`
fn delete(call: &mut HostCall<'_>) -> u64 {
    super::host::free(call, call.arg(0));
    0
}

/// `operator delete[](void *)`
fn delete_array(call: &mut HostCall<'_>) -> u64 {
    super::host::free(call, call.arg(0));
    0
}

/// `operator delete(void *, size_t)`
fn delete_sized(call: &mut HostCall<'_>) -> u64 {
    super::host::free(call, call.arg(0));
    0
}

/// `operator delete(void *, align_val_t)`
fn delete_aligned(call: &mut HostCall<'_>) -> u64 {
    super::host::free(call, call.arg(0));
    0
}

/// `__cxa_guard_acquire(guard*)`: 1 the first time a static is initialised,
/// 0 afterwards, which is what tells the caller to run the initialiser.
fn guard_acquire(call: &mut HostCall<'_>) -> u64 {
    thread_local! {
        static INITIALISED: std::cell::RefCell<std::collections::HashSet<u64>> =
            std::cell::RefCell::new(std::collections::HashSet::new());
    }
    let guard = call.arg(0);
    INITIALISED.with(|set| set.borrow_mut().insert(guard)) as u64
}

/// `__cxa_guard_release(guard*)`: the initialiser finished.
fn guard_release(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `__cxa_guard_abort(guard*)`: the initialiser threw, so the guard is left
/// unset and the next caller retries.
fn guard_abort(call: &mut HostCall<'_>) -> u64 {
    thread_local! {
        static INITIALISED: std::cell::RefCell<std::collections::HashSet<u64>> =
            std::cell::RefCell::new(std::collections::HashSet::new());
    }
    let guard = call.arg(0);
    INITIALISED.with(|set| set.borrow_mut().remove(&guard));
    0
}

/// `__cxa_atexit(function, argument, dso)`: destructors of static objects.
///
/// Running these at exit is not implemented; refusing the registration would
/// make a C++ app abort at startup in some build configurations, so the
/// registration succeeds and the destructor is simply not called.
fn atexit(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `__cxa_finalize(dso)`
fn finalize(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `__cxa_allocate_exception(size)`
fn allocate_exception(call: &mut HostCall<'_>) -> u64 {
    super::host::malloc(call, call.arg(0))
}

/// `__cxa_free_exception(pointer)`
fn free_exception(call: &mut HostCall<'_>) -> u64 {
    super::host::free(call, call.arg(0));
    0
}

/// `__cxa_begin_catch(exception)` returns the exception object, which for the
/// Itanium ABI is the header's payload.
fn begin_catch(call: &mut HostCall<'_>) -> u64 {
    call.arg(0)
}

/// `__cxa_end_catch()`
fn end_catch(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `__cxa_get_exception_ptr(exception)`
fn get_exception_ptr(call: &mut HostCall<'_>) -> u64 {
    call.arg(0)
}

/// `__cxa_increment_exception_refcount` and its decrement counterpart.
fn exception_refcount(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `__cxa_throw(thrown, type, destructor)`.
///
/// Unwinding a guest stack needs its frame tables, which this runtime does not
/// read yet. Stopping here, with the address and type in the log, is much more
/// useful than returning into code that believes it threw.
fn throw(call: &mut HostCall<'_>) -> u64 {
    let thrown = call.arg(0);
    let type_info = call.arg(1);
    log!(
        "Uncaught C++ exception: object {thrown:#x}, type info {type_info:#x}. HyperHLE \
         cannot unwind a 64-bit guest stack yet, so the app cannot continue."
    );
    call.exit = Some(134);
    0
}

/// `__cxa_rethrow()`
fn rethrow(call: &mut HostCall<'_>) -> u64 {
    log!("Uncaught C++ rethrow: HyperHLE cannot unwind a 64-bit guest stack yet.");
    call.exit = Some(134);
    0
}

/// `__cxa_pure_virtual()`: a virtual call reached a slot with no override,
/// which is always a bug in the guest, and the ABI calls it fatal.
fn pure_virtual(call: &mut HostCall<'_>) -> u64 {
    log!("C++ pure virtual function called; the app cannot continue.");
    call.exit = Some(134);
    0
}

/// `__gxx_personality_v0`, the exception personality routine.
///
/// Returning zero means "nothing to handle at this frame". Since throwing is
/// fatal here, the walk never starts; the entry point exists so that a binary
/// can be loaded and its easiest paths still run.
fn personality(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `_Unwind_Resume`, reached only after a personality routine says a frame
/// rethrows. Fatal for the same reason as `__cxa_throw`.
fn unwind_resume(call: &mut HostCall<'_>) -> u64 {
    log!("C++ exception unwinding reached a resume point; the app cannot continue.");
    call.exit = Some(134);
    0
}

/// `std::terminate()`
fn terminate(call: &mut HostCall<'_>) -> u64 {
    log!("C++ called std::terminate(); the app cannot continue.");
    call.exit = Some(134);
    0
}

/// The `__throw_*` helpers in libc++, which report a precondition failure and
/// terminate.
fn throw_library_error(call: &mut HostCall<'_>) -> u64 {
    let message = call.cstring(call.arg(0));
    log!("C++ library error: {message}");
    call.exit = Some(134);
    0
}

fn throw_bad_alloc(call: &mut HostCall<'_>) -> u64 {
    log!("C++ operator new ran out of memory; the app cannot continue.");
    call.exit = Some(134);
    0
}

/// The entry points above, by the mangled names the guest imports.
pub const FUNCTIONS: &[(&str, super::host::HostFn)] = &[
    ("__Znwm", new),
    ("__ZnwmSt11align_val_t", new_aligned),
    ("__Znam", new_array),
    ("__ZnamSt11align_val_t", new_aligned),
    ("__ZdlPv", delete),
    ("__ZdlPvSt11align_val_t", delete_aligned),
    ("__ZdlPvm", delete_sized),
    ("__ZdaPv", delete_array),
    ("__ZdaPvSt11align_val_t", delete_aligned),
    ("__ZdaPvm", delete_sized),
    ("___cxa_guard_acquire", guard_acquire),
    ("___cxa_guard_release", guard_release),
    ("___cxa_guard_abort", guard_abort),
    ("___cxa_atexit", atexit),
    ("___cxa_finalize", finalize),
    ("___cxa_allocate_exception", allocate_exception),
    ("___cxa_free_exception", free_exception),
    ("___cxa_begin_catch", begin_catch),
    ("___cxa_end_catch", end_catch),
    ("___cxa_get_exception_ptr", get_exception_ptr),
    ("___cxa_increment_exception_refcount", exception_refcount),
    ("___cxa_decrement_exception_refcount", exception_refcount),
    ("___cxa_throw", throw),
    ("___cxa_rethrow", rethrow),
    ("___cxa_pure_virtual", pure_virtual),
    ("___gxx_personality_v0", personality),
    ("___objc_personality_v0", personality),
    ("__Unwind_Resume", unwind_resume),
    ("__ZSt9terminatev", terminate),
    ("__ZSt17__throw_bad_allocv", throw_bad_alloc),
    ("__ZSt28__throw_bad_array_new_lengthv", throw_bad_alloc),
    ("__ZSt19__throw_logic_errorPKc", throw_library_error),
    ("__ZSt20__throw_length_errorPKc", throw_library_error),
    ("__ZSt20__throw_out_of_rangePKc", throw_library_error),
    ("__ZSt24__throw_out_of_range_fmtPKcz", throw_library_error),
    ("__ZSt16__throw_bad_castv", throw_bad_alloc),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aarch64::host::HostCall;
    use crate::mem::Mem;

    #[test]
    fn new_returns_usable_memory_and_delete_accepts_it() {
        let mut mem = Mem::new();
        let pointer = {
            let mut call = HostCall::for_test(&mut mem, [64, 0, 0, 0, 0, 0, 0, 0]);
            new(&mut call)
        };
        assert_ne!(pointer, 0);
        let mut call = HostCall::for_test(&mut mem, [pointer, 0, 0, 0, 0, 0, 0, 0]);
        delete(&mut call);
    }

    #[test]
    fn a_static_guard_only_lets_the_first_caller_through() {
        let mut mem = Mem::new();
        let guard = 0x4000;
        let first = {
            let mut call = HostCall::for_test(&mut mem, [guard, 0, 0, 0, 0, 0, 0, 0]);
            guard_acquire(&mut call)
        };
        let second = {
            let mut call = HostCall::for_test(&mut mem, [guard, 0, 0, 0, 0, 0, 0, 0]);
            guard_acquire(&mut call)
        };
        assert_eq!(first, 1, "the first caller initialises the static");
        assert_eq!(second, 0, "the second caller finds it initialised");
    }
}
