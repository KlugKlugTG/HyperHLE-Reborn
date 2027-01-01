/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIWebView`.

use crate::android_web_view::{self, WebEvent, WebEventKind};
use crate::frameworks::core_animation::ca_layer::CALayerHostObject;
use crate::frameworks::core_graphics::{cg_image, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_error::NSURLErrorDomain;
use crate::frameworks::foundation::ns_string::{self, to_rust_string};
use crate::frameworks::foundation::url_loading::{self, HttpRequest};
use crate::frameworks::foundation::{NSInteger, NSUInteger};
use crate::frameworks::uikit::ui_view::UIViewHostObject;
use crate::image::Image;
use crate::objc::{
    autorelease, id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes,
    release, retain, Class, ClassExports, NSZonePtr,
};
use crate::Environment;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

// UIWebViewNavigationType constants
pub type UIWebViewNavigationType = i32;
pub const UIWebViewNavigationTypeLinkClicked: UIWebViewNavigationType = 0;
pub const UIWebViewNavigationTypeFormSubmitted: UIWebViewNavigationType = 1;
pub const UIWebViewNavigationTypeBackForward: UIWebViewNavigationType = 2;
pub const UIWebViewNavigationTypeReload: UIWebViewNavigationType = 3;
pub const UIWebViewNavigationTypeFormResubmitted: UIWebViewNavigationType = 4;
pub const UIWebViewNavigationTypeOther: UIWebViewNavigationType = 5;

// UIDataDetectorTypes bitmask
pub type UIDataDetectorTypes = NSUInteger;
pub const UIDataDetectorTypePhoneNumber: UIDataDetectorTypes = 1 << 0;
pub const UIDataDetectorTypeLink: UIDataDetectorTypes = 1 << 1;
pub const UIDataDetectorTypeAddress: UIDataDetectorTypes = 1 << 2;
pub const UIDataDetectorTypeCalendarEvent: UIDataDetectorTypes = 1 << 3;
pub const UIDataDetectorTypeNone: UIDataDetectorTypes = 0;
pub const UIDataDetectorTypeAll: UIDataDetectorTypes = u32::MAX as UIDataDetectorTypes;

/// A load that was initiated while the view had no on-screen extent (or
/// the host window wasn't ready), so the native overlay could not be
/// created yet. The load is remembered and retried from `-setFrame:`
/// once the view is laid out. See [retry_pending_load].
#[derive(Clone)]
enum PendingLoad {
    Url(String),
    Post(String, Vec<u8>),
    Data {
        payload: String,
        mime: String,
        base: Option<String>,
    },
}

#[derive(Default)]
struct UIWebViewHostObject {
    superclass: UIViewHostObject,
    /// UIWebViewDelegate — weak reference (no retain per Apple docs)
    delegate: id,
    scales_page_to_fit: bool,
    detects_phone_numbers: bool,
    data_detector_types: UIDataDetectorTypes,
    allows_inline_media_playback: bool,
    media_playback_requires_user_action: bool,
    media_playback_allows_air_play: bool,
    suppress_incremental_rendering: bool,
    keyboard_display_requires_user_action: bool,
    pagination_mode: i32,
    pagination_breaking_mode: i32,
    page_length: f64,
    gap_between_pages: f64,
    /// NSString* — last URL string passed to loadRequest:
    current_url: id,

    loading: bool,
    /// Simple back/forward stack — NSString* items.
    back_stack: Vec<id>,
    forward_stack: Vec<id>,
    /// Host-side native overlay (Android WebView) id. `-2` = no overlay has
    /// been created yet; `>= 0` = live overlay id.
    overlay_id: i32,
    /// Where the overlay is, in window pixels. No size means hidden.
    overlay_bounds: (i32, i32, i32, i32),
    /// What the overlay leaves free for the views in front of the web view.
    overlay_holes: Vec<WindowRect>,
    /// Load deferred until the view has an on-screen extent.
    pending_load: Option<PendingLoad>,
    snapshot: Option<Snapshot>,
    snapshot_timer: bool,
    scroll_view: id,
    document: id,
    /// How many times the deferred load has been retried on a timer so
    /// far (bounded so a view that never gets a frame can't poll forever).
    deferred_polls: u32,
}
impl_HostObject_with_superclass!(UIWebViewHostObject);

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation UIWebView: UIView

// =========================================================================
// MARK: - Allocation
// =========================================================================

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(UIWebViewHostObject {
        superclass: UIViewHostObject::default(),
        delegate: nil,
        scales_page_to_fit: false,
        detects_phone_numbers: true,
        data_detector_types: UIDataDetectorTypePhoneNumber,
        allows_inline_media_playback: false,
        media_playback_requires_user_action: true,
        media_playback_allows_air_play: true,
        suppress_incremental_rendering: false,
        keyboard_display_requires_user_action: true,

        pagination_mode: 0,
        pagination_breaking_mode: 0,
        page_length: 0.0,
        gap_between_pages: 0.0,
        current_url: nil,
        loading: false,
        back_stack: Vec::new(),
        forward_stack: Vec::new(),
        overlay_id: -2,
        overlay_bounds: (0, 0, 0, 0),
        overlay_holes: Vec::new(),
        pending_load: None,
        snapshot: None,
        snapshot_timer: false,
        scroll_view: nil,
        document: nil,
        deferred_polls: 0,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

// =========================================================================
// MARK: - Initializers
// =========================================================================

- (id)init {
    msg_super![env; this init]
}

- (id)initWithFrame:(CGRect)frame {
    msg_super![env; this initWithFrame:frame]
}

- (id)initWithCoder:(id)coder {
    msg_super![env; this initWithCoder:coder]
}

// `UIWebView` conforms to `NSCoding` (unlike `UIView`), so archiving a view
// hierarchy that contains one messages this selector. Its state is the loaded
// page and history, which cannot be restored here, so encoding succeeds
// without writing anything.
- (())encodeWithCoder:(id)_coder {}

// =========================================================================
// MARK: - Dealloc
// =========================================================================

- (())dealloc {
    let host = env.objc.borrow::<UIWebViewHostObject>(this);
    let (current_url, back_stack, forward_stack, overlay_id) = (
        host.current_url,
        host.back_stack.clone(),
        host.forward_stack.clone(),
        host.overlay_id,
    );
    if overlay_id >= 0 {
        env.framework_state.uikit.ui_view.web_overlays.retain(|&view| view != this);
        android_web_view::hide(overlay_id);
    }
    release(env, current_url);
    for url in back_stack    { release(env, url); }
    for url in forward_stack { release(env, url); }
    msg_super![env; this dealloc]
}

// =========================================================================
// MARK: - Delegate
// =========================================================================

- (id)delegate {
    env.objc.borrow::<UIWebViewHostObject>(this).delegate
}

- (())setDelegate:(id)delegate {
    // Weak reference — do NOT retain.
    env.objc.borrow_mut::<UIWebViewHostObject>(this).delegate = delegate;
}

// =========================================================================
// MARK: - Loading
// =========================================================================

- (())loadRequest:(id)request { // NSURLRequest*
    let url: id = if request == nil { nil } else { msg![env; request URL] };
    let url_string: String = if url != nil {
        let url_desc: id = msg![env; url description];
        if url_desc != nil { to_rust_string(env, url_desc).into_owned() } else { String::new() }
    } else {
        String::new()
    };
    log!("UIWebView loadRequest: {}", without_secrets(&url_string));
    if !should_start_load(env, this, request, UIWebViewNavigationTypeOther) {
        return;
    }
    // The page reports its own progress once there is an overlay for it.
    let native = android_web_view::native_webview_available();
    let is_file: bool = url != nil && msg![env; url isFileURL];
    let is_file = is_file || url_string.starts_with('/');

    // Push current URL onto back stack before navigating.
    let old_url = env.objc.borrow::<UIWebViewHostObject>(this).current_url;
    if old_url != nil {
        retain(env, old_url);
        env.objc.borrow_mut::<UIWebViewHostObject>(this).back_stack.push(old_url);
        // Clear forward stack on new navigation.
        let fwd: Vec<id> = std::mem::take(
            &mut env.objc.borrow_mut::<UIWebViewHostObject>(this).forward_stack
        );
        for u in fwd { release(env, u); }
    }
    release(env, old_url);
    let ns_url = ns_string::from_rust_string(env, url_string.clone());
    {
        let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
        host.snapshot = None;
        host.current_url = ns_url;
        host.loading = true;
    }
    if !native || is_file {
        fire_did_start_load(env, this);
    }

    // File requests refer to the guest filesystem, including zipped apps.
    // Never give a guest file path to the host browser.
    if is_file {
        let path: id = msg![env; url path];
        if path != nil {
            let path = to_rust_string(env, path);
            let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            if matches!(extension.as_str(), "html" | "htm" | "xhtml") {
                if let Ok(bytes) = env.fs.read(crate::fs::GuestPath::new(&path)) {
                    load_content(env, this, decode_html(&bytes), "text/html", None);
                    return;
                }
            }
        }
        log!("UIWebView: could not read guest document {}", url_string);
        finish_load(env, this);
        return;
    }

    if native {
        let load = match request_body(env, request) {
            Some(body) => PendingLoad::Post(url_string, body),
            None => PendingLoad::Url(url_string),
        };
        load_in_overlay(env, this, load);
        return;
    }
    log!("UIWebView: native WebView bridge not available; using fallback rendering");

    // A network snapshot can take seconds. Keep the guest run loop free
    // until the result can be installed on the view's layer.
    let frame: CGRect = msg![env; this frame];
    if !cfg!(target_os = "android")
        && (url_string.starts_with("http://") || url_string.starts_with("https://"))
    {
        let width = frame.size.width.max(1.0) as u32;
        let height = frame.size.height.max(1.0) as u32;
        let network_access = env.options.network_access;
        let task = move || {
            // A browser also draws a page about an error, so find out here
            // whether the server can be reached.
            let request = HttpRequest::get(url_string.clone());
            if let Err(error) = url_loading::send(Ok(request), network_access) {
                log!("UIWebView: page not loaded: {}", error.description);
                return Err(error.code);
            }
            Ok(snapshot_url_with_chromium(&url_string, width, height))
        };
        if let Some(snapshot) = Snapshot::start(task) {
            env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = Some(snapshot);
            schedule_snapshot_poll(env, this);
            return;
        }
    } else {
        render_url_to_layer(env, this, &url_string, frame);
    }
    finish_load(env, this);
}

- (())loadHTMLString:(id)html     // NSString*
            baseURL:(id)base_url {  // NSURL*
    let html_str = if html != nil {
        to_rust_string(env, html).into_owned()
    } else { String::new() };
    log_dbg!("UIWebView loadHTMLString: ({} chars)", html_str.len());
    if let Some(base) = should_load_content(env, this, base_url) {
        load_content(env, this, html_str, "text/html", base);
    }
}

- (())loadData:(id)data            // NSData*
      MIMEType:(id)mime            // NSString*
      textEncodingName:(id)_enc    // NSString*
       baseURL:(id)base_url {      // NSURL*
    let mime_str = if mime != nil { to_rust_string(env, mime).into_owned() } else { "(null)".into() };
    log_dbg!("UIWebView loadData:MIMEType:{}", mime_str);

    // Read the payload out of the guest NSData.
    let payload = String::from_utf8_lossy(&data_bytes(env, data)).into_owned();
    if let Some(base) = should_load_content(env, this, base_url) {
        load_content(env, this, payload, &mime_str, base);
    }
}

// =========================================================================
// MARK: - Subview management
// =========================================================================

- (())insertSubview:(id)view aboveSubview:(id)sibling {
    if view == nil { return; }

    // If sibling is nil or not in our view hierarchy, just add at the top.
    if sibling == nil {
        let _: () = msg![env; this addSubview:view];
        return;
    }

    // Delegate to UIView's insertSubview:aboveSubview: on our own view.
    let self_view: id = msg![env; this view];
    if self_view != nil {
        let _: () = msg![env; self_view insertSubview:view aboveSubview:sibling];
    } else {
        // Fallback — just add it.
        let _: () = msg![env; this addSubview:view];
    }
}

- (())reload {
    log_dbg!("UIWebView reload");
    let current = env.objc.borrow::<UIWebViewHostObject>(this).current_url;
    if current == nil { return; }
    retain(env, current);

    // Вынесено в отдельную переменную для предотвращения ошибки E0283
    let url: id = msg_class![env; NSURL URLWithString:current];
    let ns_req: id = msg_class![env; NSURLRequest requestWithURL:url];

    let _: () = msg![env; this loadRequest:ns_req];
    release(env, current);
}

- (())stopLoading {
    log_dbg!("UIWebView stopLoading");
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 {
        android_web_view::stop_loading(overlay_id);
    }
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    host.snapshot = None;
    host.pending_load = None;
    if std::mem::take(&mut host.loading) {
        fire_did_fail_load(env, this, NSURLErrorDomain, NSURLErrorCancelled);
    }
}

- (bool)isLoading {
    env.objc.borrow::<UIWebViewHostObject>(this).loading
}

// =========================================================================
// MARK: - Navigation
// =========================================================================

- (bool)canGoBack {
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 {
        return android_web_view::can_go_back(overlay_id);
    }
    !env.objc.borrow::<UIWebViewHostObject>(this).back_stack.is_empty()
}

- (bool)canGoForward {
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 {
        return android_web_view::can_go_forward(overlay_id);
    }
    !env.objc.borrow::<UIWebViewHostObject>(this).forward_stack.is_empty()
}

- (())goBack {
    // The page keeps its own history, and tells which one it went to.
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 {
        android_web_view::go_back(overlay_id);
        return;
    }
    let back_url = {
        let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
        host.back_stack.pop()
    };
    let Some(back_url) = back_url else { return; };

    // Push current to forward stack.
    let current = env.objc.borrow::<UIWebViewHostObject>(this).current_url;
    if current != nil {
        retain(env, current);
        env.objc.borrow_mut::<UIWebViewHostObject>(this).forward_stack.push(current);
    }
    release(env, current);

    if android_web_view::native_webview_available() {
        let url_str = to_rust_string(env, back_url).into_owned();
        overlay_load(env, this, &PendingLoad::Url(url_str));
    }
    env.objc.borrow_mut::<UIWebViewHostObject>(this).current_url = back_url;
    env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = None;
    env.objc.borrow_mut::<UIWebViewHostObject>(this).loading = false;
    finish_load(env, this);
}

- (())goForward {
    // The page keeps its own history, and tells which one it went to.
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 {
        android_web_view::go_forward(overlay_id);
        return;
    }
    let fwd_url = {
        let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
        host.forward_stack.pop()
    };
    let Some(fwd_url) = fwd_url else { return; };

    let current = env.objc.borrow::<UIWebViewHostObject>(this).current_url;
    if current != nil {
        retain(env, current);
        env.objc.borrow_mut::<UIWebViewHostObject>(this).back_stack.push(current);
    }
    release(env, current);

    if android_web_view::native_webview_available() {
        let url_str = to_rust_string(env, fwd_url).into_owned();
        overlay_load(env, this, &PendingLoad::Url(url_str));
    }
    env.objc.borrow_mut::<UIWebViewHostObject>(this).current_url = fwd_url;
    env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = None;
    env.objc.borrow_mut::<UIWebViewHostObject>(this).loading = false;
    finish_load(env, this);
}

// =========================================================================
// MARK: - JavaScript
// =========================================================================

- (id)stringByEvaluatingJavaScriptFromString:(id)script { // NSString* -> NSString*
    let script_str = if script != nil {
        to_rust_string(env, script).into_owned()
    } else { String::new() };
    log_dbg!("UIWebView stringByEvaluatingJavaScriptFromString: {:?}", script_str);

    // Real path: evaluate in the native Android WebView and return its
    // result. Android returns the value JSON-encoded; unwrap plain strings
    // and nulls so guests see something close to UIWebView's conversion.
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 {
        if let Some(result) = android_web_view::eval_js(overlay_id, &script_str) {
            let unwrapped = unwrap_js_result(&result);
            let s = ns_string::from_rust_string(env, unwrapped);
            return autorelease(env, s);
        }
    }
    // Libraries ask an empty web view for this, to use it in own requests.
    if script_str.trim().trim_end_matches(';') == "navigator.userAgent" {
        let user_agent = ns_string::from_rust_string(env, user_agent(env));
        return autorelease(env, user_agent);
    }
    // Return empty NSString rather than nil — some apps check the return value.
    let empty = ns_string::from_rust_string(env, String::new());
    autorelease(env, empty)
}

// =========================================================================
// MARK: - Request / URL accessors
// =========================================================================

- (id)request { // NSURLRequest*
    let url = env.objc.borrow::<UIWebViewHostObject>(this).current_url;
    if url == nil {
        return nil;
    }
    let ns_url: id = msg_class![env; NSURL URLWithString:url];
    if ns_url == nil {
        return nil;
    }
    msg_class![env; NSURLRequest requestWithURL:ns_url]
}

// Returns the URL of the currently loaded page as an NSString*.
- (id)_currentURLString { // NSString* (private helper)
    env.objc.borrow::<UIWebViewHostObject>(this).current_url
}

// =========================================================================
// MARK: - Properties
// =========================================================================

- (bool)scalesPageToFit {
    env.objc.borrow::<UIWebViewHostObject>(this).scales_page_to_fit
}
- (())setScalesPageToFit:(bool)scales {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).scales_page_to_fit = scales;
}

- (bool)detectsPhoneNumbers {
    env.objc.borrow::<UIWebViewHostObject>(this).detects_phone_numbers
}
- (())setDetectsPhoneNumbers:(bool)value {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).detects_phone_numbers = value;
}

- (UIDataDetectorTypes)dataDetectorTypes {
    env.objc.borrow::<UIWebViewHostObject>(this).data_detector_types
}
- (())setDataDetectorTypes:(UIDataDetectorTypes)types {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).data_detector_types = types;
}

- (bool)allowsInlineMediaPlayback {
    env.objc.borrow::<UIWebViewHostObject>(this).allows_inline_media_playback
}
- (())setAllowsInlineMediaPlayback:(bool)value {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).allows_inline_media_playback = value;
}

- (bool)mediaPlaybackRequiresUserAction {
    env.objc.borrow::<UIWebViewHostObject>(this).media_playback_requires_user_action
}
- (())setMediaPlaybackRequiresUserAction:(bool)value {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).media_playback_requires_user_action = value;
}

- (bool)mediaPlaybackAllowsAirPlay {
    env.objc.borrow::<UIWebViewHostObject>(this).media_playback_allows_air_play
}
- (())setMediaPlaybackAllowsAirPlay:(bool)value {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).media_playback_allows_air_play = value;
}

- (bool)suppressesIncrementalRendering {
    env.objc.borrow::<UIWebViewHostObject>(this).suppress_incremental_rendering
}
- (())setSuppressesIncrementalRendering:(bool)value {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).suppress_incremental_rendering = value;
}

- (bool)keyboardDisplayRequiresUserAction {
    env.objc.borrow::<UIWebViewHostObject>(this).keyboard_display_requires_user_action
}
- (())setKeyboardDisplayRequiresUserAction:(bool)value {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).keyboard_display_requires_user_action = value;
}

// Pagination (iOS 7+)
- (i32)paginationMode { // UIWebPaginationMode
    env.objc.borrow::<UIWebViewHostObject>(this).pagination_mode
}
- (())setPaginationMode:(i32)mode {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).pagination_mode = mode;
}

- (i32)paginationBreakingMode { // UIWebPaginationBreakingMode
    env.objc.borrow::<UIWebViewHostObject>(this).pagination_breaking_mode
}
- (())setPaginationBreakingMode:(i32)mode {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).pagination_breaking_mode = mode;
}

- (f64)pageLength {
    env.objc.borrow::<UIWebViewHostObject>(this).page_length
}
- (())setPageLength:(f64)length {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).page_length = length;
}

- (f64)gapBetweenPages {
    env.objc.borrow::<UIWebViewHostObject>(this).gap_between_pages
}
- (())setGapBetweenPages:(f64)gap {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).gap_between_pages = gap;
}

- (u32)pageCount { // NSUInteger
    // No real rendering — always 0.
    0u32
}

// =========================================================================
// MARK: - Layout
// =========================================================================

- (())setFrame:(CGRect)frame {
    // `() = ` pins the void return type (house style for non-tail super
    // calls, e.g. UITableView's own -setFrame: override).
    () = msg_super![env; this setFrame:frame];
    // A load may have been deferred because the view had no on-screen
    // extent when the app initiated it (apps commonly load the request
    // before the view is laid out). Now that the view has a size, take
    // the deferred load.
    retry_pending_load(env, this);
}

- (())layoutSubviews {
    () = msg_super![env; this layoutSubviews];
    let scroll = env.objc.borrow::<UIWebViewHostObject>(this).scroll_view;
    if scroll != nil {
        let bounds: CGRect = msg![env; this bounds];
        () = msg![env; scroll setFrame:bounds];
    }
}

// https://developer.apple.com/documentation/uikit/uiwebview/scrollview
- (id)scrollView {
    let scroll = env.objc.borrow::<UIWebViewHostObject>(this).scroll_view;
    if scroll != nil { return scroll; }
    let bounds: CGRect = msg![env; this bounds];
    let scroll: id = msg_class![env; UIScrollView alloc];
    let scroll: id = msg![env; scroll initWithFrame:bounds];
    () = msg![env; scroll setClipsToBounds:true];
    () = msg![env; this addSubview:scroll];
    env.objc.borrow_mut::<UIWebViewHostObject>(this).scroll_view = scroll;
    release(env, scroll);
    scroll
}

// =========================================================================
// MARK: - Native-overlay & async-load internals
// =========================================================================

// Only the current navigation can install pixels or notify the delegate.
- (())touchhlePollWebSnapshot:(id)_timer {
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    host.snapshot_timer = false;
    if let Some(snapshot) = host.snapshot.as_ref() {
        if let Some(result) = snapshot.poll() {
            host.snapshot = None;
            match result {
                Ok(png) => {
                    if let Some(png) = png {
                        install_snapshot(env, this, &png);
                    }
                    finish_load(env, this);
                }
                Err(code) => {
                    host.loading = false;
                    fire_did_fail_load(env, this, NSURLErrorDomain, code);
                }
            }
        } else {
            schedule_snapshot_poll(env, this);
        }
    }
    release(env, this);
}

// Called by an NSTimer while a load is deferred, which retains `this`.
//
// A deferred load normally retries from -setFrame:, but a view that was
// sized via initWithFrame: and never re-laid-out never receives -setFrame:
// again, so keep retrying until the overlay can be shown (or we give up).
- (())touchhleRetryDeferredLoad:(id)_timer {
    if env.objc.borrow::<UIWebViewHostObject>(this).pending_load.is_some() {
        retry_pending_load(env, this);
        if env.objc.borrow::<UIWebViewHostObject>(this).pending_load.is_some() {
            let frame: CGRect = msg![env; this frame];
            // CGRect is #[repr(packed)]: taking a reference to a field is
            // unaligned (E0793), so copy the values out for the log.
            let frame_w = frame.size.width;
            let frame_h = frame.size.height;
            let host_obj = env.objc.borrow_mut::<UIWebViewHostObject>(this);
            host_obj.deferred_polls += 1;
            if host_obj.deferred_polls == 1 {
                // Make the poll visible in the log: without this line a
                // healthy poll cycle is indistinguishable from a dead one
                // while the view still has no frame.
                log!(
                    "UIWebView: deferred load still waiting (frame {}x{}); polling on a timer",
                    frame_w,
                    frame_h
                );
            }
            if host_obj.deferred_polls < 100 {
                schedule_deferred_poll(env, this);
            } else {
                log!(
                    "UIWebView: giving up on deferred load (view never got a frame)"
                );
                host_obj.pending_load = None;
                finish_load(env, this);
            }
        }
    }
    release(env, this);
}



// =========================================================================
// MARK: - Description
// =========================================================================

- (id)description {
    let (loading, current_url) = {
        let h = env.objc.borrow::<UIWebViewHostObject>(this);
        (h.loading, h.current_url)
    };
    let url_str = if current_url != nil {
        to_rust_string(env, current_url).into_owned()
    } else { "(nil)".into() };
    let s = format!(
        "<UIWebView: {:?}; loading={}; url={}>",
        this, loading, url_str
    );
    let cstr = env.mem.alloc_and_write_cstr(s.as_bytes());
    msg_class![env; NSString stringWithUTF8String:cstr]
}

@end

};

// =========================================================================
// MARK: - Chromium/CDP bridge: render a URL into the view's layer.contents
// =========================================================================
//
// touchHLE has no HTML rendering engine. As an opportunistic fallback (see
// PR description) we shell out to the host's headless Chromium to rasterise
// the target URL into a PNG, then install that PNG as the CALayer contents
// for the UIWebView. This gives apps like Google Mobile a visible web page
// instead of a blank rectangle, at the cost of interactivity.

// Legacy pages often declare their encoding in a Content-Type meta tag.
// Preserve a BOM when passing converted text to a browser so the original
// declaration cannot reinterpret the UTF-8 bytes.
fn decode_html(bytes: &[u8]) -> String {
    use encoding_rs::{Encoding, UTF_8};
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_ascii_lowercase();
    let encoding = Encoding::for_bom(bytes)
        .map(|(encoding, _)| encoding)
        .or_else(|| {
            let (_, value) = prefix.split_once("charset")?;
            let value = value.trim_start().strip_prefix('=')?.trim_start();
            let label = value
                .trim_start_matches(['"', '\''])
                .split(['"', '\'', ' ', ';', '>', '/'])
                .next()?;
            Encoding::for_label(label.as_bytes())
        })
        .unwrap_or(UTF_8);
    let (text, _, _) = encoding.decode(bytes);
    format!("\u{feff}{text}")
}

#[test]
fn page_leaves_views_in_front_free() {
    let page = (45, 100, 450, 780);
    // A close button over the corner.
    let hole = overlay_hole(page, (20, 80, 50, 50), false);
    assert_eq!(hole, Some((45, 100, 25, 30)));
    // Beside the page.
    assert_eq!(overlay_hole(page, (0, 0, 45, 45), true), None);
    // A frame around the page, and a view that hides it.
    assert_eq!(overlay_hole(page, (0, 0, 540, 960), false), None);
    assert_eq!(overlay_hole(page, (0, 0, 540, 960), true), Some(page));
}

#[test]
fn local_html_respects_legacy_charset_and_bom() {
    let page = b"<meta charset='euc-kr'>\xb0\xa1";
    assert_eq!(decode_html(page), "\u{feff}<meta charset='euc-kr'>가");
    assert_eq!(decode_html(b"\xff\xfeA\0"), "\u{feff}A");
}

/// Counter used for unique temp filenames.
static SNAP_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Find a headless-capable Chromium binary on the host. Returns `None` when
/// no suitable browser is available — in that case we leave the layer blank.
fn find_chromium_binary() -> Option<PathBuf> {
    // Allow env var override for advanced users / CI.
    if let Ok(path) = std::env::var("TOUCHHLE_CHROMIUM") {
        let p = PathBuf::from(path);
        if p.exists() {
            return Some(p);
        }
    }
    let candidates = [
        "/opt/.devin/chrome/chrome/linux-137.0.7118.2/chrome-linux64/chrome",
        "/opt/.devin/playwright_browsers/chromium-1097/chrome-linux/chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
        "/usr/bin/google-chrome-stable",
    ];
    for c in candidates {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Shell out to headless Chromium to snapshot `url` at `width x height` and
/// return the resulting PNG bytes. Returns `None` on any failure; callers
/// are expected to treat that as "leave the layer blank".
fn snapshot_url_with_chromium(url: &str, width: u32, height: u32) -> Option<Vec<u8>> {
    let Some(chrome) = find_chromium_binary() else {
        log!("UIWebView bridge: no Chromium binary found; leaving layer blank");
        return None;
    };
    let idx = SNAP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = std::env::temp_dir().join(format!("touchhle_uiwebview_{}.png", idx));
    // Chromium refuses to run as root unless given --no-sandbox.
    let status = Command::new(&chrome)
        .arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--hide-scrollbars")
        .args(
            url.starts_with("file://")
                .then_some("--default-background-color=00000000"),
        )
        .arg("--no-sandbox")
        .arg("--disable-dev-shm-usage")
        .arg(format!("--window-size={},{}", width, height))
        .arg(format!("--screenshot={}", tmp.display()))
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            log!("UIWebView bridge: chromium exited with {}", s);
        }
        Err(e) => {
            log!("UIWebView bridge: failed to spawn chromium: {}", e);
            return None;
        }
    }
    let bytes = std::fs::read(&tmp).ok();
    let _ = std::fs::remove_file(&tmp);
    bytes
}

/// Snapshot `url` and install the decoded PNG as the UIWebView's
/// `layer.contents` so the user sees the rendered web page.
fn render_url_to_layer(env: &mut Environment, this: id, url: &str, frame: CGRect) {
    if cfg!(target_os = "android") {
        // There is no desktop Chromium to shell out to on a phone: the
        // native WebView overlay is the only real rendering path there.
        // (When the overlay is merely deferred we never get here either.)
        return;
    }
    if url.is_empty()
        || !(url.starts_with("http://")
            || url.starts_with("https://")
            || url.starts_with("file://"))
    {
        return;
    }
    let width = (frame.size.width.max(1.0) as u32).max(1);
    let height = (frame.size.height.max(1.0) as u32).max(1);
    // Local HTML (including app-generated reports) often extends well
    // beyond the viewport. Bound the capture by both height and pixel count.
    let height = if url.starts_with("file://") {
        height.max(4096.min(4_194_304 / width))
    } else {
        height
    };
    let Some(png) = snapshot_url_with_chromium(url, width, height) else {
        return;
    };
    install_snapshot(env, this, &png);
}

// Trim a uniform trailing canvas without cutting into the viewport.
fn document_height(image: &Image, minimum: u32) -> u32 {
    let (width, height) = image.dimensions();
    if height <= minimum || width == 0 {
        return height;
    }
    let stride = width as usize * 4;
    let pixels = image.pixels();
    let last = &pixels[pixels.len() - stride..];
    let trailing = pixels
        .rchunks_exact(stride)
        .take_while(|row| *row == last)
        .count();
    (height - trailing as u32)
        .saturating_add(8)
        .max(minimum)
        .min(height)
}

fn install_snapshot(env: &mut Environment, this: id, png: &[u8]) {
    let Ok(image) = Image::from_bytes(png) else {
        log!("UIWebView bridge: could not decode PNG snapshot");
        return;
    };
    let scroll: id = msg![env; this scrollView];
    let bounds: CGRect = msg![env; scroll bounds];
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 {
        return;
    }
    let width = bounds.size.width.max(1.0);
    let scale = width / w as f32;
    let minimum = (bounds.size.height / scale).ceil() as u32;
    let height = document_height(&image, minimum);
    let image = if height < h {
        let pixels = image.pixels()[..(height * w * 4) as usize].to_vec();
        Image::from_pixels(w, height, pixels)
    } else {
        image
    };
    let size = CGSize {
        width,
        height: height as f32 * scale,
    };
    let frame = CGRect {
        origin: CGPoint::default(),
        size,
    };
    let mut document = env.objc.borrow::<UIWebViewHostObject>(this).document;
    if document == nil {
        document = msg_class![env; UIView new];
        () = msg![env; document setUserInteractionEnabled:false];
        () = msg![env; scroll addSubview:document];
        env.objc.borrow_mut::<UIWebViewHostObject>(this).document = document;
        release(env, document);
    }
    () = msg![env; document setFrame:frame];
    () = msg![env; scroll setContentSize:size];
    () = msg![env; scroll setContentOffset:(CGPoint::default())];
    let cg_image = cg_image::from_image(env, image);
    let layer: id = msg![env; document layer];
    () = msg![env; layer setContents:cg_image];
    cg_image::CGImageRelease(env, cg_image);
}

// =========================================================================
// MARK: - Native overlay plumbing
// =========================================================================

// Native overlays are outside the CALayer tree. Keep the loaded page alive
// while its view or an ancestor is hidden or detached from the window.
// https://developer.apple.com/documentation/uikit/uiview/ishidden
pub(super) fn sync_overlays(env: &mut Environment) {
    let views = env.framework_state.uikit.ui_view.web_overlays.clone();
    for &view in &views {
        retain(env, view);
    }
    for view in views {
        overlay_show_or_update(env, view);
        update_overlay_holes(env, view);
        release(env, view);
    }
}

fn overlay_visible(env: &mut Environment, mut view: id) -> bool {
    let window: id = msg![env; view window];
    if window == nil {
        return false;
    }
    while view != nil {
        let layer = env.objc.borrow::<UIViewHostObject>(view).layer;
        let hidden: bool = msg![env; layer isHidden];
        if hidden {
            return false;
        }
        view = env.objc.borrow::<UIViewHostObject>(view).superview;
    }
    true
}

/// Map the webview's guest frame to host window pixels and create/position
/// the native overlay. Returns the overlay id, or `None` if the view has no
/// on-screen extent (or native overlays are unavailable).
fn overlay_show_or_update(env: &mut Environment, this: id) -> Option<i32> {
    if !android_web_view::native_webview_available() {
        return None;
    }
    let current = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    let visible = overlay_visible(env, this);
    if current >= 0 && !visible {
        set_overlay_bounds(env, this, (0, 0, 0, 0));
        return Some(current);
    }
    let bounds: CGRect = msg![env; this bounds];
    let frame: CGRect = msg![env; this convertRect:bounds toView:nil];
    let (mut x, mut y, mut w, mut h) = env.window().guest_frame_to_window_px(frame);
    if w <= 0 || h <= 0 {
        // The view itself has no extent yet. Apps commonly add the web
        // view to a container and let autoresizing size it — which never
        // happens here, as touchHLE has no automatic layout pass. If we
        // already have a superview with a usable frame, borrow its
        // geometry instead of staying blank.
        let superview: id = msg![env; this superview];
        if superview != nil {
            let super_frame: CGRect = msg![env; superview frame];
            let (sx, sy, sw, sh) = env.window().guest_frame_to_window_px(super_frame);
            if sw > 0 && sh > 0 {
                log!("UIWebView overlay: view has no extent yet; using superview frame");
                x = sx;
                y = sy;
                w = sw;
                h = sh;
            }
        }
    }
    if w <= 0 || h <= 0 {
        log!("UIWebView overlay skipped: view has no on-screen extent yet");
        return None;
    }
    if current == -2 {
        // First show: create an empty overlay; the caller immediately
        // navigates or loads data into it.
        // Android's engine is up to date, and sites such as Facebook refuse
        // the version of iOS that the games see.
        let ipad = env.device_family().is_ipad();
        android_web_view::set_user_agent(&user_agent_for((18, 6, 0), ipad));
        let oid = android_web_view::show("", x, y, w, h);
        if oid < 0 {
            log!("UIWebView: Android didn't create a WebView");
            return None;
        }
        let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
        host.overlay_id = oid;
        host.overlay_bounds = (x, y, w, h);
        env.framework_state.uikit.ui_view.web_overlays.push(this);
        if !visible {
            set_overlay_bounds(env, this, (0, 0, 0, 0));
        }
        Some(oid)
    } else if current >= 0 {
        set_overlay_bounds(env, this, (x, y, w, h));
        Some(current)
    } else {
        None
    }
}

/// Left, top, width and height in pixels of the host's window.
type WindowRect = (i32, i32, i32, i32);

/// The part of a page that a view in front of it needs. An image with clear
/// parts, such as a frame, would hide most of the page, so those only count
/// if they are small, like a button.
fn overlay_hole(page: WindowRect, view: WindowRect, covers: bool) -> Option<WindowRect> {
    let left = page.0.max(view.0);
    let top = page.1.max(view.1);
    let width = (page.0 + page.2).min(view.0 + view.2) - left;
    let height = (page.1 + page.3).min(view.1 + view.3) - top;
    if width <= 0 || height <= 0 {
        return None;
    }
    let area = i64::from(width) * i64::from(height);
    let page_area = i64::from(page.2) * i64::from(page.3);
    (covers || area * 2 <= page_area).then_some((left, top, width, height))
}

/// Find what `view` and its subviews show in front of a page.
fn collect_overlay_holes(
    env: &mut Environment,
    view: id,
    page: WindowRect,
    holes: &mut Vec<WindowRect>,
) {
    let layer = env.objc.borrow::<UIViewHostObject>(view).layer;
    let hidden: bool = msg![env; layer isHidden];
    let opacity: f32 = msg![env; layer opacity];
    if hidden || opacity <= 0.01 {
        return;
    }
    let before = holes.len();
    for subview in env.objc.borrow::<UIViewHostObject>(view).subviews.clone() {
        collect_overlay_holes(env, subview, page, holes);
    }
    let coverage = env.objc.borrow::<CALayerHostObject>(layer).coverage();
    // All of a button can be tapped, not only its image.
    let control_class = env.objc.get_known_class("UIControl", &mut env.mem);
    let is_control: bool = msg![env; view isKindOfClass:control_class];
    if coverage.is_none() && !(is_control && holes.len() > before) {
        return;
    }
    let bounds: CGRect = msg![env; view bounds];
    let frame: CGRect = msg![env; view convertRect:bounds toView:nil];
    let rect = env.window().guest_frame_to_window_px(frame);
    if let Some(hole) = overlay_hole(page, rect, coverage == Some(true)) {
        holes.truncate(before);
        holes.push(hole);
    }
}

/// An overlay is in front of everything that the app draws. Leave the places
/// free where views are in front of the web view, for example the button that
/// closes it, so that they can be seen and tapped.
/// <https://developer.apple.com/documentation/uikit/uiview/subviews>
fn update_overlay_holes(env: &mut Environment, this: id) {
    let host = env.objc.borrow::<UIWebViewHostObject>(this);
    let (overlay, page) = (host.overlay_id, host.overlay_bounds);
    if overlay < 0 || page.2 <= 0 || page.3 <= 0 {
        return;
    }
    let mut holes = Vec::new();
    let mut view = this;
    loop {
        let superview = env.objc.borrow::<UIViewHostObject>(view).superview;
        if superview == nil {
            break;
        }
        let siblings = &env.objc.borrow::<UIViewHostObject>(superview).subviews;
        let in_front = siblings.iter().rposition(|&other| other == view);
        let in_front = in_front.map_or(Vec::new(), |index| siblings[index + 1..].to_vec());
        for other in in_front {
            collect_overlay_holes(env, other, page, &mut holes);
        }
        view = superview;
    }
    // Windows are in the order from back to front.
    let windows = &env.framework_state.uikit.ui_view.ui_window.windows;
    let in_front = windows.iter().rposition(|&other| other == view);
    let in_front = in_front.map_or(Vec::new(), |index| windows[index + 1..].to_vec());
    for window in in_front {
        collect_overlay_holes(env, window, page, &mut holes);
    }
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    if host.overlay_holes != holes {
        android_web_view::set_holes(overlay, &holes);
        host.overlay_holes = holes;
    }
}

/// This is checked for every frame, but overlays rarely move.
fn set_overlay_bounds(env: &mut Environment, this: id, bounds: (i32, i32, i32, i32)) {
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    if std::mem::replace(&mut host.overlay_bounds, bounds) != bounds {
        let (x, y, w, h) = bounds;
        android_web_view::set_bounds(host.overlay_id, x, y, w, h);
    }
}

/// Carry out a load that was deferred because the view had no on-screen
/// extent when the app initiated it. Called from `-setFrame:`; keeps the
/// load deferred if the view still can't be shown.
fn retry_pending_load(env: &mut Environment, this: id) {
    if env
        .objc
        .borrow::<UIWebViewHostObject>(this)
        .pending_load
        .is_none()
    {
        return;
    }
    if !android_web_view::native_webview_available() {
        return;
    }
    let frame: CGRect = msg![env; this frame];
    if frame.size.width <= 0.0 || frame.size.height <= 0.0 {
        // The view itself has no size yet. The overlay can still be shown
        // from the superview's geometry (see overlay_show_or_update), so
        // only keep waiting when there is no usable superview either.
        let superview: id = msg![env; this superview];
        if superview == nil {
            return;
        }
        let super_frame: CGRect = msg![env; superview frame];
        if super_frame.size.width <= 0.0 || super_frame.size.height <= 0.0 {
            return;
        }
    }
    let pending = env
        .objc
        .borrow_mut::<UIWebViewHostObject>(this)
        .pending_load
        .take()
        .unwrap();
    log!("UIWebView: retrying deferred load now that the view is laid out");
    if !overlay_load(env, this, &pending) {
        // The overlay still couldn't be shown (e.g. the host window
        // viewport isn't ready); keep the load deferred.
        env.objc
            .borrow_mut::<UIWebViewHostObject>(this)
            .pending_load = Some(pending);
    }
}

/// One-line description of a deferred webview's geometry: its own frame
/// and, if it has one, its superview's frame. Included in the deferral log
/// so that a single line shows whether the superview fallback (see
/// `overlay_show_or_update`) will be able to size the overlay — and so the
/// line itself identifies builds that carry this diagnostic.
fn deferred_load_context(env: &mut Environment, this: id) -> String {
    let frame: CGRect = msg![env; this frame];
    // CGRect is #[repr(packed)]: references to its fields in format args
    // would be unaligned (E0793), so copy the values out first.
    let frame_w = frame.size.width;
    let frame_h = frame.size.height;
    let superview: id = msg![env; this superview];
    if superview == nil {
        return format!("frame {}x{}, no superview yet", frame_w, frame_h);
    }
    let super_frame: CGRect = msg![env; superview frame];
    let super_w = super_frame.size.width;
    let super_h = super_frame.size.height;
    format!(
        "frame {}x{}, superview {:?} {}x{}",
        frame_w, frame_h, superview, super_w, super_h
    )
}

/// Retry deferred loads for every UIWebView in `root`'s view subtree.
/// Called when a freshly built hierarchy has just been attached to a window
/// (see `-[UIViewController presentModalViewController:animated:]`): at that
/// point the containers the app created its webviews in finally exist, so a
/// load deferred because the webview had no extent can often proceed right
/// away — synchronously, without depending on the NSTimer poll.
pub(crate) fn retry_pending_loads_in_subtree(env: &mut Environment, root: id) {
    if root == nil {
        return;
    }
    let uiwebview_class: Class = msg_class![env; UIWebView class];
    let is_webview: bool = msg![env; root isKindOfClass:uiwebview_class];
    if is_webview
        && env
            .objc
            .borrow::<UIWebViewHostObject>(root)
            .pending_load
            .is_some()
    {
        log!(
            "UIWebView: view hierarchy is in place; retrying deferred load of {:?}",
            root
        );
        retry_pending_load(env, root);
    }
    let subviews: id = msg![env; root subviews];
    if subviews != nil {
        let count: NSUInteger = msg![env; subviews count];
        let mut i: NSUInteger = 0;
        while i < count {
            let child: id = msg![env; subviews objectAtIndex:i];
            retry_pending_loads_in_subtree(env, child);
            i += 1;
        }
    }
}

/// Fire `webViewDidFinishLoad:` on the delegate (if it responds).
fn fire_did_finish_load(env: &mut Environment, this: id) {
    let delegate = env.objc.borrow::<UIWebViewHostObject>(this).delegate;
    if delegate != nil {
        let sel = env
            .objc
            .register_host_selector("webViewDidFinishLoad:".to_string(), &mut env.mem);
        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            let _: () = msg![env; delegate webViewDidFinishLoad:this];
        }
    }
}

/// Fire `webViewDidStartLoad:` on the delegate (if it responds).
fn fire_did_start_load(env: &mut Environment, this: id) {
    let delegate = env.objc.borrow::<UIWebViewHostObject>(this).delegate;
    if delegate != nil {
        let sel = env
            .objc
            .register_host_selector("webViewDidStartLoad:".to_string(), &mut env.mem);
        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            let _: () = msg![env; delegate webViewDidStartLoad:this];
        }
    }
}

/// Try a deferred load again soon. The timer retains `this`, which is released
/// in `touchhleRetryDeferredLoad:`.
fn schedule_deferred_poll(env: &mut Environment, this: id) {
    retain(env, this);
    let sel = env
        .objc
        .register_host_selector("touchhleRetryDeferredLoad:".to_string(), &mut env.mem);
    let _timer: id = msg_class![env;
        NSTimer scheduledTimerWithTimeInterval:0.6
        target:this
        selector:sel
        userInfo:nil
        repeats:false
    ];
}

/// Show (or update) the native overlay and load something into it. Returns
/// `false` if the overlay can't be shown yet.
fn overlay_load(env: &mut Environment, this: id, load: &PendingLoad) -> bool {
    let Some(overlay) = overlay_show_or_update(env, this) else {
        return false;
    };
    match load {
        PendingLoad::Url(url) if url.is_empty() => {
            let blank = "<html><body></body></html>";
            android_web_view::load_data(overlay, blank, "text/html", None);
        }
        PendingLoad::Url(url) => android_web_view::navigate(overlay, url),
        PendingLoad::Post(url, body) => android_web_view::post(overlay, url, body),
        PendingLoad::Data {
            payload,
            mime,
            base,
        } => android_web_view::load_data(overlay, payload, mime, base.as_deref()),
    }
    true
}

/// Load into the overlay, now or once the view has an on-screen extent.
fn load_in_overlay(env: &mut Environment, this: id, load: PendingLoad) {
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    host.loading = true;
    host.pending_load = None;
    if overlay_load(env, this, &load) {
        return;
    }
    log!(
        "UIWebView: deferring load until the view is laid out ({})",
        deferred_load_context(env, this)
    );
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    host.pending_load = Some(load);
    host.deferred_polls = 0;
    schedule_deferred_poll(env, this);
}

/// Load a document that the app has, instead of an address.
fn load_content(
    env: &mut Environment,
    this: id,
    payload: String,
    mime: &str,
    base: Option<String>,
) {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = None;
    if android_web_view::native_webview_available() {
        let mime = mime.to_string();
        let load = PendingLoad::Data {
            payload,
            mime,
            base,
        };
        load_in_overlay(env, this, load);
        return;
    }
    log!("UIWebView: native WebView bridge not available; using fallback rendering");

    // Desktop fallback: only HTML can be rendered, from a temporary file.
    if mime.starts_with("text/html") && !payload.is_empty() {
        let idx = SNAP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!("touchhle_uiwebview_{}.html", idx));
        if std::fs::write(&tmp, payload.as_bytes()).is_ok() {
            let url = format!("file://{}", tmp.display());
            let frame: CGRect = msg![env; this frame];
            render_url_to_layer(env, this, &url, frame);
            let _ = std::fs::remove_file(&tmp);
        }
    }
    finish_load(env, this);
}

// =========================================================================
// MARK: - Navigation decisions and page events
// =========================================================================

/// Ask the delegate whether to go to an address.
/// <https://developer.apple.com/documentation/uikit/uiwebviewdelegate/webview(_:shouldstartloadwith:navigationtype:)>
fn should_start_load(
    env: &mut Environment,
    this: id,
    request: id,
    navigation_type: UIWebViewNavigationType,
) -> bool {
    let delegate = env.objc.borrow::<UIWebViewHostObject>(this).delegate;
    if delegate == nil {
        return true;
    }
    let sel = env.objc.register_host_selector(
        "webView:shouldStartLoadWithRequest:navigationType:".to_string(),
        &mut env.mem,
    );
    let responds: bool = msg![env; delegate respondsToSelector:sel];
    !responds
        || msg![env; delegate webView:this
            shouldStartLoadWithRequest:request
                        navigationType:navigation_type]
}

/// Ask about a document that the app has. It is at its base address, or at
/// `about:blank`. Returns what a browser can use of the base address.
fn should_load_content(env: &mut Environment, this: id, base_url: id) -> Option<Option<String>> {
    let base = if base_url == nil {
        "about:blank".to_string()
    } else {
        let string: id = msg![env; base_url absoluteString];
        to_rust_string(env, string).into_owned()
    };
    let request = request_for(env, &base);
    if !should_start_load(env, this, request, UIWebViewNavigationTypeOther) {
        return None;
    }
    let web = matches!(scheme(&base).as_str(), "http" | "https");
    Some(web.then_some(base))
}

/// The body, if it is a `POST` request.
fn request_body(env: &mut Environment, request: id) -> Option<Vec<u8>> {
    if request == nil {
        return None;
    }
    let method: id = msg![env; request HTTPMethod];
    if method == nil || !to_rust_string(env, method).eq_ignore_ascii_case("POST") {
        return None;
    }
    let body: id = msg![env; request HTTPBody];
    Some(data_bytes(env, body))
}

fn data_bytes(env: &mut Environment, data: id) -> Vec<u8> {
    if data == nil {
        return Vec::new();
    }
    let len: NSUInteger = msg![env; data length];
    let bytes: crate::mem::ConstPtr<u8> = msg![env; data bytes];
    if len == 0 || bytes.is_null() {
        return Vec::new();
    }
    env.mem.bytes_at(bytes, len).to_vec()
}

fn scheme(url: &str) -> String {
    let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
    scheme.to_ascii_lowercase()
}

/// An address for the log. Its query and fragment can have the keys to
/// someone's account, and people attach their logs to public reports.
pub(crate) fn without_secrets(url: &str) -> String {
    match url.find(['?', '#']) {
        Some(end) => format!("{}{}…", &url[..end], &url[end..=end]),
        None => url.to_string(),
    }
}

/// Browsers leave some characters as they are that `NSURL` doesn't accept.
fn escape_url(url: &str) -> String {
    let mut escaped = String::with_capacity(url.len());
    let mut in_fragment = false;
    for byte in url.bytes() {
        let allowed = byte.is_ascii_alphanumeric()
            || b"-._~:/?[]@!$&'()*+,;=%".contains(&byte)
            || byte == b'#' && !in_fragment;
        in_fragment |= byte == b'#';
        if allowed {
            escaped.push(byte.into());
        } else {
            escaped.push_str(&format!("%{byte:02X}"));
        }
    }
    escaped
}

fn request_for(env: &mut Environment, url: &str) -> id {
    let string = ns_string::from_rust_string(env, escape_url(url));
    autorelease(env, string);
    let url: id = msg_class![env; NSURL URLWithString:string];
    msg_class![env; NSURLRequest requestWithURL:url]
}

/// What `UIWebView` says it is, for the version of iOS that is emulated.
/// The builds are the last ones of each version, except that games see 10.0.
fn user_agent(env: &Environment) -> String {
    let version = env.options.ios_version;
    user_agent_for(
        version.unwrap_or(crate::options::LATEST_IOS_VERSION),
        env.device_family().is_ipad(),
    )
}

fn user_agent_for((major, minor, patch): (i32, i32, i32), ipad: bool) -> String {
    let (webkit, build) = match major {
        ..=3 => ("528.18", "7E18"),
        4 => ("533.17.9", "8L1"),
        5 => ("534.46", "9B206"),
        6 => ("536.26", "10B329"),
        7 => ("537.51.2", "11D257"),
        8 => ("600.1.4", "12H321"),
        9 => ("601.1.46", "13G36"),
        10 => ("602.1.50", "14A346"),
        // Safari and web views stopped telling the version.
        _ => ("605.1.15", "15E148"),
    };
    let mut version = format!("{major}_{minor}");
    if patch != 0 {
        version.push_str(&format!("_{patch}"));
    }
    let device = if ipad {
        format!("iPad; CPU OS {version}")
    } else {
        format!("iPhone; CPU iPhone OS {version}")
    };
    format!(
        "Mozilla/5.0 ({device} like Mac OS X) AppleWebKit/{webkit} (KHTML, like Gecko) \
         Mobile/{build}"
    )
}

/// Tell the app what happened in its pages. Called from the main run loop.
pub(crate) fn handle_page_events(env: &mut Environment) {
    for event in android_web_view::take_events() {
        let views = env.framework_state.uikit.ui_view.web_overlays.clone();
        let view = views
            .into_iter()
            .find(|&view| env.objc.borrow::<UIWebViewHostObject>(view).overlay_id == event.overlay);
        // An event can be older than the end of its view.
        let Some(view) = view else { continue };
        retain(env, view);
        handle_page_event(env, view, event);
        release(env, view);
    }
}

fn handle_page_event(env: &mut Environment, this: id, event: WebEvent) {
    let url = &event.url;
    match event.kind {
        WebEventKind::Navigate { link } => {
            log!("UIWebView: page goes to {}", without_secrets(url));
            navigate(env, this, event.overlay, url, link);
        }
        WebEventKind::Started => {
            set_current_url(env, this, url);
            env.objc.borrow_mut::<UIWebViewHostObject>(this).loading = true;
            fire_did_start_load(env, this);
        }
        WebEventKind::Finished => {
            // Also comes after a load that was stopped.
            if env.objc.borrow::<UIWebViewHostObject>(this).loading {
                set_current_url(env, this, url);
                finish_load(env, this);
            }
        }
        WebEventKind::Failed(code) => {
            log!(
                "UIWebView: {} failed (Android error {})",
                without_secrets(url),
                code
            );
            let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
            if std::mem::take(&mut host.loading) {
                fire_did_fail_load(env, this, NSURLErrorDomain, url_error(code));
            }
        }
    }
}

/// Decide where a page goes that stopped to ask.
fn navigate(env: &mut Environment, this: id, overlay: i32, url: &str, link: bool) {
    let navigation_type = if link {
        UIWebViewNavigationTypeLinkClicked
    } else {
        UIWebViewNavigationTypeOther
    };
    let request = request_for(env, url);
    let allowed = should_start_load(env, this, request, navigation_type);
    let browser = matches!(
        scheme(url).as_str(),
        "http" | "https" | "about" | "data" | "blob" | "javascript"
    );
    if allowed && browser {
        android_web_view::continue_to(overlay, url);
        return;
    }
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    let interrupted = std::mem::take(&mut host.loading);
    if !allowed {
        // A redirect ends the load that led to it.
        if interrupted {
            fire_did_fail_load(env, this, WebKitErrorDomain, FrameLoadInterrupted);
        }
        return;
    }
    // Links to other apps, such as the App Store, open these.
    let ns_url: id = msg![env; request URL];
    let application: id = msg_class![env; UIApplication sharedApplication];
    let can_open: bool = msg![env; application canOpenURL:ns_url];
    if can_open {
        let _: bool = msg![env; application openURL:ns_url];
        if interrupted {
            fire_did_fail_load(env, this, WebKitErrorDomain, FrameLoadInterrupted);
        }
    } else {
        fire_did_fail_load(env, this, NSURLErrorDomain, NSURLErrorUnsupportedURL);
    }
}

fn set_current_url(env: &mut Environment, this: id, url: &str) {
    // This is how Android calls a document without a base address.
    let url = if url.starts_with("data:") {
        "about:blank"
    } else {
        url
    };
    let new = ns_string::from_rust_string(env, escape_url(url));
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    let old = std::mem::replace(&mut host.current_url, new);
    release(env, old);
}

/// The WebKit error for a page that the delegate or another app took over.
const WebKitErrorDomain: &str = "WebKitErrorDomain";
const FrameLoadInterrupted: NSInteger = 102;
const NSURLErrorCancelled: NSInteger = -999;
const NSURLErrorUnsupportedURL: NSInteger = -1002;

/// `NSURLError*` for
/// <https://developer.android.com/reference/android/webkit/WebViewClient#ERROR_AUTHENTICATION>
/// and the constants below it.
fn url_error(android: i32) -> NSInteger {
    match android {
        -2 => -1003, // host lookup: cannot find host
        -4 => -1013, // authentication: user authentication required
        -6 => -1004, // connect: cannot connect to host
        -7 => -1005, // input/output: network connection lost
        -8 => -1001, // timeout: timed out
        -9 => -1007, // redirect loop: too many redirects
        -10 => NSURLErrorUnsupportedURL,
        -11 => -1200,       // TLS handshake: secure connection failed
        -12 => -1000,       // bad URL
        -13 | -14 => -1100, // file: file does not exist
        _ => -1,
    }
}

fn fire_did_fail_load(env: &mut Environment, this: id, domain: &'static str, code: NSInteger) {
    let delegate = env.objc.borrow::<UIWebViewHostObject>(this).delegate;
    if delegate == nil {
        return;
    }
    let sel = env
        .objc
        .register_host_selector("webView:didFailLoadWithError:".to_string(), &mut env.mem);
    let responds: bool = msg![env; delegate respondsToSelector:sel];
    if responds {
        let domain = ns_string::get_static_str(env, domain);
        let error: id = msg_class![env; NSError errorWithDomain:domain code:code userInfo:nil];
        () = msg![env; delegate webView:this didFailLoadWithError:error];
    }
}

#[test]
fn page_addresses() {
    let login = "fbconnect://success#access_token=12|ab&expires_in=0";
    assert_eq!(
        escape_url(login),
        "fbconnect://success#access_token=12%7Cab&expires_in=0"
    );
    assert_eq!(escape_url("http://a/%20 #b#c"), "http://a/%20%20#b%23c");
    assert_eq!(without_secrets(login), "fbconnect://success#…");
    assert_eq!(without_secrets("https://a/b?code=1#c"), "https://a/b?…");
    assert_eq!(without_secrets("https://a/b"), "https://a/b");
    assert_eq!(scheme("FBConnect:success"), "fbconnect");
    assert_eq!(scheme("nothing"), "");
}

#[test]
fn page_user_agents() {
    assert_eq!(
        user_agent_for((6, 1, 3), false),
        "Mozilla/5.0 (iPhone; CPU iPhone OS 6_1_3 like Mac OS X) AppleWebKit/536.26 \
         (KHTML, like Gecko) Mobile/10B329"
    );
    assert!(user_agent_for((5, 1, 0), true).contains("(iPad; CPU OS 5_1 like"));
}

/// Mark the load as finished and fire `webViewDidFinishLoad:`.
fn finish_load(env: &mut Environment, this: id) {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).loading = false;
    fire_did_finish_load(env, this);
}

/// Android's `evaluateJavascript` returns a JSON-encoded value; unwrap the
/// common cases (quoted string, null, bare literals) into a plain string.
fn unwrap_js_result(result: &str) -> String {
    let t = result.trim();
    if t == "null" {
        return String::new();
    }
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        let inner = &t[1..t.len() - 1];
        return inner
            .replace("\\\\", "\u{1}")
            .replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace("\\t", "\t")
            .replace("\\\"", "\"")
            .replace('\u{1}', "\\");
    }
    t.to_string()
}

// Never wait for a remote page on the guest thread. The worker owns only
// host data. Dropping its receiver discards a superseded or cancelled load.
/// The picture of a page, if there is a browser to draw it, or why the page
/// couldn't be loaded.
type SnapshotResult = Result<Option<Vec<u8>>, NSInteger>;

struct Snapshot {
    rx: std::sync::mpsc::Receiver<SnapshotResult>,
    _active: std::sync::Arc<()>,
}

impl Snapshot {
    fn start(task: impl FnOnce() -> SnapshotResult + Send + 'static) -> Option<Self> {
        use std::sync::{mpsc, Arc, OnceLock};
        type Job = Box<dyn FnOnce() + Send>;
        // Serialize Chromium launches, as on the old synchronous path.
        // Skip queued work if its view has navigated elsewhere.
        static WORKER: OnceLock<Option<mpsc::Sender<Job>>> = OnceLock::new();
        let worker = WORKER.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("WebView snapshot".into())
                .spawn(move || {
                    for job in rx {
                        job();
                    }
                })
                .ok()?;
            Some(tx)
        });
        let active = Arc::new(());
        let pending = Arc::downgrade(&active);
        let (tx, rx) = mpsc::channel();
        worker
            .as_ref()?
            .send(Box::new(move || {
                if pending.upgrade().is_some() {
                    let _ = tx.send(task());
                }
            }))
            .ok()?;
        Some(Self {
            rx,
            _active: active,
        })
    }

    fn poll(&self) -> Option<SnapshotResult> {
        use std::sync::mpsc::TryRecvError;
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Ok(None)),
        }
    }
}

fn schedule_snapshot_poll(env: &mut Environment, this: id) {
    let host = env.objc.borrow_mut::<UIWebViewHostObject>(this);
    if host.snapshot_timer {
        return;
    }
    host.snapshot_timer = true;
    retain(env, this);
    let sel = env
        .objc
        .register_host_selector("touchhlePollWebSnapshot:".to_string(), &mut env.mem);
    let _: id = msg_class![env;
        NSTimer scheduledTimerWithTimeInterval:0.05
        target:this
        selector:sel
        userInfo:nil
        repeats:false
    ];
}

#[test]
fn web_snapshot_poll_does_not_wait_for_the_page() {
    let (tx, rx) = std::sync::mpsc::channel();
    let snapshot = Snapshot::start(move || Ok(rx.recv().ok())).unwrap();
    assert_eq!(snapshot.poll(), None);
    let cancelled = Snapshot::start(|| panic!("cancelled snapshot executed")).unwrap();
    drop(cancelled);
    tx.send(vec![42]).unwrap();
    let result = snapshot.rx.recv_timeout(std::time::Duration::from_secs(5));
    assert_eq!(result.unwrap(), Ok(Some(vec![42])));
    let next = Snapshot::start(|| Err(-1003)).unwrap();
    let result = next.rx.recv_timeout(std::time::Duration::from_secs(5));
    assert_eq!(result.unwrap(), Err(-1003));
}
