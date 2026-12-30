/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `NSURLConnection`.
//!
//! HTTP and HTTPS requests use the host transport when `--allow-network-access`
//! is enabled. Synchronous calls use the timeout-bounded transport directly;
//! asynchronous delegate and block APIs run on a worker and deliver callbacks
//! in the delegate queue, or else on the run loop the connection is scheduled
//! in. The app-specific fake-success override is retained.
//!
//! <https://developer.apple.com/documentation/foundation/nsurlconnection/setdelegatequeue(_:)>

use crate::abi::{CallFromHost, GuestFunction};
use crate::frameworks::foundation::ns_object::perform_selector_on_run_loop;
use crate::frameworks::foundation::ns_url_session::responds_to;
use crate::frameworks::foundation::url_loading;
use crate::mem::{ConstVoidPtr, MutPtr, MutVoidPtr};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};
use std::sync::mpsc::TryRecvError;

fn fake_network_success_enabled() -> bool {
    std::env::var_os("TOUCHHLE_FAKE_NETWORK_SUCCESS").is_some()
}

#[derive(Default)]
struct NSURLConnectionHostObject {
    /// `NSURLRequest *`, retained for the lifetime of the connection.
    request: id,
    /// `id<NSURLConnectionDelegate>`, retained for the lifetime of the connection.
    delegate: id,
    /// `NSOperationQueue *` that callbacks are delivered on, or nil if they
    /// are delivered on `run_loop`.
    delegate_queue: id,
    /// `NSRunLoop *` set by `scheduleInRunLoop:forMode:`, otherwise the one of
    /// the thread that started the connection. Run loops are never deallocated.
    run_loop: id,
    /// Copied block for sendAsynchronousRequest:queue:completionHandler:.
    completion_handler: id,
    /// The host worker's result channel. Only polled on the guest thread.
    receiver: Option<url_loading::HttpReceiver>,
    /// A result that waits for an operation in `delegate_queue` to deliver it.
    result: Option<url_loading::HttpResult>,
    started: bool,
    cancelled: bool,
    finished: bool,
}
impl HostObject for NSURLConnectionHostObject {}

fn make_fake_success_data(env: &mut crate::Environment) -> id {
    let body = b"{}";
    let len: u32 = body.len().try_into().unwrap();
    let ptr = env.mem.alloc(len);
    env.mem.bytes_at_mut(ptr.cast(), len).copy_from_slice(body);
    let bytes_ptr = ptr.cast_const().cast_void();
    let data: id = msg_class![env; NSData dataWithBytes:bytes_ptr length:len];
    env.mem.free(ptr.cast());
    data
}

fn make_fake_http_response(env: &mut crate::Environment, request: id) -> id {
    use crate::frameworks::foundation::ns_string::from_rust_string;

    let url: id = if request != nil {
        let req_url: id = msg![env; request URL];
        req_url
    } else {
        nil
    };
    let headers: id = msg_class![env; NSMutableDictionary new];
    autorelease(env, headers);
    let content_type_key = from_rust_string(env, "Content-Type".to_string());
    autorelease(env, content_type_key);
    let content_type_val = from_rust_string(env, "application/json".to_string());
    autorelease(env, content_type_val);
    () = msg![env; headers setObject:content_type_val forKey:content_type_key];
    let content_len_key = from_rust_string(env, "Content-Length".to_string());
    autorelease(env, content_len_key);
    let content_len_val = from_rust_string(env, "2".to_string());
    autorelease(env, content_len_val);
    () = msg![env; headers setObject:content_len_val forKey:content_len_key];
    let version = from_rust_string(env, "HTTP/1.1".to_string());
    autorelease(env, version);
    let response: id = msg_class![env; NSHTTPURLResponse alloc];
    let response: id = msg![env;
        response initWithURL:url
                 statusCode:200
                HTTPVersion:version
               headerFields:headers];
    autorelease(env, response)
}

fn invoke_completion_handler(
    env: &mut crate::Environment,
    handler: id,
    response: id,
    data: id,
    error: id,
) {
    if handler == nil {
        return;
    }
    // Apple Block ABI: word 3 of the block literal is the invoke pointer.
    let invoke_addr: u32 = env.mem.read(handler.cast::<u32>() + 3u32);
    if invoke_addr == 0 {
        log!("Warning: NSURLConnection completion block has a NULL invoke pointer");
        return;
    }
    let invoke = GuestFunction::from_addr_with_thumb_bit(invoke_addr);
    let block_arg: ConstVoidPtr = handler.cast_const().cast();
    let _: () = invoke.call_from_host(env, (block_arg, response, data, error));
}

/// Finish the connection exactly once and deliver the result on the guest
/// thread. The timer which called this method retains the connection through
/// the callbacks, even if the app releases its own reference from a callback.
fn finish_connection(
    env: &mut crate::Environment,
    connection: id,
    response: id,
    data: id,
    error: id,
) {
    let (delegate, handler) = {
        let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(connection);
        if host.cancelled || host.finished {
            return;
        }
        host.finished = true;
        host.receiver = None;
        (host.delegate, host.completion_handler)
    };

    if delegate != nil {
        if error != nil {
            if responds_to(env, delegate, "connection:didFailWithError:") {
                () = msg![env; delegate connection:connection didFailWithError:error];
            }
        } else {
            if responds_to(env, delegate, "connection:didReceiveResponse:") {
                () = msg![env; delegate connection:connection didReceiveResponse:response];
            }
            if responds_to(env, delegate, "connection:didReceiveData:") {
                () = msg![env; delegate connection:connection didReceiveData:data];
            }
            if responds_to(env, delegate, "connectionDidFinishLoading:") {
                () = msg![env; delegate connectionDidFinishLoading:connection];
            }
        }
    }
    invoke_completion_handler(env, handler, response, data, error);

    let owned_handler = {
        let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(connection);
        std::mem::replace(&mut host.completion_handler, nil)
    };
    release(env, owned_handler);
}

/// Send `selector_name` to the connection from its run loop.
fn perform_on_run_loop(
    env: &mut crate::Environment,
    connection: id,
    selector_name: &str,
    delay: f64,
) {
    let selector = env
        .objc
        .register_host_selector(selector_name.to_string(), &mut env.mem);
    let run_loop = env
        .objc
        .borrow::<NSURLConnectionHostObject>(connection)
        .run_loop;
    perform_selector_on_run_loop(env, connection, selector, nil, delay, run_loop);
}

/// Arrange for the result of `receiver` to be delivered where the app asked
/// for it.
fn await_result(
    env: &mut crate::Environment,
    connection: id,
    receiver: url_loading::HttpReceiver,
) {
    let host = env
        .objc
        .borrow_mut::<NSURLConnectionHostObject>(connection);
    host.receiver = Some(receiver);
    if host.delegate_queue != nil {
        url_loading::start_waiting(env, connection, "_touchHLE_waitForNetwork");
    } else {
        perform_on_run_loop(env, connection, "_touchHLE_pollNetwork", 0.0);
    }
}

/// Call the delegate or completion handler with the result of the request.
fn deliver_result(env: &mut crate::Environment, connection: id, result: url_loading::HttpResult) {
    match result {
        Ok(response) => {
            let (ns_response, data) = url_loading::make_foundation_response(env, &response);
            finish_connection(env, connection, ns_response, data, nil);
        }
        Err(network_error) => {
            let error = url_loading::make_foundation_error(env, &network_error);
            finish_connection(env, connection, nil, nil, error);
        }
    }
}

fn start_connection(env: &mut crate::Environment, connection: id) {
    let request = {
        let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(connection);
        if host.started || host.cancelled || host.finished {
            return;
        }
        host.started = true;
        host.request
    };
    let host = env.objc.borrow::<NSURLConnectionHostObject>(connection);
    if host.run_loop == nil && host.delegate_queue == nil {
        let run_loop: id = msg_class![env; NSRunLoop currentRunLoop];
        env.objc
            .borrow_mut::<NSURLConnectionHostObject>(connection)
            .run_loop = run_loop;
    }

    if let Some(local_result) = url_loading::try_local_file_request(env, request) {
        let receiver = url_loading::immediate_async_result(local_result);
        await_result(env, connection, receiver);
        return;
    }

    if fake_network_success_enabled() {
        let queue = env
            .objc
            .borrow::<NSURLConnectionHostObject>(connection)
            .delegate_queue;
        if queue != nil {
            url_loading::perform_on_queue(env, queue, connection, "_touchHLE_deliverSuccess");
        } else {
            perform_on_run_loop(env, connection, "_touchHLE_deliverSuccess", 0.0);
        }
        return;
    }

    let request_data = url_loading::request_from_objc(env, request, nil, None);
    let receiver = url_loading::send_async(request_data, env.options.network_access);
    await_result(env, connection, receiver);
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSURLConnection: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::<NSURLConnectionHostObject>::default();
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (bool)canHandleRequest:(id)_request {
    // HTTP and HTTPS are supported; connectivity is checked when the request
    // is actually started (and remains controlled by --allow-network-access).
    true
}

// MARK: - Synchronous API

+ (id)sendSynchronousRequest:(id)request
           returningResponse:(MutPtr<id>)response_ptr
                       error:(MutPtr<id>)error_ptr {
    let result = if let Some(local_result) = url_loading::try_local_file_request(env, request) {
        local_result
    } else if fake_network_success_enabled() {
        log!("NSURLConnection synchronous request: using app-specific fake JSON response");
        if !response_ptr.is_null() {
            let response = make_fake_http_response(env, request);
            env.mem.write(response_ptr, response);
        }
        return make_fake_success_data(env);
    } else {
        url_loading::send(
            url_loading::request_from_objc(env, request, nil, None),
            env.options.network_access,
        )
    };
    match result {
        Ok(response) => {
            let (ns_response, data) = url_loading::make_foundation_response(env, &response);
            if !response_ptr.is_null() {
                env.mem.write(response_ptr, ns_response);
            }
            data
        }
        Err(network_error) => {
            if !response_ptr.is_null() {
                env.mem.write(response_ptr, nil);
            }
            if !error_ptr.is_null() {
                let error = url_loading::make_foundation_error(env, &network_error);
                env.mem.write(error_ptr, error);
            }
            nil
        }
    }
}

// MARK: - Block-based asynchronous API

+ (())sendAsynchronousRequest:(id)request
                        queue:(id)queue
            completionHandler:(MutVoidPtr)handler {
    if handler.is_null() {
        return;
    }

    if request == nil {
        let error = url_loading::make_foundation_error(
            env,
            &url_loading::HttpError {
                code: -1000,
                description: "The URL request is nil.".to_string(),
            },
        );
        let handler: id = handler.cast();
        invoke_completion_handler(env, handler, nil, nil, error);
        return;
    }

    let connection: id = msg_class![env; NSURLConnection alloc];
    let connection: id = msg![env;
        connection initWithRequest:request
                          delegate:nil
                  startImmediately:false];
    if connection == nil {
        return;
    }
    let handler_object: id = handler.cast();
    let copied_handler: id = msg![env; handler_object copy];
    env.objc
        .borrow_mut::<NSURLConnectionHostObject>(connection)
        .completion_handler = copied_handler;
    () = msg![env; connection setDelegateQueue:queue];
    () = msg![env; connection start];
    // The thread or timer that waits for the result has retained the
    // connection. Drop this method's ownership; the connection is released
    // after its result has been delivered.
    release(env, connection);
}

// MARK: - Asynchronous delegate API

+ (id)connectionWithRequest:(id)request delegate:(id)delegate {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithRequest:request delegate:delegate];
    autorelease(env, new)
}

- (id)initWithRequest:(id)request delegate:(id)delegate {
    msg![env; this initWithRequest:request delegate:delegate startImmediately:true]
}

- (id)initWithRequest:(id)request
             delegate:(id)delegate
     startImmediately:(bool)start_immediately {
    if request == nil {
        log!("NSURLConnection initWithRequest: nil request — returning nil");
        release(env, this);
        return nil;
    }
    retain(env, request);
    retain(env, delegate);
    {
        let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(this);
        host.request = request;
        host.delegate = delegate;
        host.cancelled = false;
        host.finished = false;
        host.started = false;
    }
    if start_immediately {
        () = msg![env; this start];
    }
    this
}

- (())start {
    start_connection(env, this);
}

// The run loop's mode is ignored, like for other sources.
// https://developer.apple.com/documentation/foundation/nsurlconnection/schedule(in:formode:)
- (())scheduleInRunLoop:(id)run_loop forMode:(id)_mode {
    env.objc.borrow_mut::<NSURLConnectionHostObject>(this).run_loop = run_loop;
}
- (())unscheduleFromRunLoop:(id)run_loop forMode:(id)_mode {
    let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(this);
    // A connection that is loading still needs somewhere to report to.
    if host.run_loop == run_loop && !host.started {
        host.run_loop = nil;
    }
}

// Internal timer callback for the legacy fake-success profile.
- (())_touchHLE_deliverSuccess {
    let request = {
        let host = env.objc.borrow::<NSURLConnectionHostObject>(this);
        if host.cancelled || host.finished {
            return;
        }
        host.request
    };
    log!("NSURLConnection: delivering app-specific fake HTTP 200 success");
    let response = make_fake_http_response(env, request);
    let data = make_fake_success_data(env);
    finish_connection(env, this, response, data, nil);
}

// Runs on a guest thread of its own if there is a delegate queue.
- (())_touchHLE_waitForNetwork {
    let pool: id = msg_class![env; NSAutoreleasePool new];
    let result = url_loading::wait_for_result(env, |env| {
        let host = env.objc.borrow::<NSURLConnectionHostObject>(this);
        if host.cancelled || host.finished {
            return None;
        }
        Some(host.receiver.as_ref()?.try_recv())
    });
    if result.is_none() {
        release(env, pool);
        return;
    }
    let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(this);
    host.receiver = None;
    host.result = result;
    let queue = host.delegate_queue;
    url_loading::perform_on_queue(env, queue, this, "_touchHLE_deliverResult");
    release(env, pool);
}

- (())_touchHLE_deliverResult {
    let result = env.objc.borrow_mut::<NSURLConnectionHostObject>(this).result.take();
    if let Some(result) = result {
        deliver_result(env, this, result);
    }
}

// Polling callback for a real host request. No guest pointers or Objective-C
// objects are ever passed to the background worker.
- (())_touchHLE_pollNetwork {
    let poll = {
        let host = env.objc.borrow::<NSURLConnectionHostObject>(this);
        if host.cancelled || host.finished {
            return;
        }
        let Some(receiver) = host.receiver.as_ref() else {
            return;
        };
        receiver.try_recv()
    };
    match poll {
        Ok(result) => deliver_result(env, this, result),
        Err(TryRecvError::Empty) => {
            perform_on_run_loop(env, this, "_touchHLE_pollNetwork", 0.05);
        }
        Err(TryRecvError::Disconnected) => {
            deliver_result(env, this, Err(url_loading::worker_stopped_error()));
        }
    }
}

- (())cancel {
    let receiver = {
        let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(this);
        host.cancelled = true;
        host.receiver.take()
    };
    drop(receiver);
}

- (id)originalRequest {
    env.objc.borrow::<NSURLConnectionHostObject>(this).request
}
- (id)currentRequest {
    env.objc.borrow::<NSURLConnectionHostObject>(this).request
}

- (())setDelegateQueue:(id)queue {
    retain(env, queue);
    let old_queue = {
        let host = env.objc.borrow_mut::<NSURLConnectionHostObject>(this);
        std::mem::replace(&mut host.delegate_queue, queue)
    };
    release(env, old_queue);
}

- (id)delegateQueue {
    env.objc.borrow::<NSURLConnectionHostObject>(this).delegate_queue
}

- (())dealloc {
    let (request, delegate, delegate_queue, completion_handler) = {
        let host = env.objc.borrow::<NSURLConnectionHostObject>(this);
        (
            host.request,
            host.delegate,
            host.delegate_queue,
            host.completion_handler,
        )
    };
    release(env, request);
    release(env, delegate);
    release(env, delegate_queue);
    release(env, completion_handler);
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

};
