/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! DNS Service Discovery (`dns_sd.h`)

use crate::dyld::FunctionExports;
use crate::export_c_func;
use crate::mem::{ConstPtr, ConstVoidPtr, MutPtr, MutVoidPtr};
use crate::Environment;

type DNSServiceErrorType = i32;
#[allow(non_upper_case_globals)]
const kDNSServiceErr_Unsupported: DNSServiceErrorType = -65544;

#[allow(clippy::too_many_arguments)]
fn DNSServiceBrowse(
    _env: &mut Environment,
    _sdRef: MutVoidPtr,
    _flags: u32,
    _interfaceIndex: u32,
    _regtype: ConstPtr<u8>,
    _domain: ConstPtr<u8>,
    _callBack: ConstVoidPtr,
    _context: MutVoidPtr,
) -> DNSServiceErrorType {
    // TODO: implement
    kDNSServiceErr_Unsupported
}

fn DNSServiceRefSockFD(_env: &mut Environment, _sdRef: MutVoidPtr) -> DNSServiceErrorType {
    // TODO: implement
    kDNSServiceErr_Unsupported
}

fn DNSServiceNATPortMappingCreate(
    env: &mut Environment,
    sd_ref: MutPtr<MutVoidPtr>,
    _flags: u32,
    _interface_index: u32,
    _protocol: u32,
    _internal_port: u16,
    _external_port: u16,
    _ttl: u32,
    _callback: ConstVoidPtr,
    _context: MutVoidPtr,
) -> DNSServiceErrorType {
    if !sd_ref.is_null() {
        env.mem.write(sd_ref, MutVoidPtr::null());
    }
    kDNSServiceErr_Unsupported
}

fn DNSServiceProcessResult(_env: &mut Environment, _sd_ref: MutVoidPtr) -> DNSServiceErrorType {
    kDNSServiceErr_Unsupported
}

fn DNSServiceRefDeallocate(_env: &mut Environment, _sd_ref: MutVoidPtr) {}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(DNSServiceBrowse(_, _, _, _, _, _, _)),
    export_c_func!(DNSServiceRefSockFD(_)),
    export_c_func!(DNSServiceNATPortMappingCreate(_, _, _, _, _, _, _, _, _)),
    export_c_func!(DNSServiceProcessResult(_)),
    export_c_func!(DNSServiceRefDeallocate(_)),
];
