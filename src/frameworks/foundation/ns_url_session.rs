/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! `NSURLSession`, `NSURLSessionConfiguration` and `NSURLSessionTask`
//! (iOS 7+ networking). HTTP/HTTPS requests use the host transport when
//! `--allow-network-access` is enabled. Workers operate on copied Rust request
//! data and results are delivered in the session's delegate queue, never from
//! a host worker thread.
//!
//! The shape of the API faithfully follows Apple's reference:
//! - `+[NSURLSessionConfiguration defaultSessionConfiguration]` /
//!   `ephemeralSessionConfiguration` /
//!   `backgroundSessionConfigurationWithIdentifier:`
//! - `+[NSURLSession sessionWithConfiguration:]`,
//!   `+[NSURLSession sessionWithConfiguration:delegate:delegateQueue:]`,
//!   `+[NSURLSession sharedSession]`
//! - Task creation: `dataTaskWithRequest:`, `dataTaskWithURL:` and their
//!   `completionHandler:` variants (plus download/upload spellings).
//! - `NSURLSessionTask`: `resume`, `suspend`, `cancel`, and the read-only
//!   `state`, `taskIdentifier`, `originalRequest`, `currentRequest`, `error`.
//!
//! HTTP status codes (including 4xx/5xx) are returned as normal responses;
//! only transport failures are reported through NSError. Background sessions
//! are executed in-process and do not survive emulator shutdown.
use super::{NSInteger, NSUInteger};
use crate::abi::{CallFromHost, GuestFunction};
use crate::dyld::HostFunction;
use crate::frameworks::foundation::url_loading;
use crate::libc::blocks::{_Block_copy, _Block_release};
use crate::mem::{ConstVoidPtr, MutPtr, Ptr};
use crate::objc::{
    autorelease, id, msg, msg_class, msg_super, nil, objc_classes, release, retain, ClassExports,
    HostObject,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::TryRecvError;

// NSURLSessionTaskState values (Apple's enum).
const NS_URL_SESSION_TASK_STATE_RUNNING: i64 = 0;
const NS_URL_SESSION_TASK_STATE_SUSPENDED: i64 = 1;
const NS_URL_SESSION_TASK_STATE_CANCELING: i64 = 2;
const NS_URL_SESSION_TASK_STATE_COMPLETED: i64 = 3;

// NSURLSessionResponseDisposition values.
const NS_URL_SESSION_RESPONSE_CANCEL: NSInteger = 0;
const NS_URL_SESSION_RESPONSE_BECOME_DOWNLOAD: NSInteger = 2;

/// Apple Block ABI: word offset 3 (== byte offset 12) of a block struct holds
/// its `invoke` function pointer.
/// <https://clang.llvm.org/docs/Block-ABI-Apple.html>
const BLOCK_INVOKE_WORD_OFFSET: u32 = 3;

#[derive(Default)]
pub struct State {
    /// Monotonic counter used to hand out unique task identifiers within this
    /// emulated process.
    next_task_identifier: u64,
    /// Strongly held process-wide `+[NSURLSession sharedSession]` instance.
    shared_session: id,
    /// Invoke function and descriptor shared by the blocks that delegates get
    /// from [make_disposition_handler].
    disposition_handler: Option<(GuestFunction, MutPtr<u32>)>,
}
impl State {
    fn get(env: &mut crate::Environment) -> &mut State {
        &mut env.framework_state.foundation.ns_url_session
    }
}

// ---------------------------------------------------------------------------
// Host objects.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct NSURLSessionConfigurationHostObject {
    /// `NSString *` identifier for background configurations (else nil).
    identifier: id,
    allows_cellular_access: bool,
    http_additional_headers: id,
    /// `NSURLCache *`, retained when explicitly supplied by the guest.
    url_cache: id,
    http_cookie_storage: id,
    /// NSURLRequestCachePolicy / NSUInteger.
    request_cache_policy: NSUInteger,
    network_service_type: NSUInteger,
    timeout_interval_for_request: f64,
    timeout_interval_for_resource: f64,
}
impl HostObject for NSURLSessionConfigurationHostObject {}

#[derive(Default)]
struct NSURLSessionHostObject {
    configuration: id,
    delegate: id,
    delegate_queue: id,
    session_description: id,
    /// Tasks that were resumed and haven't completed. They retain the session,
    /// not the other way round.
    active_tasks: Vec<id>,
    /// Whether the session is to let go of its delegate after its last task.
    invalidated: bool,
}
impl HostObject for NSURLSessionHostObject {}

#[derive(Default)]
struct NSURLSessionTaskHostObject {
    /// Retained until completion/deallocation so delegate callbacks remain valid.
    session: id,
    /// `NSURLRequest *` — retained.
    original_request: id,
    /// `NSData *` supplied to an upload-task factory, if any.
    upload_body: id,
    /// The copied completion-handler block, or nil.
    completion_handler: id,
    /// `-setTaskDescription:` copy, shown in debugging tools. Purely
    /// informational, but Appodeal and other networking libraries set it.
    task_description: id,
    state: i64,
    task_identifier: u64,
    is_download: bool,
    /// Stored `NSURLResponse *` and `NSError *` for the task accessors.
    response: id,
    error: id,
    bytes_received: i64,
    bytes_sent: i64,
    receiver: Option<url_loading::HttpReceiver>,
    /// A result that waits to be delivered in the delegate queue.
    result: Option<url_loading::HttpResult>,
    /// Whether the delegate has the response, but hasn't said yet what to do
    /// with the task. The task is retained meanwhile.
    awaiting_disposition: bool,
}
impl HostObject for NSURLSessionTaskHostObject {}

/// Invoke a `void (^)(NSData *, NSURLResponse *, NSError *)` completion block.
/// Returns silently if `block` is nil or its invoke pointer is zero.
fn invoke_completion_handler(
    env: &mut crate::Environment,
    block: id,
    data: id,
    response: id,
    error: id,
) {
    if block == nil {
        return;
    }
    let block_ptr: crate::mem::MutPtr<u32> = Ptr::from_bits(block.to_bits());
    let invoke_addr: u32 = env.mem.read(block_ptr + BLOCK_INVOKE_WORD_OFFSET);
    if invoke_addr == 0 {
        log!(
            "Warning: NSURLSession completion block {:?} has NULL invoke \
             pointer; not calling.",
            block
        );
        return;
    }
    let invoke = GuestFunction::from_addr_with_thumb_bit(invoke_addr);
    let block_arg: ConstVoidPtr = Ptr::from_bits(block.to_bits()).cast_const();
    <GuestFunction as CallFromHost<(), (ConstVoidPtr, id, id, id)>>::call_from_host(
        &invoke,
        env,
        (block_arg, data, response, error),
    );
}

/// Invoke a `void (^)(NSArray *, NSArray *, NSArray *)` block, as used by
/// `-[NSURLSession getTasksWithCompletionHandler:]`.
fn invoke_tasks_handler(env: &mut crate::Environment, block: id, a: id, b: id, c: id) {
    if block == nil {
        return;
    }
    let block_ptr: crate::mem::MutPtr<u32> = Ptr::from_bits(block.to_bits());
    let invoke_addr: u32 = env.mem.read(block_ptr + BLOCK_INVOKE_WORD_OFFSET);
    if invoke_addr == 0 {
        return;
    }
    let invoke = GuestFunction::from_addr_with_thumb_bit(invoke_addr);
    let block_arg: ConstVoidPtr = Ptr::from_bits(block.to_bits()).cast_const();
    <GuestFunction as CallFromHost<(), (ConstVoidPtr, id, id, id)>>::call_from_host(
        &invoke,
        env,
        (block_arg, a, b, c),
    );
}

#[derive(Clone, Copy)]
enum TaskKind {
    Data,
    Download,
    Upload,
}

/// Shared task-creation logic. The session and request are retained so an
/// in-flight task never outlives objects it needs for callback delivery.
fn make_task(
    env: &mut crate::Environment,
    session: id,
    request: id,
    handler: id,
    kind: TaskKind,
    upload_body: id,
) -> id {
    let task: id = match kind {
        TaskKind::Data => msg_class![env; NSURLSessionDataTask alloc],
        TaskKind::Download => msg_class![env; NSURLSessionDownloadTask alloc],
        TaskKind::Upload => msg_class![env; NSURLSessionUploadTask alloc],
    };
    let task: id = msg![env; task init];

    retain(env, session);
    retain(env, request);
    retain(env, upload_body);
    let copied_handler: id = if handler == nil {
        nil
    } else {
        msg![env; handler copy]
    };

    let identifier = {
        let state = State::get(env);
        let id_value = state.next_task_identifier;
        state.next_task_identifier += 1;
        id_value
    };

    {
        let host = env.objc.borrow_mut::<NSURLSessionTaskHostObject>(task);
        host.session = session;
        host.original_request = request;
        host.upload_body = upload_body;
        host.completion_handler = copied_handler;
        host.state = NS_URL_SESSION_TASK_STATE_SUSPENDED;
        host.task_identifier = identifier;
        host.is_download = matches!(kind, TaskKind::Download);
        host.response = nil;
        host.error = nil;
        host.bytes_received = 0;
        host.bytes_sent = 0;
        host.task_description = nil;
        host.receiver = None;
        host.result = None;
    }

    autorelease(env, task)
}

pub(crate) fn responds_to(env: &mut crate::Environment, target: id, selector_name: &str) -> bool {
    if target == nil {
        return false;
    }
    let sel = env
        .objc
        .lookup_selector(selector_name)
        .unwrap_or_else(|| env.objc.register_host_selector(selector_name.to_string(), &mut env.mem));
    msg![env; target respondsToSelector:sel]
}

/// Send `selector_name` to `task` in the delegate queue of its session.
///
/// All delegate method calls and completion handlers are performed there,
/// whichever thread the task was resumed on.
/// <https://developer.apple.com/documentation/foundation/urlsession/delegatequeue>
fn perform_in_delegate_queue(env: &mut crate::Environment, task: id, selector_name: &str) {
    let session = env.objc.borrow::<NSURLSessionTaskHostObject>(task).session;
    let queue = env
        .objc
        .borrow::<NSURLSessionHostObject>(session)
        .delegate_queue;
    url_loading::perform_on_queue(env, queue, task, selector_name);
}

/// Create a `void (^)(NSURLSessionResponseDisposition)` block that lets `task`
/// go on. The caller must release it with [_Block_release].
fn make_disposition_handler(env: &mut crate::Environment, task: id) -> ConstVoidPtr {
    // Five words of block literal, then the captured task.
    // https://clang.llvm.org/docs/Block-ABI-Apple.html
    const SIZE: u32 = 6 * 4;
    let (invoke, descriptor) = match State::get(env).disposition_handler {
        Some(parts) => parts,
        None => {
            let function: HostFunction = &(_touchHLE_NSURLSessionDispositionHandler
                as fn(&mut crate::Environment, ConstVoidPtr, NSInteger));
            let invoke = env.dyld.create_guest_function(
                &mut env.mem,
                "_touchHLE_NSURLSessionDispositionHandler",
                function,
            );
            let descriptor: MutPtr<u32> = env.mem.alloc(8).cast();
            env.mem.write(descriptor, 0);
            env.mem.write(descriptor + 1, SIZE);
            State::get(env).disposition_handler = Some((invoke, descriptor));
            (invoke, descriptor)
        }
    };
    let isa = env.objc.get_known_class("_touchHLE_NSBlock", &mut env.mem);
    let words = [
        isa.to_bits(),
        0,
        0,
        invoke.addr_with_thumb_bit(),
        descriptor.to_bits(),
        task.to_bits(),
    ];
    let literal: MutPtr<u32> = env.mem.alloc(SIZE).cast();
    for (i, word) in words.into_iter().enumerate() {
        env.mem.write(literal + i as u32, word);
    }
    let block = _Block_copy(env, literal.cast_const().cast());
    env.mem.free(literal.cast());
    block
}

/// Invoke function of [make_disposition_handler]'s blocks.
fn _touchHLE_NSURLSessionDispositionHandler(
    env: &mut crate::Environment,
    block: ConstVoidPtr,
    disposition: NSInteger,
) {
    let task: id = env.mem.read((block.cast::<u32>() + 5).cast());
    // The task was released if the handler has been called before.
    if !std::mem::take(
        &mut env
            .objc
            .borrow_mut::<NSURLSessionTaskHostObject>(task)
            .awaiting_disposition,
    ) {
        return;
    }
    match disposition {
        NS_URL_SESSION_RESPONSE_CANCEL => {
            () = msg![env; task cancel];
        }
        _ => {
            if disposition == NS_URL_SESSION_RESPONSE_BECOME_DOWNLOAD {
                env.objc
                    .borrow_mut::<NSURLSessionTaskHostObject>(task)
                    .is_download = true;
            }
            perform_in_delegate_queue(env, task, "_touchHLE_deliverResult");
        }
    }
    release(env, task);
}

/// Give the response to a data task's delegate. Returns `false` if there is
/// nobody to give it to, in which case the task just goes on.
/// <https://developer.apple.com/documentation/foundation/urlsessiondatadelegate/urlsession(_:datatask:didreceive:completionhandler:)>
fn deliver_response(env: &mut crate::Environment, task: id) -> bool {
    let host = env.objc.borrow::<NSURLSessionTaskHostObject>(task);
    let Some(Ok(result)) = &host.result else {
        return false;
    };
    // Only the headers are needed here, and the body can be large.
    let headers = url_loading::HttpResponse {
        url: result.url.clone(),
        status_code: result.status_code,
        headers: result.headers.clone(),
        body: Vec::new(),
    };
    if host.is_download || host.completion_handler != nil || host.response != nil {
        return false;
    }
    let session = host.session;
    let delegate = env.objc.borrow::<NSURLSessionHostObject>(session).delegate;
    if !responds_to(
        env,
        delegate,
        "URLSession:dataTask:didReceiveResponse:completionHandler:",
    ) {
        return false;
    }
    let response = url_loading::make_foundation_http_response(env, &headers);
    retain(env, response);
    retain(env, task);
    let host = env.objc.borrow_mut::<NSURLSessionTaskHostObject>(task);
    host.response = response;
    host.awaiting_disposition = true;
    let handler = make_disposition_handler(env, task);
    () = msg![env; delegate URLSession:session
                              dataTask:task
                    didReceiveResponse:response
                     completionHandler:handler];
    _Block_release(env, handler);
    true
}

/// Let go of an invalidated session's delegate once no tasks are left.
/// <https://developer.apple.com/documentation/foundation/urlsession/finishtasksandinvalidate()>
fn finish_invalidation(env: &mut crate::Environment, session: id) {
    let host = env.objc.borrow_mut::<NSURLSessionHostObject>(session);
    if !host.invalidated || !host.active_tasks.is_empty() || host.delegate == nil {
        return;
    }
    let queue = host.delegate_queue;
    url_loading::perform_on_queue(env, queue, session, "_touchHLE_becomeInvalid");
}

/// Forget a task that has completed.
fn remove_active_task(env: &mut crate::Environment, session: id, task: id) {
    env.objc
        .borrow_mut::<NSURLSessionHostObject>(session)
        .active_tasks
        .retain(|&other| other != task);
    finish_invalidation(env, session);
}

fn save_download_to_temporary_file(
    env: &mut crate::Environment,
    task_identifier: u64,
    bytes: &[u8],
) -> Result<id, url_loading::HttpError> {
    use crate::frameworks::foundation::ns_string::from_rust_string;
    static NEXT_DOWNLOAD_FILE: AtomicU64 = AtomicU64::new(0);

    let unique = NEXT_DOWNLOAD_FILE.fetch_add(1, Ordering::Relaxed);
    let path = env.fs.home_directory().join(format!(
        "tmp/touchHLE_download_{}_{}_{}.tmp",
        std::process::id(),
        task_identifier,
        unique
    ));
    env.fs
        .write(&path, bytes)
        .map_err(|_| url_loading::HttpError {
            code: -3000,
            description: "Could not write the downloaded file into the app's temporary directory."
                .to_string(),
        })?;
    let path_string = from_rust_string(env, path.as_str().to_string());
    autorelease(env, path_string);
    let location: id = msg_class![env; NSURL fileURLWithPath:path_string];
    Ok(location)
}

fn finish_task(env: &mut crate::Environment, task: id, result: url_loading::HttpResult) {
    let (is_download, identifier, current_state) = {
        let host = env.objc.borrow::<NSURLSessionTaskHostObject>(task);
        (host.is_download, host.task_identifier, host.state)
    };
    if current_state == NS_URL_SESSION_TASK_STATE_COMPLETED {
        return;
    }

    let (result, download_location) = match result {
        Ok(response) if is_download => {
            match save_download_to_temporary_file(env, identifier, &response.body) {
                Ok(location) => (Ok(response), location),
                Err(error) => (Err(error), nil),
            }
        }
        other => (other, nil),
    };

    let (response_object, first_result, error_object, received) = match result {
        Ok(response) => {
            let (response_object, first_result) = if is_download {
                (
                    url_loading::make_foundation_http_response(env, &response),
                    download_location,
                )
            } else {
                url_loading::make_foundation_response(env, &response)
            };
            (
                response_object,
                first_result,
                nil,
                response.body.len().min(i64::MAX as usize) as i64,
            )
        }
        Err(error) => (nil, nil, url_loading::make_foundation_error(env, &error), 0),
    };

    // The delegate may have the response object already.
    let response_object = match env.objc.borrow::<NSURLSessionTaskHostObject>(task).response {
        response if response != nil && response_object != nil => response,
        _ => response_object,
    };
    retain(env, response_object);
    retain(env, error_object);
    let (session, handler, previous_response, previous_error) = {
        let host = env.objc.borrow_mut::<NSURLSessionTaskHostObject>(task);
        host.state = NS_URL_SESSION_TASK_STATE_COMPLETED;
        host.receiver = None;
        host.bytes_received = received;
        let handler = std::mem::replace(&mut host.completion_handler, nil);
        let previous_response = std::mem::replace(&mut host.response, response_object);
        let previous_error = std::mem::replace(&mut host.error, error_object);
        (host.session, handler, previous_response, previous_error)
    };
    release(env, previous_response);
    release(env, previous_error);

    if handler != nil {
        invoke_completion_handler(env, handler, first_result, response_object, error_object);
        release(env, handler);
        remove_active_task(env, session, task);
        return;
    }
    let delegate: id = if session != nil {
        env.objc.borrow::<NSURLSessionHostObject>(session).delegate
    } else {
        nil
    };
    if delegate == nil {
        remove_active_task(env, session, task);
        return;
    }
    if error_object == nil {
        if is_download {
            if responds_to(
                env,
                delegate,
                "URLSession:downloadTask:didFinishDownloadingToURL:",
            ) {
                () = msg![env; delegate URLSession:session downloadTask:task didFinishDownloadingToURL:first_result];
            }
        } else if responds_to(env, delegate, "URLSession:dataTask:didReceiveData:") {
            () = msg![env; delegate URLSession:session dataTask:task didReceiveData:first_result];
        }
    }
    if responds_to(env, delegate, "URLSession:task:didCompleteWithError:") {
        () = msg![env; delegate URLSession:session task:task didCompleteWithError:error_object];
    }
    remove_active_task(env, session, task);
}

fn start_task_network(env: &mut crate::Environment, task: id) {
    let (session, request, upload_body, existing_receiver) = {
        let host = env.objc.borrow::<NSURLSessionTaskHostObject>(task);
        (
            host.session,
            host.original_request,
            host.upload_body,
            host.receiver.is_some(),
        )
    };
    if existing_receiver {
        // The task was suspended. The thread that waits for it is still there.
        return;
    }

    if let Some(local_result) = url_loading::try_local_file_request(env, request) {
        env.objc
            .borrow_mut::<NSURLSessionTaskHostObject>(task)
            .receiver = Some(url_loading::immediate_async_result(local_result));
        url_loading::start_waiting(env, task, "_touchHLE_waitForNetwork");
        return;
    }

    let (additional_headers, timeout) = if session != nil {
        let configuration: id = msg![env; session configuration];
        if configuration != nil {
            (
                msg![env; configuration HTTPAdditionalHeaders],
                Some(msg![env; configuration timeoutIntervalForRequest]),
            )
        } else {
            (nil, None)
        }
    } else {
        (nil, None)
    };
    let mut request_data =
        url_loading::request_from_objc(env, request, additional_headers, timeout);
    if upload_body != nil {
        request_data = match request_data {
            Ok(mut request_data) => {
                let length: NSUInteger = msg![env; upload_body length];
                if length > 64 * 1024 * 1024 {
                    Err(url_loading::HttpError {
                        code: -1103,
                        description: "The upload body exceeds touchHLE's 64 MiB safety limit."
                            .to_string(),
                    })
                } else if length == 0 {
                    request_data.body.clear();
                    Ok(request_data)
                } else {
                    let bytes: crate::mem::ConstVoidPtr = msg![env; upload_body bytes];
                    request_data.body = env.mem.bytes_at(bytes.cast(), length).to_vec();
                    Ok(request_data)
                }
            }
            Err(error) => Err(error),
        };
    }
    let bytes_sent = request_data.as_ref().map_or(0, |request| {
        request.body.len().min(i64::MAX as usize) as i64
    });
    let receiver = url_loading::send_async(request_data, env.options.network_access);
    {
        let host = env.objc.borrow_mut::<NSURLSessionTaskHostObject>(task);
        host.bytes_sent = bytes_sent;
        host.receiver = Some(receiver);
    }
    url_loading::start_waiting(env, task, "_touchHLE_waitForNetwork");
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// ===========================================================================
// NSURLSessionConfiguration
// ===========================================================================
@implementation NSURLSessionConfiguration: NSObject

+ (id)allocWithZone:(crate::objc::NSZonePtr)_zone {
    let host = Box::<NSURLSessionConfigurationHostObject>::default();
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (id)defaultSessionConfiguration {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new init];
    autorelease(env, new)
}

+ (id)ephemeralSessionConfiguration {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new init];
    autorelease(env, new)
}

+ (id)backgroundSessionConfigurationWithIdentifier:(id)identifier {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new init];
    retain(env, identifier);
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(new)
        .identifier = identifier;
    autorelease(env, new)
}

// Deprecated spelling kept by some apps.
+ (id)backgroundSessionConfiguration:(id)identifier {
    msg![env; this backgroundSessionConfigurationWithIdentifier:identifier]
}

- (id)init {
    let this: id = msg_super![env; this init];
    {
        let host = env
            .objc
            .borrow_mut::<NSURLSessionConfigurationHostObject>(this);
        host.allows_cellular_access = true;
        // NSURLRequestUseProtocolCachePolicy is the documented default.
        host.request_cache_policy = 0;
        // Apple defaults: 60s request timeout, 7 days resource timeout.
        host.timeout_interval_for_request = 60.0;
        host.timeout_interval_for_resource = 604800.0;
    }
    this
}

- (id)identifier {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .identifier
}

- (bool)allowsCellularAccess {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .allows_cellular_access
}
- (())setAllowsCellularAccess:(bool)value {
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(this)
        .allows_cellular_access = value;
}

- (id)HTTPAdditionalHeaders {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .http_additional_headers
}
- (())setHTTPAdditionalHeaders:(id)headers {
    retain(env, headers);
    let old = env
        .objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .http_additional_headers;
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(this)
        .http_additional_headers = headers;
    release(env, old);
}

- (id)URLCache {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .url_cache
}
- (())setURLCache:(id)url_cache {
    retain(env, url_cache);
    let old = env
        .objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .url_cache;
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(this)
        .url_cache = url_cache;
    release(env, old);
}

- (id)HTTPCookieStorage {
    env.objc.borrow::<NSURLSessionConfigurationHostObject>(this).http_cookie_storage
}
- (())setHTTPCookieStorage:(id)storage {
    retain(env, storage);
    let old = env.objc.borrow::<NSURLSessionConfigurationHostObject>(this).http_cookie_storage;
    env.objc.borrow_mut::<NSURLSessionConfigurationHostObject>(this).http_cookie_storage = storage;
    release(env, old);
}
- (NSUInteger)requestCachePolicy {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .request_cache_policy
}
- (())setRequestCachePolicy:(NSUInteger)policy {
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(this)
        .request_cache_policy = policy;
}

// The value is a transport hint; host networking has no iOS QoS classes.
- (NSUInteger)networkServiceType {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .network_service_type
}
- (())setNetworkServiceType:(NSUInteger)value {
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(this)
        .network_service_type = value;
}

- (f64)timeoutIntervalForRequest {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .timeout_interval_for_request
}
- (())setTimeoutIntervalForRequest:(f64)value {
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(this)
        .timeout_interval_for_request = value;
}

- (f64)timeoutIntervalForResource {
    env.objc
        .borrow::<NSURLSessionConfigurationHostObject>(this)
        .timeout_interval_for_resource
}
- (())setTimeoutIntervalForResource:(f64)value {
    env.objc
        .borrow_mut::<NSURLSessionConfigurationHostObject>(this)
        .timeout_interval_for_resource = value;
}

- (id)copyWithZone:(crate::objc::NSZonePtr)_zone {
    let &NSURLSessionConfigurationHostObject {
        identifier,
        allows_cellular_access,
        http_additional_headers,
        url_cache,
        http_cookie_storage,
        request_cache_policy,
        network_service_type,
        timeout_interval_for_request,
        timeout_interval_for_resource,
    } = env
        .objc
        .borrow::<NSURLSessionConfigurationHostObject>(this);
    let copy: id = msg_class![env; NSURLSessionConfiguration alloc];
    let copy: id = msg![env; copy init];
    let copied_id: id = if identifier == nil {
        nil
    } else {
        msg![env; identifier copy]
    };
    let copied_headers: id = if http_additional_headers == nil {
        nil
    } else {
        msg![env; http_additional_headers copy]
    };
    retain(env, url_cache);
    retain(env, http_cookie_storage);
    {
        let host = env
            .objc
            .borrow_mut::<NSURLSessionConfigurationHostObject>(copy);
        host.identifier = copied_id;
        host.allows_cellular_access = allows_cellular_access;
        host.http_additional_headers = copied_headers;
        host.url_cache = url_cache;
        host.http_cookie_storage = http_cookie_storage;
        host.request_cache_policy = request_cache_policy;
        host.network_service_type = network_service_type;
        host.timeout_interval_for_request = timeout_interval_for_request;
        host.timeout_interval_for_resource = timeout_interval_for_resource;
    }
    copy
}

- (())dealloc {
    let &NSURLSessionConfigurationHostObject {
        identifier,
        http_additional_headers,
        url_cache,
        http_cookie_storage,
        ..
    } = env
        .objc
        .borrow::<NSURLSessionConfigurationHostObject>(this);
    release(env, identifier);
    release(env, http_additional_headers);
    release(env, url_cache);
    release(env, http_cookie_storage);
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

// ===========================================================================
// NSURLSession
// ===========================================================================
@implementation NSURLSession: NSObject

+ (id)allocWithZone:(crate::objc::NSZonePtr)_zone {
    let host = Box::<NSURLSessionHostObject>::default();
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (id)sharedSession {
    let cached = State::get(env).shared_session;
    if cached != nil {
        return cached;
    }
    let config: id = msg_class![env; NSURLSessionConfiguration defaultSessionConfiguration];
    let session: id = msg![env; this sessionWithConfiguration:config];
    retain(env, session);
    State::get(env).shared_session = session;
    session
}

+ (id)sessionWithConfiguration:(id)configuration {
    msg![env; this sessionWithConfiguration:configuration delegate:nil delegateQueue:nil]
}

+ (id)sessionWithConfiguration:(id)configuration
                      delegate:(id)delegate
                 delegateQueue:(id)queue {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new init];

    let copied_config: id = if configuration == nil {
        let default_cfg: id =
            msg_class![env; NSURLSessionConfiguration defaultSessionConfiguration];
        retain(env, default_cfg)
    } else {
        msg![env; configuration copy]
    };
    retain(env, delegate);
    // "If nil, the session creates a serial operation queue for performing all
    // delegate method calls and completion handler calls."
    // https://developer.apple.com/documentation/foundation/urlsession/init(configuration:delegate:delegatequeue:)
    let queue: id = if queue == nil {
        let queue: id = msg_class![env; NSOperationQueue new];
        () = msg![env; queue setMaxConcurrentOperationCount:1i32];
        queue
    } else {
        retain(env, queue)
    };
    {
        let host = env.objc.borrow_mut::<NSURLSessionHostObject>(new);
        host.configuration = copied_config;
        host.delegate = delegate;
        host.delegate_queue = queue;
    }
    autorelease(env, new)
}

- (id)configuration {
    let config = env.objc.borrow::<NSURLSessionHostObject>(this).configuration;
    if config == nil {
        nil
    } else {
        let copy: id = msg![env; config copy];
        autorelease(env, copy)
    }
}
- (id)delegate {
    env.objc.borrow::<NSURLSessionHostObject>(this).delegate
}
- (id)delegateQueue {
    env.objc.borrow::<NSURLSessionHostObject>(this).delegate_queue
}

- (())getTasksWithCompletionHandler:(id)handler {
    // Networking libraries (Appodeal among them) call this on startup to
    // observe existing work.
    let data_tasks: id = msg_class![env; NSMutableArray array];
    let upload_tasks: id = msg_class![env; NSMutableArray array];
    let download_tasks: id = msg_class![env; NSMutableArray array];
    let tasks = env.objc.borrow::<NSURLSessionHostObject>(this).active_tasks.clone();
    let upload_class = env.objc.get_known_class("NSURLSessionUploadTask", &mut env.mem);
    for task in tasks {
        let is_upload: bool = msg![env; task isKindOfClass:upload_class];
        let list = if env.objc.borrow::<NSURLSessionTaskHostObject>(task).is_download {
            download_tasks
        } else if is_upload {
            upload_tasks
        } else {
            data_tasks
        };
        () = msg![env; list addObject:task];
    }
    invoke_tasks_handler(env, handler, data_tasks, upload_tasks, download_tasks);
}

- (id)sessionDescription {
    env.objc.borrow::<NSURLSessionHostObject>(this).session_description
}
- (())setSessionDescription:(id)description {
    let copy: id = if description == nil {
        nil
    } else {
        msg![env; description copy]
    };
    let old = env.objc.borrow::<NSURLSessionHostObject>(this).session_description;
    env.objc.borrow_mut::<NSURLSessionHostObject>(this).session_description = copy;
    release(env, old);
}

- (())getAllTasksWithCompletionHandler:(id)handler {
    () = msg![env; this getTasksWithCompletionHandler:handler];
}

// MARK: - Task creation

- (id)dataTaskWithRequest:(id)request {
    make_task(env, this, request, nil, TaskKind::Data, nil)
}

- (id)dataTaskWithRequest:(id)request
        completionHandler:(id)handler {
    make_task(env, this, request, handler, TaskKind::Data, nil)
}

- (id)dataTaskWithURL:(id)url {
    let request: id = msg_class![env; NSURLRequest requestWithURL:url];
    make_task(env, this, request, nil, TaskKind::Data, nil)
}

- (id)dataTaskWithURL:(id)url
    completionHandler:(id)handler {
    let request: id = msg_class![env; NSURLRequest requestWithURL:url];
    make_task(env, this, request, handler, TaskKind::Data, nil)
}

- (id)downloadTaskWithRequest:(id)request {
    make_task(env, this, request, nil, TaskKind::Download, nil)
}
- (id)downloadTaskWithRequest:(id)request
            completionHandler:(id)handler {
    make_task(env, this, request, handler, TaskKind::Download, nil)
}
- (id)downloadTaskWithURL:(id)url {
    let request: id = msg_class![env; NSURLRequest requestWithURL:url];
    make_task(env, this, request, nil, TaskKind::Download, nil)
}
- (id)downloadTaskWithURL:(id)url
        completionHandler:(id)handler {
    let request: id = msg_class![env; NSURLRequest requestWithURL:url];
    make_task(env, this, request, handler, TaskKind::Download, nil)
}

- (id)uploadTaskWithRequest:(id)request fromData:(id)data {
    make_task(env, this, request, nil, TaskKind::Upload, data)
}
- (id)uploadTaskWithRequest:(id)request
                   fromData:(id)data
          completionHandler:(id)handler {
    make_task(env, this, request, handler, TaskKind::Upload, data)
}
- (id)uploadTaskWithRequest:(id)request fromFile:(id)file_url {
    let data: id = msg_class![env; NSData dataWithContentsOfURL:file_url];
    make_task(env, this, request, nil, TaskKind::Upload, data)
}
- (id)uploadTaskWithRequest:(id)request
                   fromFile:(id)file_url
          completionHandler:(id)handler {
    let data: id = msg_class![env; NSData dataWithContentsOfURL:file_url];
    make_task(env, this, request, handler, TaskKind::Upload, data)
}
- (id)uploadTaskWithStreamedRequest:(id)request {
    make_task(env, this, request, nil, TaskKind::Upload, nil)
}
- (id)uploadTaskWithStreamedRequest:(id)request
                  completionHandler:(id)handler {
    make_task(env, this, request, handler, TaskKind::Upload, nil)
}

// MARK: - Lifecycle

- (())finishTasksAndInvalidate {
    if State::get(env).shared_session == this {
        return; // The shared session can't be invalidated.
    }
    env.objc.borrow_mut::<NSURLSessionHostObject>(this).invalidated = true;
    finish_invalidation(env, this);
}
- (())invalidateAndCancel {
    if State::get(env).shared_session == this {
        return;
    }
    let tasks = env.objc.borrow::<NSURLSessionHostObject>(this).active_tasks.clone();
    for task in tasks {
        () = msg![env; task cancel];
    }
    () = msg![env; this finishTasksAndInvalidate];
}

- (())_touchHLE_becomeInvalid {
    let host = env.objc.borrow_mut::<NSURLSessionHostObject>(this);
    let delegate = std::mem::replace(&mut host.delegate, nil);
    if responds_to(env, delegate, "URLSession:didBecomeInvalidWithError:") {
        () = msg![env; delegate URLSession:this didBecomeInvalidWithError:nil];
    }
    release(env, delegate);
}

- (())dealloc {
    let &NSURLSessionHostObject {
        configuration,
        delegate,
        delegate_queue,
        session_description,
        ..
    } = env.objc.borrow::<NSURLSessionHostObject>(this);
    release(env, configuration);
    release(env, delegate);
    release(env, delegate_queue);
    release(env, session_description);
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

// ===========================================================================
// NSURLSessionTask (data/download/upload tasks all use this host class)
// ===========================================================================
@implementation NSURLSessionTask: NSObject

+ (id)allocWithZone:(crate::objc::NSZonePtr)_zone {
    let host = Box::<NSURLSessionTaskHostObject>::default();
    env.objc.alloc_object(this, host, &mut env.mem)
}

- (())resume {
    let state = env.objc.borrow::<NSURLSessionTaskHostObject>(this).state;
    if state == NS_URL_SESSION_TASK_STATE_COMPLETED
        || state == NS_URL_SESSION_TASK_STATE_CANCELING
        || state == NS_URL_SESSION_TASK_STATE_RUNNING
    {
        return;
    }
    env.objc
        .borrow_mut::<NSURLSessionTaskHostObject>(this)
        .state = NS_URL_SESSION_TASK_STATE_RUNNING;
    let session = env.objc.borrow::<NSURLSessionTaskHostObject>(this).session;
    let active_tasks = &mut env.objc.borrow_mut::<NSURLSessionHostObject>(session).active_tasks;
    if !active_tasks.contains(&this) {
        active_tasks.push(this);
    }
    start_task_network(env, this);
}

- (())suspend {
    let host = env.objc.borrow_mut::<NSURLSessionTaskHostObject>(this);
    if host.state == NS_URL_SESSION_TASK_STATE_RUNNING {
        host.state = NS_URL_SESSION_TASK_STATE_SUSPENDED;
    }
}

- (())cancel {
    let receiver = {
        let host = env.objc.borrow_mut::<NSURLSessionTaskHostObject>(this);
        if host.state == NS_URL_SESSION_TASK_STATE_COMPLETED
            || host.state == NS_URL_SESSION_TASK_STATE_CANCELING
        {
            return;
        }
        host.state = NS_URL_SESSION_TASK_STATE_CANCELING;
        host.receiver.take()
    };
    drop(receiver);
    perform_in_delegate_queue(env, this, "_touchHLE_completeCancellation");
}

- (())_touchHLE_completeCancellation {
    if env.objc.borrow::<NSURLSessionTaskHostObject>(this).state
        != NS_URL_SESSION_TASK_STATE_CANCELING
    {
        return;
    }
    finish_task(
        env,
        this,
        Err(url_loading::HttpError {
            code: -999,
            description: "The request was cancelled.".to_string(),
        }),
    );
}

// Runs on a guest thread of its own.
- (())_touchHLE_waitForNetwork {
    let pool: id = msg_class![env; NSAutoreleasePool new];
    let result = url_loading::wait_for_result(env, |env| {
        let host = env.objc.borrow::<NSURLSessionTaskHostObject>(this);
        match host.state {
            NS_URL_SESSION_TASK_STATE_RUNNING => Some(host.receiver.as_ref()?.try_recv()),
            NS_URL_SESSION_TASK_STATE_SUSPENDED => Some(Err(TryRecvError::Empty)),
            _ => None,
        }
    });
    if result.is_some() {
        env.objc.borrow_mut::<NSURLSessionTaskHostObject>(this).result = result;
        perform_in_delegate_queue(env, this, "_touchHLE_deliverResult");
    }
    release(env, pool);
}

- (())_touchHLE_deliverResult {
    if env.objc.borrow::<NSURLSessionTaskHostObject>(this).state
        == NS_URL_SESSION_TASK_STATE_CANCELING
        || deliver_response(env, this)
    {
        return;
    }
    let result = env.objc.borrow_mut::<NSURLSessionTaskHostObject>(this).result.take();
    if let Some(result) = result {
        finish_task(env, this, result);
    }
}

- (id)taskDescription {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).task_description
}
- (())setTaskDescription:(id)description {
    let copy: id = if description == nil {
        nil
    } else {
        msg![env; description copy]
    };
    let old = env
        .objc
        .borrow::<NSURLSessionTaskHostObject>(this)
        .task_description;
    env.objc
        .borrow_mut::<NSURLSessionTaskHostObject>(this)
        .task_description = copy;
    release(env, old);
}

- (i64)state {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).state
}

- (u64)taskIdentifier {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).task_identifier
}

- (id)originalRequest {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).original_request
}
- (id)currentRequest {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).original_request
}
- (id)response {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).response
}
- (id)error {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).error
}
- (i64)countOfBytesReceived {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).bytes_received
}
- (i64)countOfBytesExpectedToReceive {
    let response = env.objc.borrow::<NSURLSessionTaskHostObject>(this).response;
    if response == nil {
        -1
    } else {
        msg![env; response expectedContentLength]
    }
}
- (i64)countOfBytesSent {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).bytes_sent
}
- (i64)countOfBytesExpectedToSend {
    env.objc.borrow::<NSURLSessionTaskHostObject>(this).bytes_sent
}

- (())dealloc {
    let (
        session,
        original_request,
        upload_body,
        completion_handler,
        task_description,
        response,
        error,
    ) = {
        let host = env.objc.borrow::<NSURLSessionTaskHostObject>(this);
        (
            host.session,
            host.original_request,
            host.upload_body,
            host.completion_handler,
            host.task_description,
            host.response,
            host.error,
        )
    };
    release(env, session);
    release(env, original_request);
    release(env, upload_body);
    release(env, completion_handler);
    release(env, task_description);
    release(env, response);
    release(env, error);
    env.objc.dealloc_object(this, &mut env.mem);
}

@end

// Subclass spellings used by apps that down-cast; they all behave identically
// to NSURLSessionTask in this offline stub.
@implementation NSURLSessionDataTask: NSURLSessionTask
@end

@implementation NSURLSessionDownloadTask: NSURLSessionTask
@end

@implementation NSURLSessionUploadTask: NSURLSessionTask
@end

};
