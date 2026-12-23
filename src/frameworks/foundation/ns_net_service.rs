/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSNetService` / `NSNetServiceBrowser` — the Cocoa (Foundation) face of
//! Bonjour. Most iOS-era LAN multiplayer games use these classes directly
//! (rather than the C-level CFNetService API) to advertise and discover
//! peers. Both are thin wrappers over the real mDNS/DNS-SD stack in
//! `core_foundation::cf_net_service`.

use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::core_foundation::cf_net_service::{
    browse_services, cf_service_from_parts, cf_service_get_txt_records,
    cf_service_register_with_options, cf_service_resolve_with_timeout, cf_service_set_txt_data_with_dict,
    CFNetServiceRef,
};
use super::ns_dictionary::dict_from_keys_and_objects;
use super::ns_string::{from_rust_string, get_static_str, to_rust_string};
use crate::mem::MutVoidPtr;
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, ClassExports, HostObject,
    NSZonePtr,
};
use std::time::Duration;
use crate::Environment;

// NSNetServiceError domain/codes (NSNetServices.h).
const NS_NET_SERVICES_ERROR_DOMAIN: &str = "NSNetServicesErrorDomain";
const NS_NET_SERVICES_ERROR_CODE: &str = "NSNetServicesErrorCode";
// kCFStreamErrorDomainNetServices (CFNetwork's NetServices/CFNetServices.c).
const NET_SERVICES_STREAM_ERROR_DOMAIN: i32 = 10;
const NS_NET_SERVICES_BAD_ARGUMENT: i32 = -72004;
const NS_NET_SERVICES_TIMEOUT: i32 = -72007;

pub const CONSTANTS: ConstantExports = &[
    (
        "_NSNetServicesErrorCode",
        HostConstant::NSString(NS_NET_SERVICES_ERROR_CODE),
    ),
    (
        "_NSNetServicesErrorDomain",
        HostConstant::NSString(NS_NET_SERVICES_ERROR_DOMAIN),
    ),
];

/// Resolved data for a service, exposed through `addresses` / `hostName`.
#[derive(Default)]
struct NSNetServiceHostObject {
    domain: Option<id>,
    type_: Option<id>,
    name: Option<id>,
    port: i32,
    /// Underlying CFNetService used for register/resolve.
    service: CFNetServiceRef,
    /// Set once resolution has produced host/port data.
    resolved: bool,
    resolved_host: String,
    resolved_port: i32,
    resolved_addr: Option<std::net::Ipv4Addr>,
    /// Delegate + retained bookkeeping.
    delegate: id,
    /// Published state (publish / stop).
    published: bool,
    /// Socket fd hint stored by the game via TXT (unused by the wrapper).
    txt_data: id,
}
impl HostObject for NSNetServiceHostObject {}

#[derive(Default)]
struct NSNetServiceBrowserHostObject {
    delegate: id,
    /// Search state: `didStartSearch` has been sent, `didStopSearch` not yet.
    searching: bool,
}
impl HostObject for NSNetServiceBrowserHostObject {}

fn make_net_error(env: &mut Environment, code: i32) -> id {
    let domain_key = get_static_str(env, NS_NET_SERVICES_ERROR_DOMAIN);
    let code_key = get_static_str(env, NS_NET_SERVICES_ERROR_CODE);
    let domain: id = msg_class![env; NSNumber numberWithInt:NET_SERVICES_STREAM_ERROR_DOMAIN];
    let code: id = msg_class![env; NSNumber numberWithInt:code];
    let error = dict_from_keys_and_objects(
        env,
        &[(domain_key, domain), (code_key, code)],
    );
    autorelease(env, error)
}

fn parse_service_type(raw: &str) -> String {
    // NSNetService accepts "_type._tcp" (no domain) or "_type._tcp.local.".
    let t = raw.trim().trim_end_matches('.').to_string();
    if t.is_empty() {
        t
    } else if t.contains('.') {
        t
    } else {
        format!("{}._tcp", t)
    }
}

fn parse_domain(raw: &str) -> String {
    let d = raw.trim().trim_end_matches('.').to_string();
    if d.is_empty() || d.eq_ignore_ascii_case("local") {
        "local".to_string()
    } else {
        d
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// MARK: - NSNetService

@implementation NSNetService: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::<NSNetServiceHostObject>::default(), &mut env.mem)
}

- (id)initWithDomain:(id)domain // NSString*
                 type:(id)type_ // NSString*
                 name:(id)name // NSString*
                 port:(i32)port {
    let domain: id = msg![env; domain copy];
    let type_: id = msg![env; type_ copy];
    let name: id = msg![env; name copy];
    let host = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
    host.domain = (domain != nil).then_some(domain);
    host.type_ = (type_ != nil).then_some(type_);
    host.name = (name != nil).then_some(name);
    host.port = port;
    this
}

- (())dealloc {
    let host = env.objc.borrow::<NSNetServiceHostObject>(this);
    let names = [host.domain.unwrap_or(nil), host.type_.unwrap_or(nil), host.name.unwrap_or(nil)];
    for name in names {
        release(env, name);
    }
    env.objc.dealloc_object(this, &mut env.mem);
}

- (id)name {
    env.objc.borrow::<NSNetServiceHostObject>(this)
        .name
        .unwrap_or(nil)
}

- (id)type {
    env.objc.borrow::<NSNetServiceHostObject>(this)
        .type_
        .unwrap_or(nil)
}

- (id)domain {
    env.objc.borrow::<NSNetServiceHostObject>(this)
        .domain
        .unwrap_or(nil)
}

- (i32)port {
    let host = env.objc.borrow::<NSNetServiceHostObject>(this);
    if host.resolved && host.resolved_port != 0 {
        host.resolved_port
    } else {
        host.port
    }
}

- (id)hostName {
    let host = env.objc.borrow::<NSNetServiceHostObject>(this);
    if host.resolved && !host.resolved_host.is_empty() {
        from_rust_string(env, host.resolved_host.clone())
    } else {
        nil
    }
}

- (id)addresses {
    // NSArray of NSData, each a BSD `struct sockaddr` (16 bytes) — the
    // documented representation. We only ever produce IPv4 entries.
    let host = env.objc.borrow::<NSNetServiceHostObject>(this);
    let Some(addr) = host.resolved_addr else {
        return msg_class![env; NSArray array];
    };
    let port = host.resolved_port as u16;
    drop(host);

    // Build the guest sockaddr_in: sin_len, sin_family, sin_port (BE), addr.
    let mut sa = [0u8; 16];
    sa[0] = 16;
    sa[1] = 2; // AF_INET
    sa[2..4].copy_from_slice(&port.to_be_bytes());
    sa[4..8].copy_from_slice(&addr.octets());

    let ptr: MutVoidPtr = env.mem.alloc(16);
    env.mem.bytes_at_mut(ptr.cast(), 16).copy_from_slice(&sa);
    let bytes_ptr = ptr.cast_const().cast_void();
    let data: id = msg_class![env; NSData dataWithBytes:bytes_ptr length:16u32];
    env.mem.free(ptr);
    autorelease(env, data);

    let arr: id = msg_class![env; NSArray arrayWithObject:data];
    arr
}

- (id)delegate {
    env.objc.borrow::<NSNetServiceHostObject>(this).delegate
}

- (())setDelegate:(id)delegate {
    env.objc.borrow_mut::<NSNetServiceHostObject>(this).delegate = delegate;
}

- (())setTXTRecordData:(id)data { // NSData*
    let host = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
    host.txt_data = data;
    let service = host.service;
    drop(host);
    if service != nil {
        cf_service_set_txt_data_with_dict(env, service, data);
    }
}

- (id)TXTRecordData {
    let host = env.objc.borrow::<NSNetServiceHostObject>(this);
    if host.txt_data != nil {
        return host.txt_data;
    }
    if host.service != nil {
        return cf_service_get_txt_records(env, host.service);
    }
    nil
}

- (bool)publish {
    let (service, published) = {
        let mut host = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
        if host.published {
            return true;
        }
        let domain_id = host.domain;
        let type_id = host.type_;
        let name_id = host.name;
        let port = host.port;
        drop(host);
        let domain = domain_id
            .map(|d| {
                let s = to_rust_string(env, d).into_owned();
                parse_domain(&s)
            })
            .unwrap_or_else(|| "local".to_string());
        let type_ = type_id
            .map(|t| {
                let s = to_rust_string(env, t).into_owned();
                parse_service_type(&s)
            })
            .unwrap_or_default();
        let name = name_id
            .map(|n| to_rust_string(env, n).into_owned())
            .unwrap_or_default();
        if type_.is_empty() || name.is_empty() {
            return false;
        }
        let service =
            cf_service_from_parts(env, &domain, &type_, &name, port);
        if service == nil {
            return false;
        }
        // Push any TXT data the game set before publishing.
        {
            let mut host2 = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
            let txt = host2.txt_data;
            drop(host2);
            if txt != nil {
                cf_service_set_txt_data_with_dict(env, service, txt);
            }
        }
        let ok = cf_service_register_with_options(env, service, 0, MutVoidPtr::from_bits(0).cast());
        let mut host = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
        host.service = service;
        host.published = ok;
        (service, ok)
    };
    let _ = service;
    if published {
        log_dbg!("NSNetService: published '{}'", "service");
        let delegate = env.objc.borrow::<NSNetServiceHostObject>(this).delegate;
        if delegate != nil {
            () = msg![env; delegate netServiceWillPublish:this];
        }
    }
    published
}

- (())publishInDomain:(id)_domain {
    let _: bool = msg![env; this publish];
}

- (())stop {
    let mut host = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
    let was = host.published;
    host.published = false;
    drop(host);
    if was {
        let delegate = env.objc.borrow::<NSNetServiceHostObject>(this).delegate;
        if delegate != nil {
            () = msg![env; delegate netServiceDidStop:this];
        }
    }
}

- (())resolve {
    let _: bool = msg![env; this resolveWithTimeout:5.0f64];
}

- (bool)resolveWithTimeout:(f64)timeout {
    let (service, ok, delegate) = {
        let (domain_id, type_id, name_id, existing_service) = {
            let host = env.objc.borrow::<NSNetServiceHostObject>(this);
            (host.domain, host.type_, host.name, host.service)
        };
        let (domain, type_, name) = {
            let d = domain_id
                .map(|d| {
                    let s = to_rust_string(env, d).into_owned();
                    parse_domain(&s)
                })
                .unwrap_or_else(|| "local".to_string());
            let t = type_id
                .map(|t| {
                    let s = to_rust_string(env, t).into_owned();
                    parse_service_type(&s)
                })
                .unwrap_or_default();
            let n = name_id
                .map(|n| to_rust_string(env, n).into_owned())
                .unwrap_or_default();
            (d, t, n)
        };
        if type_.is_empty() || name.is_empty() {
            return false;
        }
        let service = if existing_service != nil {
            existing_service
        } else {
            cf_service_from_parts(env, &domain, &type_, &name, 0)
        };
        if service == nil {
            return false;
        }
        {
            let mut host = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
            host.service = service;
        }
        let ok = cf_service_resolve_with_timeout(
            env,
            service,
            timeout,
            MutVoidPtr::from_bits(0).cast(),
        );
        if ok {
            let (r_host, r_port, r_addr) = {
                let cf_host = env
                    .objc
                    .borrow::<crate::frameworks::core_foundation::cf_net_service::CFNetServiceHostObject>(service);
                (
                    cf_host.resolved_host.clone().unwrap_or_default(),
                    cf_host.resolved_port,
                    cf_host.resolved_addr,
                )
            };
            let mut host = env.objc.borrow_mut::<NSNetServiceHostObject>(this);
            host.resolved = true;
            host.resolved_host = r_host;
            host.resolved_port = r_port as i32;
            host.resolved_addr = r_addr;
        }
        let delegate = env.objc.borrow::<NSNetServiceHostObject>(this).delegate;
        (service, ok, delegate)
    };
    let _ = service;
    if delegate != nil {
        if ok {
            () = msg![env; delegate netServiceDidResolveAddress:this];
        } else {
            let selector = env.objc.register_host_selector(
                "netService:didNotResolve:".into(),
                &mut env.mem,
            );
            if msg![env; delegate respondsToSelector:selector] {
                let error = make_net_error(env, NS_NET_SERVICES_TIMEOUT);
                () = msg![env; delegate netService:this didNotResolve:error];
            }
        }
    }
    ok
}

- (())removeFromRunLoop:(id)_rl forMode:(id)_mode {}
- (())scheduleInRunLoop:(id)_rl forMode:(id)_mode {}
- (())startMonitoring {}
- (())stopMonitoring {}

- (id)description {
    let host = env.objc.borrow::<NSNetServiceHostObject>(this);
    let name = host
        .name
        .map(|n| to_rust_string(env, n).into_owned())
        .unwrap_or_default();
    from_rust_string(env, format!("<NSNetService {}>", name))
}

@end

// MARK: - NSNetServiceBrowser

@implementation NSNetServiceBrowser: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    env.objc.alloc_object(this, Box::<NSNetServiceBrowserHostObject>::default(), &mut env.mem)
}

- (id)delegate {
    env.objc.borrow::<NSNetServiceBrowserHostObject>(this).delegate
}

- (())setDelegate:(id)delegate {
    env.objc.borrow_mut::<NSNetServiceBrowserHostObject>(this).delegate = delegate;
}

- (())searchForServicesOfType:(id)type_ inDomain:(id)domain {
    let type_str = if type_ == nil {
        String::new()
    } else {
        parse_service_type(&to_rust_string(env, type_).into_owned())
    };
    let domain_str = if domain == nil {
        "local".to_string()
    } else {
        parse_domain(&to_rust_string(env, domain).into_owned())
    };
    let delegate = env.objc.borrow::<NSNetServiceBrowserHostObject>(this).delegate;
    if type_str.is_empty() {
        let selector = env.objc.register_host_selector(
            "netServiceBrowser:didNotSearch:".into(),
            &mut env.mem,
        );
        if delegate != nil && msg![env; delegate respondsToSelector:selector] {
            let error = make_net_error(env, NS_NET_SERVICES_BAD_ARGUMENT);
            () = msg![env; delegate netServiceBrowser:this
                          didNotSearch:error];
        }
        return;
    }

    let selector = env.objc.register_host_selector(
        "netServiceBrowserWillSearch:".into(),
        &mut env.mem,
    );
    if delegate != nil && msg![env; delegate respondsToSelector:selector] {
        () = msg![env; delegate netServiceBrowserWillSearch:this];
    }

    // Run a real mDNS browse (synchronous window) and report each instance.
    let results = browse_services(&type_str, &domain_str, Duration::from_millis(1200));
    let delegate = env.objc.borrow::<NSNetServiceBrowserHostObject>(this).delegate;
    if delegate != nil {
        let count = results.len();
        for (idx, svc) in results.iter().enumerate() {
            // Instance label: strip trailing `._type._tcp.local`.
            let instance = svc
                .full_name
                .rsplit_once(&format!(".{}", type_str))
                .map(|(i, _)| i.to_string())
                .unwrap_or_else(|| svc.full_name.clone());
            let instance = instance.replace("\\.", ".");
            let type_ns = from_rust_string(env, type_str.clone());
            autorelease(env, type_ns);
            let domain_ns = from_rust_string(env, domain_str.clone());
            autorelease(env, domain_ns);
            let name_ns = from_rust_string(env, instance);
            autorelease(env, name_ns);
            let service: id = msg_class![env; NSNetService alloc];
            let service: id = msg![env; service initWithDomain:domain_ns
                                                         type:type_ns
                                                         name:name_ns
                                                         port:0i32];
            autorelease(env, service);
            // Pre-resolve inline data if the browse already got it.
            if svc.port != 0 {
                let host = env.objc.borrow_mut::<NSNetServiceHostObject>(service);
                host.resolved = true;
                host.resolved_port = svc.port as i32;
                host.resolved_host = svc.host.clone();
                host.resolved_addr = svc.addr;
            }
            let more_coming = idx + 1 < count;
            () = msg![env; delegate netServiceBrowser:this
                                          didFindService:service
                                          moreComing:more_coming];
        }
        if count == 0 {
            // Report an empty result set: browsers expect either found
            // services or nothing — no error for a quiet network.
        }
    }
    env.objc
        .borrow_mut::<NSNetServiceBrowserHostObject>(this)
        .searching = true;
}

- (())stopSearch {
    let mut host = env.objc.borrow_mut::<NSNetServiceBrowserHostObject>(this);
    let was = host.searching;
    host.searching = false;
    drop(host);
    if was {
        let delegate = env.objc.borrow::<NSNetServiceBrowserHostObject>(this).delegate;
        if delegate != nil {
            () = msg![env; delegate netServiceBrowserDidStopSearch:this];
        }
    }
}

- (())removeFromRunLoop:(id)_rl forMode:(id)_mode {}
- (())scheduleInRunLoop:(id)_rl forMode:(id)_mode {}

@end

};
