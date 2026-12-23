/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Network configuration for the virtual device, without exposing host DNS settings.
use crate::dyld::{export_c_func, FunctionExports, HostDylib};
use crate::mem::{ConstPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::collections::HashSet;

#[derive(Default)]
pub struct State {
    configs: HashSet<u32>,
    notify_key: Option<ConstPtr<u8>>,
}

fn dns_configuration_notify_key(env: &mut Environment) -> ConstPtr<u8> {
    if let Some(key) = env.libc_state.system_components.dnsinfo.notify_key { return key; }
    let key = env.mem.alloc_and_write_cstr(b"com.apple.system.dns.configuration").cast_const();
    env.libc_state.system_components.dnsinfo.notify_key = Some(key);
    key
}

fn dns_configuration_copy(env: &mut Environment) -> MutVoidPtr {
    // All resolver counts and pointers are zero. Darwin's DNS-info ABI
    // uses 64-bit pointer slots even on ARM32. Leave room for newer fields.
    // Actual hostname resolution still goes through the guest netdb API.
    let config = env.mem.alloc(64);
    env.mem.bytes_at_mut(config.cast(), 64).fill(0);
    env.libc_state.system_components.dnsinfo.configs.insert(config.to_bits());
    config
}

fn dns_configuration_free(env: &mut Environment, config: MutVoidPtr) {
    if env.libc_state.system_components.dnsinfo.configs.remove(&config.to_bits()) {
        env.mem.free(config);
    }
}

fn _dns_configuration_ack(_env: &mut Environment, _config: MutVoidPtr, _bundle: ConstPtr<u8>) {
    // An empty snapshot has no live resolver service to acknowledge.
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(dns_configuration_notify_key()),
    export_c_func!(dns_configuration_copy()),
    export_c_func!(dns_configuration_free(_)),
    export_c_func!(_dns_configuration_ack(_, _)),
];
pub const DYLIB: HostDylib = HostDylib {
    path: "/usr/lib/system/libdnsinfo.dylib", aliases: &[],
    class_exports: &[], constant_exports: &[], function_exports: &[FUNCTIONS],
};
