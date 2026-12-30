/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `CFDate`.
//!
//! This is toll-free bridged to `NSDate`.
//!
//! <https://developer.apple.com/documentation/corefoundation/cfdate>

use super::cf_allocator::CFAllocatorRef;
use super::time::{CFAbsoluteTime, CFTimeInterval};
use super::{CFComparisonResult, CFTypeRef};
use crate::dyld::{export_c_func, FunctionExports};
use crate::mem::MutVoidPtr;
use crate::objc::{id, msg, msg_class};
use crate::Environment;

pub type CFDateRef = CFTypeRef;

fn CFDateCreate(
    env: &mut Environment,
    _allocator: CFAllocatorRef,
    at: CFAbsoluteTime,
) -> CFDateRef {
    let date: id = msg_class![env; NSDate alloc];
    msg![env; date initWithTimeIntervalSinceReferenceDate:at]
}

fn CFDateGetAbsoluteTime(env: &mut Environment, date: CFDateRef) -> CFAbsoluteTime {
    msg![env; date timeIntervalSinceReferenceDate]
}

fn CFDateGetTimeIntervalSinceDate(
    env: &mut Environment,
    date: CFDateRef,
    other: CFDateRef,
) -> CFTimeInterval {
    msg![env; date timeIntervalSinceDate:other]
}

fn CFDateCompare(
    env: &mut Environment,
    date: CFDateRef,
    other: CFDateRef,
    _context: MutVoidPtr,
) -> CFComparisonResult {
    msg![env; date compare:other]
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CFDateCreate(_, _)),
    export_c_func!(CFDateGetAbsoluteTime(_)),
    export_c_func!(CFDateGetTimeIntervalSinceDate(_, _)),
    export_c_func!(CFDateCompare(_, _, _)),
];
