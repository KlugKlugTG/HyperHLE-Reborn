/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Sandbox queries for the already isolated virtual process.
//! No host privileges, entitlements or sandbox extensions are granted here.
use crate::abi::DotDotDot;
use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::libc::errno::{set_errno, ENOTSUP, EPERM, ESRCH, EINVAL};
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;

fn sandbox_check(env: &mut Environment, pid: i32, operation: ConstPtr<u8>, _filter: i32, _args: DotDotDot) -> i32 {
    if pid != 1 && pid != 0 { set_errno(env, ESRCH); return -1; }
    if operation.is_null() { set_errno(env, EINVAL); return -1; }
    let op = env.mem.cstr_at(operation);
    // Only the explicit guest networking setting can permit network use.
    // For all other requests, conservatively deny rather than pretending
    // to provide Apple's entitlement or Seatbelt policy engine.
    if op == b"network-outbound" && env.options.network_access { return 0; }
    1
}

fn sandbox_init(env: &mut Environment, _profile: ConstPtr<u8>, _flags: u64, error: MutPtr<MutPtr<u8>>) -> i32 {
    // Arbitrary Seatbelt profiles cannot be compiled or safely evaluated.
    if !error.is_null() {
        let message = env.mem.alloc_and_write_cstr(b"Custom sandbox profiles are unavailable in HyperHLE");
        env.mem.write(error, message);
    }
    set_errno(env, ENOTSUP);
    -1
}

fn sandbox_init_with_parameters(env: &mut Environment, profile: ConstPtr<u8>, flags: u64, _params: ConstPtr<ConstPtr<u8>>, error: MutPtr<MutPtr<u8>>) -> i32 {
    sandbox_init(env, profile, flags, error)
}

fn sandbox_free_error(env: &mut Environment, error: MutPtr<u8>) {
    if !error.is_null() && env.mem.is_known_allocation(error.to_bits()) { env.mem.free(error.cast()); }
}

fn sandbox_extension_consume(env: &mut Environment, _token: ConstPtr<u8>) -> i64 {
    set_errno(env, EPERM);
    -1
}
fn sandbox_extension_release(env: &mut Environment, _handle: i64) -> i32 {
    set_errno(env, EINVAL);
    -1
}
fn sandbox_extension_issue_file(env: &mut Environment, _class: ConstPtr<u8>, _path: ConstPtr<u8>, _flags: u32) -> MutPtr<u8> {
    set_errno(env, EPERM); Ptr::null()
}
fn sandbox_extension_issue_generic(env: &mut Environment, _class: ConstPtr<u8>, _flags: u32) -> MutPtr<u8> {
    set_errno(env, EPERM); Ptr::null()
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(sandbox_check(_, _, _, _)),
    export_c_func!(sandbox_init(_, _, _)),
    export_c_func!(sandbox_init_with_parameters(_, _, _, _)),
    export_c_func!(sandbox_free_error(_)),
    export_c_func!(sandbox_extension_consume(_)),
    export_c_func!(sandbox_extension_release(_)),
    export_c_func!(sandbox_extension_issue_file(_, _, _)),
    export_c_func!(sandbox_extension_issue_generic(_, _)),
];
pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/system/libsystem_sandbox.dylib", aliases: &[],
    class_exports: &[], constant_exports: &[], function_exports: &[FUNCTIONS],
};
