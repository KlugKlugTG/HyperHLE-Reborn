/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Host functions that can run without leaving the JIT.
//!
//! Every call from guest code to a host function is an SVC instruction. The
//! general path halts Dynarmic, returns to `Environment::run_inner`, performs
//! the call and then enters the JIT again. Engines call `memcpy`, `strcmp` or
//! `pthread_mutex_lock` thousands of times per frame (hundreds of thousands
//! of times per second while loading), and then that round trip costs far
//! more than the work the functions do.
//!
//! Dynarmic lets its SVC callback change the guest registers and return, in
//! which case guest execution simply continues. That is what happens for the
//! functions listed here. See `Environment::try_leaf_call`.
//! <https://github.com/KlugKlugTG/dynarmic/blob/03aaaecf7f90789fe2418ac34444e623bfa4f5c2/src/dynarmic/frontend/A32/translate/impl/thumb16.cpp#L954>
//!
//! A function may only be listed if it never:
//! - yields or blocks the guest thread (the JIT is not re-entrant, so no
//!   other guest thread could run),
//! - calls guest code, including Objective-C methods,
//! - redirects guest control flow or terminates the guest.

/// How [crate::Environment::try_leaf_call] may run a host function.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum LeafCall {
    /// Always safe to run inside the JIT.
    Always,
    /// `pthread_mutex_lock`: only when the mutex can be taken immediately.
    /// Otherwise the thread has to block, which needs the general path.
    IfMutexAvailable,
}

/// Classify a host function by its mangled symbol name.
pub(super) fn classify(symbol: &str) -> Option<LeafCall> {
    match symbol {
        "_pthread_mutex_lock" => Some(LeafCall::IfMutexAvailable),
        // Threads
        "_pthread_mutex_unlock"
        | "_pthread_mutex_trylock"
        | "_pthread_self"
        | "_pthread_equal"
        | "_pthread_getspecific"
        | "_pthread_setspecific"
        | "___error"
        // Memory and strings
        | "_memcpy"
        | "_memmove"
        | "_memset"
        | "_memcmp"
        | "_memchr"
        | "_bzero"
        | "_bcopy"
        | "_strlen"
        | "_strcmp"
        | "_strncmp"
        | "_strcasecmp"
        | "_strncasecmp"
        | "_strcpy"
        | "_strncpy"
        | "_strcat"
        | "_strchr"
        | "_strrchr"
        | "_strstr"
        // Heap
        | "_malloc"
        | "_calloc"
        | "_realloc"
        | "_free"
        | "_posix_memalign"
        | "_malloc_size"
        // Clocks
        | "_gettimeofday"
        | "_mach_absolute_time"
        // Integer runtime
        | "___divsi3"
        | "___udivsi3"
        | "___modsi3"
        | "___umodsi3"
        | "___divdi3"
        | "___udivdi3"
        // Math
        | "_sinf"
        | "_cosf"
        | "_tanf"
        | "_asinf"
        | "_acosf"
        | "_atanf"
        | "_atan2f"
        | "_expf"
        | "_logf"
        | "_powf"
        | "_sqrtf"
        | "_fmodf"
        | "_floorf"
        | "_ceilf"
        | "_roundf"
        | "_sin"
        | "_cos"
        | "_tan"
        | "_asin"
        | "_acos"
        | "_atan"
        | "_atan2"
        | "_exp"
        | "_log"
        | "_pow"
        | "_sqrt"
        | "_fmod"
        | "_floor"
        | "_ceil"
        | "_round"
        // OpenGL ES calls that only change state or uniforms. Draws, uploads
        // and shader compilation are expensive anyway and stay out.
        | "_glActiveTexture"
        | "_glBindBuffer"
        | "_glBindTexture"
        | "_glBlendFunc"
        | "_glBlendFuncSeparate"
        | "_glColorMask"
        | "_glCullFace"
        | "_glDepthFunc"
        | "_glDepthMask"
        | "_glDisable"
        | "_glDisableVertexAttribArray"
        | "_glEnable"
        | "_glEnableVertexAttribArray"
        | "_glScissor"
        | "_glUniform1f"
        | "_glUniform1fv"
        | "_glUniform1i"
        | "_glUniform1iv"
        | "_glUniform2f"
        | "_glUniform2fv"
        | "_glUniform3f"
        | "_glUniform3fv"
        | "_glUniform4f"
        | "_glUniform4fv"
        | "_glUniformMatrix3fv"
        | "_glUniformMatrix4fv"
        | "_glUseProgram"
        | "_glVertexAttribPointer"
        | "_glViewport" => Some(LeafCall::Always),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A typo here would silently fall back to the slow path.
    #[test]
    fn every_listed_function_is_exported_by_the_host() {
        let source = include_str!("leaf_calls.rs");
        let list = source.split("fn classify").nth(1).unwrap();
        let list = list.split("#[cfg(test)]").next().unwrap();
        let names: Vec<_> = list
            .split('"')
            .skip(1)
            .step_by(2)
            .filter(|name| name.starts_with('_'))
            .collect();
        assert!(names.len() > 50);
        for name in names {
            assert!(classify(name).is_some(), "{name}");
            assert!(crate::dyld::host_function(name).is_some(), "{name}");
        }
    }

    #[test]
    fn functions_that_can_block_or_call_the_guest_are_not_leaves() {
        for name in [
            "_objc_msgSend",
            "_pthread_cond_wait",
            "_usleep",
            "_qsort",
            "_pthread_once",
            "_dispatch_semaphore_wait",
        ] {
            assert_eq!(classify(name), None, "{name}");
        }
    }
}
