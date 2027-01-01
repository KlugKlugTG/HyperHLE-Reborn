/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `SCError()` and `SCErrorString()`.
//!
//! References:
//! - <https://developer.apple.com/documentation/systemconfiguration/scerror()>
//! - <https://github.com/apple-oss-distributions/configd/blob/configd-289/SystemConfiguration.fproj/SCD.c>

use crate::dyld::{export_c_func, FunctionExports};
use crate::libc::errno::strerror;
use crate::libc::mach::error::mach_error_string;
use crate::mem::ConstPtr;
use crate::{Environment, ThreadId};
use std::collections::HashMap;

pub(super) const kSCStatusInvalidArgument: i32 = 1002;

/// The last error number of Darwin (`ELAST`): `EQFULL`.
const LAST_ERRNO: i32 = 106;

#[derive(Default)]
pub struct State {
    /// The last error of each thread.
    last: HashMap<ThreadId, i32>,
    strings: HashMap<i32, ConstPtr<u8>>,
}

/// Record the error of a function that fails (`_SCErrorSet()`). Like `errno`,
/// it stays until the next one.
pub(super) fn set_error(env: &mut Environment, status: i32) {
    let thread = env.current_thread;
    let state = &mut env.framework_state.system_configuration.sc_error;
    state.last.insert(thread, status);
}

/// The messages for the framework's own errors.
fn message(status: i32) -> Option<&'static str> {
    Some(match status {
        0 => "Success!",
        1001 => "Failed!",
        kSCStatusInvalidArgument => "Invalid argument",
        1003 => "Permission denied",
        1004 => "No such key",
        1005 => "Key already defined",
        1006 => "Lock already held",
        1007 => "Lock required for this operation",
        2001 => "Configuration daemon session not active",
        2002 => "Configuration daemon not (no longer) available",
        2003 => "Notifier is currently active",
        3001 => "Preference session not active",
        3002 => "Preferences update currently in progress",
        3003 => "Configuration file not found",
        3004 => "No such link",
        3005 => "Write attempted on stale version of object",
        3006 => "Maximum link count exceeded",
        4001 => "Network reachability cannot be determined",
        5001 => "Network service for connection not available",
        _ => return None,
    })
}

fn SCError(env: &mut Environment) -> i32 {
    let state = &env.framework_state.system_configuration.sc_error;
    state.last.get(&env.current_thread).copied().unwrap_or(0)
}

fn SCErrorString(env: &mut Environment, status: i32) -> ConstPtr<u8> {
    let Some(message) = message(status) else {
        return if (1..=LAST_ERRNO).contains(&status) {
            strerror(env, status)
        } else {
            mach_error_string(env, status)
        };
    };
    let state = &mut env.framework_state.system_configuration.sc_error;
    *state.strings.entry(status).or_insert_with(|| {
        env.mem
            .alloc_and_write_cstr(message.as_bytes())
            .cast_const()
    })
}

pub const FUNCTIONS: FunctionExports =
    &[export_c_func!(SCError()), export_c_func!(SCErrorString(_))];
