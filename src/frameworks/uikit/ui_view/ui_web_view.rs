/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `UIWebView`.

use crate::android_web_view;
use crate::frameworks::core_graphics::{cg_image, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string::{self, to_rust_string};
use crate::frameworks::foundation::NSUInteger;
use crate::frameworks::uikit::ui_view::UIViewHostObject;
use crate::image::Image;
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes, release,
    retain, Class, ClassExports, NSZonePtr,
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
    /// (payload, MIME type)
    Data(String, String),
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
    /// been created yet (first `show` seeds it with a page); `-1` = a show
    /// was attempted but unavailable/zero-size; `>= 0` = live overlay id.
    overlay_id: i32,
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
    log!("UIWebView loadRequest: {}", url_string);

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
    fire_did_start_load(env, this);

    // File requests refer to the guest filesystem, including zipped apps.
    // Never give a guest file path to the host browser.
    let is_file: bool = url != nil && msg![env; url isFileURL];
    if is_file || url_string.starts_with('/') {
        let path: id = msg![env; url path];
        if path != nil {
            let path = to_rust_string(env, path);
            let extension = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            if matches!(extension.as_str(), "html" | "htm" | "xhtml") {
                if let Ok(bytes) = env.fs.read(crate::fs::GuestPath::new(&path)) {
                    let html = ns_string::from_rust_string(env, decode_html(&bytes));
                    () = msg![env; this loadHTMLString:html baseURL:url];
                    release(env, html);
                    return;
                }
            }
        }
        log!("UIWebView: could not read guest document {}", url_string);
        finish_load(env, this);
        return;
    }

    // Real engine path: hand the request to a genuine Android WebView
    // overlay; did-finish is scheduled for after the native page loads.
    if android_web_view::native_webview_available() {
        if overlay_load(env, this, Some(&url_string), None) {
            schedule_did_finish_load(env, this);
            return;
        }
        // The bridge is up, but the view has no on-screen extent yet.
        // Remember the load and retry it from -setFrame: once the view
        // is laid out.
        log!(
            "UIWebView: deferring load of {} until the view is laid out ({})",
            url_string,
            deferred_load_context(env, this)
        );
        {
            let host_obj = env.objc.borrow_mut::<UIWebViewHostObject>(this);
            host_obj.pending_load = Some(PendingLoad::Url(url_string));
            host_obj.deferred_polls = 0;
        }
        schedule_did_finish_load(env, this);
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
        let task = move || snapshot_url_with_chromium(&url_string, width, height);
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
            baseURL:(id)_base_url { // NSURL*
    env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = None;
    let html_str = if html != nil {
        to_rust_string(env, html).into_owned()
    } else { String::new() };
    log_dbg!("UIWebView loadHTMLString: ({} chars)", html_str.len());

    if android_web_view::native_webview_available() {
        if overlay_load(env, this, None, Some((&html_str, "text/html"))) {
            schedule_did_finish_load(env, this);
            return;
        }
        // The bridge is up, but the view has no on-screen extent yet.
        log!(
            "UIWebView: deferring HTML load until the view is laid out ({})",
            deferred_load_context(env, this)
        );
        {
            let host_obj = env.objc.borrow_mut::<UIWebViewHostObject>(this);
            host_obj.pending_load = Some(PendingLoad::Data(html_str, "text/html".to_string()));
            host_obj.deferred_polls = 0;
        }
        schedule_did_finish_load(env, this);
        return;
    }
    log!("UIWebView: native WebView bridge not available; using fallback rendering");

    // Desktop fallback: write the HTML to a temp file and snapshot it.
    if !html_str.is_empty() {
        let idx = SNAP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = std::env::temp_dir().join(format!("touchhle_uiwebview_{}.html", idx));
        if std::fs::write(&tmp, html_str.as_bytes()).is_ok() {
            let url = format!("file://{}", tmp.display());
            let frame: CGRect = msg![env; this frame];
            render_url_to_layer(env, this, &url, frame);
            let _ = std::fs::remove_file(&tmp);
        }
    }
    finish_load(env, this);
}

- (())loadData:(id)data            // NSData*
      MIMEType:(id)mime            // NSString*
      textEncodingName:(id)_enc    // NSString*
       baseURL:(id)_base_url {     // NSURL*
    env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = None;
    let mime_str = if mime != nil { to_rust_string(env, mime).into_owned() } else { "(null)".into() };
    log_dbg!("UIWebView loadData:MIMEType:{}", mime_str);

    // Read the payload out of the guest NSData.
    let payload = if data != nil {
        let len: NSUInteger = msg![env; data length];
        let bytes_ptr: crate::mem::ConstPtr<u8> = msg![env; data bytes];
        if len > 0 && !bytes_ptr.is_null() {
            let bytes = env.mem.bytes_at(bytes_ptr, len);
            String::from_utf8_lossy(bytes).into_owned()
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    if android_web_view::native_webview_available() {
        if overlay_load(env, this, None, Some((&payload, mime_str.as_str()))) {
            schedule_did_finish_load(env, this);
            return;
        }
        // The bridge is up, but the view has no on-screen extent yet.
        log!(
            "UIWebView: deferring data load until the view is laid out ({})",
            deferred_load_context(env, this)
        );
        {
            let host_obj = env.objc.borrow_mut::<UIWebViewHostObject>(this);
            host_obj.pending_load = Some(PendingLoad::Data(payload, mime_str));
            host_obj.deferred_polls = 0;
        }
        schedule_did_finish_load(env, this);
        return;
    }
    log!("UIWebView: native WebView bridge not available; using fallback rendering");

    // Desktop fallback: only HTML payloads can be rendered (temp file route).
    if mime_str.starts_with("text/html") && !payload.is_empty() {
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
    env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = None;
    env.objc.borrow_mut::<UIWebViewHostObject>(this).loading = false;

    let delegate = env.objc.borrow::<UIWebViewHostObject>(this).delegate;
    if delegate != nil {
        let sel = env.objc.register_host_selector(
            "webView:didFailLoadWithError:".to_string(),
            &mut env.mem,
        );
        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            let error: id = nil;
            let _: () = msg![env; delegate webView:this didFailLoadWithError:error];
        }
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
    if overlay_id >= 0 && android_web_view::can_go_back(overlay_id) {
        return true;
    }
    !env.objc.borrow::<UIWebViewHostObject>(this).back_stack.is_empty()
}

- (bool)canGoForward {
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 && android_web_view::can_go_forward(overlay_id) {
        return true;
    }
    !env.objc.borrow::<UIWebViewHostObject>(this).forward_stack.is_empty()
}

- (())goBack {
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

    // Android: the native WebView keeps its own history; just drive it.
    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 && android_web_view::native_webview_available() {
        android_web_view::go_back(overlay_id);
    } else if android_web_view::native_webview_available() {
        let url_str = to_rust_string(env, back_url).into_owned();
        overlay_load(env, this, Some(&url_str), None);
    }
    env.objc.borrow_mut::<UIWebViewHostObject>(this).current_url = back_url;
    env.objc.borrow_mut::<UIWebViewHostObject>(this).snapshot = None;
    env.objc.borrow_mut::<UIWebViewHostObject>(this).loading = false;
    finish_load(env, this);
}

- (())goForward {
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

    let overlay_id = env.objc.borrow::<UIWebViewHostObject>(this).overlay_id;
    if overlay_id >= 0 && android_web_view::native_webview_available() {
        android_web_view::go_forward(overlay_id);
    } else if android_web_view::native_webview_available() {
        let url_str = to_rust_string(env, fwd_url).into_owned();
        overlay_load(env, this, Some(&url_str), None);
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
            return crate::objc::autorelease(env, s);
        }
    }
    // Return empty NSString rather than nil — some apps check the return value.
    let empty = ns_string::from_rust_string(env, String::new());
    crate::objc::autorelease(env, empty)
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
            if let Some(png) = result {
                install_snapshot(env, this, &png);
            }
            finish_load(env, this);
        } else {
            schedule_snapshot_poll(env, this);
        }
    }
    release(env, this);
}

// Called by an NSTimer scheduled in loadRequest:/loadHTMLString:/loadData:.
// The timer argument is the (retained) NSTimer; we release our retain of
// `this` here to keep refcounts balanced.
//
// A deferred load normally retries from -setFrame:, but a view that was
// sized via initWithFrame: and never re-laid-out never receives -setFrame:
// again — so this handler doubles as a poll: while a load stays deferred,
// keep retrying on a timer until the overlay can be shown (or we give up
// and simply report the load as finished).
- (())touchhleWebViewLoadDidFinish:(id)_timer {
    env.objc.borrow_mut::<UIWebViewHostObject>(this).loading = false;
    let mut poll_again = false;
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
                poll_again = true;
            } else {
                log!(
                    "UIWebView: giving up on deferred load (view never got a frame)"
                );
                host_obj.pending_load = None;
            }
        }
    }
    if poll_again {
        // Schedule_did_finish_load re-retains `this`, balancing the
        // release below; the delegate's webViewDidFinishLoad: fires only
        // once, after the overlay is really up (or on give-up).
        schedule_did_finish_load(env, this);
    } else {
        fire_did_finish_load(env, this);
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
        .args(url.starts_with("file://").then_some("--default-background-color=00000000"))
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
    if height <= minimum || width == 0 { return height; }
    let stride = width as usize * 4;
    let pixels = image.pixels();
    let last = &pixels[pixels.len() - stride..];
    let trailing = pixels.rchunks_exact(stride).take_while(|row| *row == last).count();
    (height - trailing as u32).saturating_add(8).max(minimum).min(height)
}

fn install_snapshot(env: &mut Environment, this: id, png: &[u8]) {
    let Ok(image) = Image::from_bytes(png) else {
        log!("UIWebView bridge: could not decode PNG snapshot");
        return;
    };
    let scroll: id = msg![env; this scrollView];
    let bounds: CGRect = msg![env; scroll bounds];
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 { return; }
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
    let size = CGSize { width, height: height as f32 * scale };
    let frame = CGRect { origin: CGPoint::default(), size };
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
        android_web_view::set_bounds(current, 0, 0, 0, 0);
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
        // First show: create the overlay seeded with a blank page; the
        // caller immediately navigates or loads data into it.
        let oid = android_web_view::show("about:blank", x, y, w, h);
        env.objc.borrow_mut::<UIWebViewHostObject>(this).overlay_id = oid;
        if oid < 0 {
            return None;
        }
        env.framework_state.uikit.ui_view.web_overlays.push(this);
        if !visible {
            android_web_view::set_bounds(oid, 0, 0, 0, 0);
        }
        Some(oid)
    } else if current >= 0 {
        android_web_view::set_bounds(current, x, y, w, h);
        Some(current)
    } else {
        None
    }
}

/// Carry out a load that was deferred because the view had no on-screen
/// extent when the app initiated it. Called from `-setFrame:`; keeps the
/// load deferred if the view still can't be shown.
fn retry_pending_load(env: &mut Environment, this: id) {
    if env.objc.borrow::<UIWebViewHostObject>(this).pending_load.is_none() {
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
    let shown = match &pending {
        PendingLoad::Url(url) => overlay_load(env, this, Some(url), None),
        PendingLoad::Data(payload, mime) => overlay_load(env, this, None, Some((payload, mime))),
    };
    if !shown {
        // The overlay still couldn't be shown (e.g. the host window
        // viewport isn't ready); keep the load deferred.
        env.objc.borrow_mut::<UIWebViewHostObject>(this).pending_load = Some(pending);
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
        if env
            .objc
            .borrow::<UIWebViewHostObject>(root)
            .pending_load
            .is_none()
            && cfg!(target_os = "android")
        {
            // The retry just showed the overlay, which completes the load.
            // The NSTimer that would normally deliver webViewDidFinishLoad:
            // has never been observed to fire on Android, so finish the
            // load here instead. (If the timer ever does fire as well, a
            // second webViewDidFinishLoad: is harmless — real UIWebView
            // delivers it once per frame navigation.)
            finish_load(env, root);
        }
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
        let sel = env.objc.register_host_selector(
            "webViewDidFinishLoad:".to_string(),
            &mut env.mem,
        );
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
        let sel = env.objc.register_host_selector(
            "webViewDidStartLoad:".to_string(),
            &mut env.mem,
        );
        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            let _: () = msg![env; delegate webViewDidStartLoad:this];
        }
    }
}

/// Schedule the async `webViewDidFinishLoad:` callback. On Android a real
/// page load is in flight, so we delay briefly (matching real-UIWebView
/// timing); the timer holds a retain of `this` which is released in
/// `touchhleWebViewLoadDidFinish:`.
fn schedule_did_finish_load(env: &mut Environment, this: id) {
    retain(env, this);
    let sel = env
        .objc
        .register_host_selector("touchhleWebViewLoadDidFinish:".to_string(), &mut env.mem);
    let _timer: id = msg_class![env;
        NSTimer scheduledTimerWithTimeInterval:0.6
        target:this
        selector:sel
        userInfo:nil
        repeats:false
    ];
}

/// Show (or update) the native overlay and load `url` / `data` into it.
/// `url` is `Some` for URL loads; `data` is `(payload, mime)` for data loads.
/// Returns `true` when the native path was taken.
fn overlay_load(
    env: &mut Environment,
    this: id,
    url: Option<&str>,
    data: Option<(&str, &str)>,
) -> bool {
    let Some(overlay) = overlay_show_or_update(env, this) else {
        return false;
    };
    if let Some((payload, mime)) = data {
        android_web_view::load_data(overlay, payload, mime);
    } else if let Some(url) = url {
        if url.is_empty() {
            android_web_view::load_data(overlay, "<html><body></body></html>", "text/html");
        } else {
            android_web_view::navigate(overlay, url);
        }
    }
    true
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
            .replace("\\\"","\"")
            .replace('\u{1}', "\\");
    }
    t.to_string()
}

// Never wait for a remote page on the guest thread. The worker owns only
// host data. Dropping its receiver discards a superseded or cancelled load.
struct Snapshot {
    rx: std::sync::mpsc::Receiver<Option<Vec<u8>>>,
    _active: std::sync::Arc<()>,
}

impl Snapshot {
    fn start(task: impl FnOnce() -> Option<Vec<u8>> + Send + 'static) -> Option<Self> {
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
        worker.as_ref()?.send(Box::new(move || {
            if pending.upgrade().is_some() {
                let _ = tx.send(task());
            }
        })).ok()?;
        Some(Self { rx, _active: active })
    }

    fn poll(&self) -> Option<Option<Vec<u8>>> {
        use std::sync::mpsc::TryRecvError;
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(None),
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
    let snapshot = Snapshot::start(move || rx.recv().ok()).unwrap();
    assert_eq!(snapshot.poll(), None);
    let cancelled = Snapshot::start(|| panic!("cancelled snapshot executed")).unwrap();
    drop(cancelled);
    tx.send(vec![42]).unwrap();
    let result = snapshot.rx.recv_timeout(std::time::Duration::from_secs(5));
    assert_eq!(result.unwrap(), Some(vec![42]));
    let next = Snapshot::start(|| Some(vec![7])).unwrap();
    let result = next.rx.recv_timeout(std::time::Duration::from_secs(5));
    assert_eq!(result.unwrap(), Some(vec![7]));
}
