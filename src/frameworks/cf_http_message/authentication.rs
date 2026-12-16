/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! HTTP authentication challenges and Basic request credentials.
//! https://github.com/apple-oss-distributions/CFNetwork/blob/main/HTTP/CFHTTPAuthentication.c

use super::{validate_allocator, CFAllocatorRef, CFHTTPMessageHostObject};
use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::foundation::ns_data::base64_encode;
use crate::frameworks::foundation::ns_string::{from_rust_string, get_static_str, to_rust_string};
use crate::mem::MutPtr;
use crate::objc::{id, msg, nil, objc_classes, ClassExports, HostObject};
use crate::Environment;

#[derive(Default)]
struct Challenge {
    method: String,
    realm: Option<String>,
    proxy: bool,
}

impl HostObject for Challenge {}

pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation _touchHLE_CFHTTPAuthentication: NSObject

- (())dealloc {
    env.objc.dealloc_object(this, &mut env.mem)
}

@end
};

fn challenge(response: &CFHTTPMessageHostObject) -> Challenge {
    let proxy = response.status_code == 407;
    let header = if proxy {
        "Proxy-Authenticate"
    } else {
        "WWW-Authenticate"
    };
    let mut result = Challenge {
        proxy,
        ..Default::default()
    };
    if response.is_request || !matches!(response.status_code, 401 | 407) {
        return result;
    }
    for (key, value) in &response.headers {
        if !key.eq_ignore_ascii_case(header) {
            continue;
        }
        let mut fields = value.trim().splitn(2, char::is_whitespace);
        let method = fields.next().unwrap_or_default();
        result.method = ["Basic", "Digest", "NTLM", "Negotiate"]
            .into_iter()
            .find(|name| name.eq_ignore_ascii_case(method))
            .unwrap_or(method)
            .to_owned();
        result.realm = realm(fields.next().unwrap_or_default());
        if result.method == "Basic" {
            break;
        }
    }
    result
}

// Commas and escaped quotes inside a quoted realm are data.
fn realm(mut params: &str) -> Option<String> {
    while let Some((key, rest)) = params.split_once('=') {
        let mut value = String::new();
        let mut chars = rest.trim_start().chars();
        if chars.as_str().starts_with('"') {
            chars.next();
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => value.push(chars.next()?),
                    ch => value.push(ch),
                }
            }
        } else {
            value.push_str(chars.as_str().split(',').next()?.trim());
        }
        if key.trim().eq_ignore_ascii_case("realm") {
            return Some(value);
        }
        params = chars.as_str().split_once(',')?.1;
    }
    None
}

fn CFHTTPAuthenticationCreateFromResponse(
    env: &mut Environment,
    alloc: CFAllocatorRef,
    response: id,
) -> id {
    if response == nil || !validate_allocator(env, alloc) {
        return nil;
    }
    let auth = challenge(env.objc.borrow::<CFHTTPMessageHostObject>(response));
    let class = env
        .objc
        .get_known_class("_touchHLE_CFHTTPAuthentication", &mut env.mem);
    env.objc.alloc_object(class, Box::new(auth), &mut env.mem)
}

fn CFHTTPAuthenticationCopyMethod(env: &mut Environment, auth: id) -> id {
    if auth == nil {
        return nil;
    }
    let method = env.objc.borrow::<Challenge>(auth).method.clone();
    if method.is_empty() {
        nil
    } else {
        from_rust_string(env, method)
    }
}

fn CFHTTPAuthenticationCopyRealm(env: &mut Environment, auth: id) -> id {
    if auth == nil {
        return nil;
    }
    let realm = env.objc.borrow::<Challenge>(auth).realm.clone();
    realm.map_or(nil, |s| from_rust_string(env, s))
}

fn CFHTTPAuthenticationRequiresAccountDomain(env: &mut Environment, auth: id) -> bool {
    auth != nil && env.objc.borrow::<Challenge>(auth).method == "NTLM"
}

fn CFHTTPAuthenticationRequiresUserNameAndPassword(env: &mut Environment, auth: id) -> bool {
    auth != nil && env.objc.borrow::<Challenge>(auth).method != "Negotiate"
}

fn failure(env: &mut Environment, error: MutPtr<i32>, code: i32) -> bool {
    if !error.is_null() {
        env.mem.write(error, 4); // kCFStreamErrorDomainHTTP
        env.mem.write(error + 1, code);
    }
    false
}

fn CFHTTPAuthenticationIsValid(env: &mut Environment, auth: id, error: MutPtr<i32>) -> bool {
    if auth == nil || env.objc.borrow::<Challenge>(auth).method != "Basic" {
        return failure(env, error, -1000);
    }
    true
}

fn credential(env: &mut Environment, dict: id, name: &'static str) -> Option<String> {
    let key = get_static_str(env, name);
    let value: id = msg![env; dict objectForKey:key];
    (value != nil).then(|| to_rust_string(env, value).into_owned())
}

fn CFHTTPMessageApplyCredentialDictionary(
    env: &mut Environment,
    request: id,
    auth: id,
    dict: id,
    error: MutPtr<i32>,
) -> bool {
    if !CFHTTPAuthenticationIsValid(env, auth, error) {
        return false;
    }
    if request == nil
        || !env
            .objc
            .borrow::<CFHTTPMessageHostObject>(request)
            .is_request
    {
        return failure(env, error, -1);
    }
    let Some(user) = credential(env, dict, "kCFHTTPAuthenticationUsername") else {
        return failure(env, error, -1001);
    };
    if user.contains(':') {
        return failure(env, error, -1001);
    }
    let Some(password) = credential(env, dict, "kCFHTTPAuthenticationPassword") else {
        return failure(env, error, -1002);
    };
    let header = if env.objc.borrow::<Challenge>(auth).proxy {
        "Proxy-Authorization"
    } else {
        "Authorization"
    };
    let encoded = base64_encode(format!("{user}:{password}").as_bytes());
    let value = format!("Basic {}", String::from_utf8(encoded).unwrap());
    let host = env.objc.borrow_mut::<CFHTTPMessageHostObject>(request);
    host.headers
        .retain(|(key, _)| !key.eq_ignore_ascii_case(header));
    host.headers.push((header.to_owned(), value));
    true
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CFHTTPAuthenticationCreateFromResponse(_, _)),
    export_c_func!(CFHTTPAuthenticationCopyMethod(_)),
    export_c_func!(CFHTTPAuthenticationCopyRealm(_)),
    export_c_func!(CFHTTPAuthenticationRequiresAccountDomain(_)),
    export_c_func!(CFHTTPAuthenticationRequiresUserNameAndPassword(_)),
    export_c_func!(CFHTTPAuthenticationIsValid(_, _)),
    export_c_func!(CFHTTPMessageApplyCredentialDictionary(_, _, _, _)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_challenge_preserves_quoted_realm_and_status() {
        let mut response = CFHTTPMessageHostObject::default();
        super::super::parse_head_into(
            &mut response,
            "HTTP/1.0 407 Custom wording\r\nProxy-Authenticate: basic realm=\"a,b\"\r\n",
        );
        assert_eq!(
            response.status_line.as_deref(),
            Some("HTTP/1.0 407 Custom wording")
        );
        let auth = challenge(&response);
        assert!(auth.proxy);
        assert_eq!(auth.method, "Basic");
        assert_eq!(auth.realm.as_deref(), Some("a,b"));
        response.status_code = 401;
        assert!(challenge(&response).method.is_empty());
    }
}
