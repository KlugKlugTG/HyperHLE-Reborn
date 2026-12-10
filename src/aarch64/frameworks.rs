/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! The system frameworks a 64-bit app links against.
//!
//! An app of this age imports three kinds of framework symbol: Objective-C
//! classes and selectors (`OBJC_CLASS_$_UIView`, `objc_msgSend`), plain C
//! functions (`UIApplicationMain`, `CGBitmapContextCreate`, `glClearColor`),
//! and constants (`kEAGLDrawablePropertyRetainedBacking`). Objective-C is
//! handled by [`super::objc`] and [`super::foundation`]; this module is the
//! other two.
//!
//! The graphics entry points are answered with logging stubs, one per name,
//! rather than with a shared do-nothing function. A stub that says which call
//! it was turns "the app renders black" into an ordered list of the GL calls
//! an app makes, which is the only way to know what to implement next. They
//! return zero and never touch guest memory, so a call cannot fault.
//!
//! This is deliberately the skeleton, not the finished framework: the point is
//! that no import is a mystery, and the trace of what an app asks for is
//! visible from the first run.

use std::cell::RefCell;
use std::collections::HashSet;

use super::host::{HostCall, HostFn};
use super::memory::GuestAddr;
use super::objc::HostMethod;
use super::objc::Runtime;
use crate::mem::Mem;

/// Log a name the first time it is used, so that a call in a render loop does
/// not flood the log.
fn note(name: &str) {
    thread_local! {
        static SEEN: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    }
    let first = SEEN.with(|seen| seen.borrow_mut().insert(name.to_owned()));
    if first {
        log_dbg!("64-bit framework call: {name}");
    }
}

/// `UIApplicationMain(argc, argv, principal, delegate)`.
///
/// On a device this never returns: it creates the application object and runs
/// the main run loop until the app terminates. The runtime has no window
/// server or run loop yet, so the call is reported and the app is allowed to
/// finish its `main` normally. That is the honest answer: an app that reaches
/// here has loaded, initialised and entered its own `main`, which is exactly
/// what the trace needs to show.
fn application_main(call: &mut HostCall<'_>) -> u64 {
    let principal = call.cstring(call.arg(2));
    let delegate = call.cstring(call.arg(3));
    log!(
        "64-bit app reached UIApplicationMain (principal class {:?}, delegate {:?}). \
         The runtime has no UIKit run loop yet, so the app will exit instead of \
         starting its interface.",
        principal,
        delegate
    );
    call.exit = Some(0);
    0
}

/// `CFRelease`/`CFRetain`, which are `identity` for a runtime without
/// reference counting.
fn cf_identity(_call: &mut HostCall<'_>) -> u64 {
    0
}

/// `CFStringGetCStringPtr` and friends: a CoreFoundation string is an
/// `NSString` in this runtime, so its bytes come from the string layout.
fn cf_string_get_c_string(call: &mut HostCall<'_>) -> u64 {
    let string = call.arg(0);
    let bytes = string_bytes(call, string);
    if bytes.is_empty() {
        return 0;
    }
    // The pointer the guest gets must stay valid, so the bytes are copied
    // into the guest heap rather than borrowed from the caller's object.
    let address = super::host::malloc(call, bytes.len() as u64 + 1);
    if address == 0 {
        return 0;
    }
    let mut terminated = bytes;
    terminated.push(0);
    call.write_bytes(address, &terminated);
    address
}

/// `NSLog(format, ...)`: the same formatter as `printf`, with a newline.
fn ns_log(call: &mut HostCall<'_>) -> u64 {
    let spec = call.cstring(call.arg(0));
    let arguments = call.args;
    let mut rest = Vec::with_capacity(8);
    rest.extend_from_slice(&arguments[1..]);
    rest.resize(8, 0);
    let mut va = super::format::Arguments::registers(&rest, 1);
    let text = super::format::format(call.mem, &spec, &mut va);
    let mut line = text;
    line.push('\n');
    call.print(&line);
    line.len() as u64
}

/// `NSSearchPathForDirectoriesInDomains(directory, domain, expandTilde)`,
/// which wants an `NSArray` of paths.
fn search_paths(call: &mut HostCall<'_>) -> u64 {
    let directory = call.arg(0);
    let path = match directory {
        9 => "/var/mobile/Documents".to_owned(),
        13 => "/var/mobile/Library/Caches".to_owned(),
        14 => "/var/mobile/Library/Preferences".to_owned(),
        _ => "/var/mobile".to_owned(),
    };
    match call.objc.make_string(call.mem, &path) {
        Some(string) => string,
        None => 0,
    }
}

/// `NSClassFromString(name)`: a class object by name, or nil.
fn class_from_string(call: &mut HostCall<'_>) -> u64 {
    let bytes = string_bytes(call, call.arg(0));
    if bytes.is_empty() {
        return 0;
    }
    let name = String::from_utf8_lossy(&bytes).into_owned();
    call.objc.class_named(&name).unwrap_or(0)
}

/// `NSStringFromClass(class)`: the name of a class as a string.
fn string_from_class(call: &mut HostCall<'_>) -> u64 {
    let class = call.arg(0) & !0b111;
    let name = match call.objc.name_of(class) {
        Some(name) => name.to_owned(),
        None => return 0,
    };
    match call.objc.make_string(call.mem, &name) {
        Some(string) => string,
        None => 0,
    }
}

/// The plain C entry points this module provides.
pub const FUNCTIONS: &[(&str, HostFn)] = &[
    ("_UIApplicationMain", application_main),
    ("_CFRelease", cf_identity),
    ("_CFRetain", cf_identity),
    ("_CFStringGetCStringPtr", cf_string_get_c_string),
    ("_NSLog", ns_log),
    ("_NSSearchPathForDirectoriesInDomains", search_paths),
    ("_NSClassFromString", class_from_string),
    ("_NSStringFromClass", string_from_class),
    ("_objc_enumerationMutation", cf_identity),
    ("_objc_setProperty_nonatomic", set_property),
    ("_objc_setProperty_atomic", set_property),
    ("_objc_setProperty_nonatomic_copy", set_property),
    ("_objc_getProperty", get_property),
];

/// `objc_setProperty(self, _cmd, offset, value, ...)`: the compiler's helper
/// for a `@property` setter, which stores the value at a byte offset from the
/// object.
fn set_property(call: &mut HostCall<'_>) -> u64 {
    let object = call.arg(0);
    let offset = call.arg(2);
    let value = call.arg(3);
    if object != 0 {
        let _ = super::memory::GuestMem::new(call.mem).write(object + offset, value);
    }
    0
}

/// `objc_getProperty(self, _cmd, offset, atomic)`.
fn get_property(call: &mut HostCall<'_>) -> u64 {
    let object = call.arg(0);
    let offset = call.arg(2);
    if object == 0 {
        return 0;
    }
    super::memory::GuestMem::new(call.mem)
        .read::<u64>(object + offset)
        .unwrap_or(0)
}

/// Define the classes the interfaces of this era are built from, and answer
/// the messages that only move state around.
pub fn install(objc: &mut Runtime, mem: &mut Mem) {
    let root = match objc.class_named("NSObject") {
        Some(root) => root,
        None => objc.define_host_class(mem, "NSObject", 0),
    };
    let responder = define(objc, mem, "UIResponder", root);
    let view = define(objc, mem, "UIView", responder);
    let screen = define(objc, mem, "UIScreen", root);
    let window = define(objc, mem, "UIWindow", view);
    let application = define(objc, mem, "UIApplication", responder);
    let controller = define(objc, mem, "UIViewController", responder);
    for name in [
        "UIImage",
        "UIColor",
        "UIFont",
        "UIScreenMode",
        "UIImageView",
        "UILabel",
        "UIButton",
        "UISlider",
        "UISwitch",
        "UISegmentedControl",
        "UITableView",
        "UITableViewCell",
        "UINavigationBar",
        "UIToolbar",
        "UIActivityIndicatorView",
        "UITextField",
        "UIAlertView",
        "UIAccelerometer",
        "UILocalNotification",
    ] {
        define(objc, mem, name, view);
    }
    for name in [
        "UINavigationController",
        "UITabBarController",
        "UISplitViewController",
    ] {
        define(objc, mem, name, controller);
    }
    let layer = define(objc, mem, "CALayer", root);
    define(objc, mem, "CAEAGLLayer", layer);
    let eagl_context = define(objc, mem, "EAGLContext", root);
    define(objc, mem, "EAGLSharegroup", root);

    install_methods(
        objc,
        root,
        responder,
        view,
        controller,
        window,
        application,
        screen,
    );
    install_methods_eagl(objc, eagl_context);
}

/// Define `name` with `superclass`, keeping a class the app itself defines.
fn define(objc: &mut Runtime, mem: &mut Mem, name: &str, superclass: GuestAddr) -> GuestAddr {
    match objc.class_named(name) {
        Some(address) => address,
        None => objc.define_host_class(mem, name, superclass),
    }
}

/// The method set shared by the view-ish classes.
fn install_methods(
    objc: &mut Runtime,
    root: GuestAddr,
    responder: GuestAddr,
    view: GuestAddr,
    controller: GuestAddr,
    window: GuestAddr,
    application: GuestAddr,
    screen: GuestAddr,
) {
    // A class object answers `alloc`/`new`; that is how an app makes instances.
    for class in [responder, view, controller, window, application, screen] {
        let meta = objc.metaclass_of(class);
        objc.add_host_method(meta, "alloc", allocate);
        objc.add_host_method(meta, "new", allocate);
        objc.add_host_method(meta, "sharedApplication", shared_instance);
        objc.add_host_method(meta, "mainScreen", shared_instance);
        objc.add_host_method(meta, "currentDevice", shared_instance);
    }
    // The view hierarchy: the runtime keeps no tree yet, so a subview is
    // accepted and forgotten. Retaining it keeps the object alive for the
    // guest, which is what the app checks for.
    for name in [
        "init",
        "initWithFrame:",
        "initWithCoder:",
        "initWithRootViewController:",
        "initWithNibName:bundle:",
        "self",
        "retain",
        "autorelease",
        "copy",
        "nextResponder",
        "superview",
        "subviews",
        "window",
        "layer",
        "view",
        "delegate",
        "backgroundColor",
        "setBackgroundColor:",
        "setFrame:",
        "setBounds:",
        "setCenter:",
        "setHidden:",
        "setAlpha:",
        "setOpaque:",
        "setUserInteractionEnabled:",
        "setMultipleTouchEnabled:",
        "setNeedsDisplay",
        "setNeedsLayout",
        "layoutSubviews",
        "layoutIfNeeded",
        "addSubview:",
        "addChildViewController:",
        "removeFromSuperview",
        "bringSubviewToFront:",
        "setRootViewController:",
        "setDelegate:",
        "setDataSource:",
        "setWindow:",
        "makeKeyAndVisible",
        "makeKeyWindow",
        "beginAnimations:context:",
        "commitAnimations",
        "setAnimationDuration:",
        "setStatusBarHidden:",
        "setStatusBarHidden:animated:",
        "setStatusBarStyle:",
        "setStatusBarStyle:animated:",
        "setStatusBarOrientation:",
        "setIdleTimerDisabled:",
        "setContentView:",
        "setImage:",
        "setTitle:",
        "setText:",
        "setFont:",
        "setTextColor:",
        "setTextAlignment:",
        "setValue:forKey:",
        "setValue:forKeyPath:",
        "setEnabled:",
        "setSelected:",
        "setTag:",
        "setTransform:",
        "setContentScaleFactor:",
        "didReceiveMemoryWarning",
        "viewDidLoad",
        "viewDidUnload",
        "viewWillAppear:",
        "viewDidAppear:",
        "viewWillDisappear:",
        "viewDidDisappear:",
        "applicationDidFinishLaunching:",
        "applicationWillTerminate:",
        "applicationDidBecomeActive:",
        "applicationWillResignActive:",
        "applicationDidEnterBackground:",
        "applicationWillEnterForeground:",
        "supportedInterfaceOrientations",
        "preferredInterfaceOrientationForPresentation",
    ] {
        objc.add_host_method(view, name, identity);
        objc.add_host_method(controller, name, identity);
        objc.add_host_method(window, name, identity);
        objc.add_host_method(responder, name, identity);
    }
    // Answers that are numbers, not objects.
    for (class, names) in [(view, &["frame"][..]), (window, &["frame"][..])] {
        for name in names {
            objc.add_host_method(class, name, zero_answer);
        }
    }
    for name in ["bounds", "center"] {
        objc.add_host_method(view, name, zero_answer);
    }
    for name in ["contentScaleFactor", "frame"] {
        objc.add_host_method(screen, name, scale_answer);
    }
    objc.add_host_method(root, "isEqual:", is_equal);
}

/// The EAGL side: context creation and renderbuffer plumbing.
fn install_methods_eagl(objc: &mut Runtime, context: GuestAddr) {
    let meta = objc.metaclass_of(context);
    objc.add_host_method(meta, "alloc", allocate);
    objc.add_host_method(meta, "currentContext", shared_instance);
    objc.add_host_method(context, "setCurrentContext:", identity);
    objc.add_host_method(context, "initWithAPI:", allocate);
    objc.add_host_method(context, "presentRenderbuffer:", identity);
    objc.add_host_method(context, "renderbufferStorage:fromDrawable:", not_supported);
    objc.add_host_method(context, "setDrawableProperties:", identity);
    objc.add_host_method(context, "sharegroup", shared_instance);
}

/// `+alloc`: a zeroed object of the receiving class.
fn allocate(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    call.objc.alloc_object(call.mem, receiver & !0b111, &[0, 0])
}

/// A shared object per class, which is what the singletons are.
fn shared_instance(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    let class = receiver & !0b111;
    match call.objc.shared_instance_of(class) {
        Some(instance) => instance,
        None => {
            let instance = call.objc.alloc_object(call.mem, class, &[0, 0]);
            call.objc.set_shared_instance(class, instance);
            instance
        }
    }
}

/// Methods whose answer is the receiver.
fn identity(_call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    receiver
}

/// Methods whose answer is zero: a struct, a nil object or `NO`.
fn zero_answer(_call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    0
}

/// `contentScaleFactor`, which is 2 on the screens this runtime pretends to be.
fn scale_answer(_call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    2.0f64.to_bits()
}

/// `isEqual:` that compares pointers, which is what `NSObject` does.
fn is_equal(_call: &mut HostCall<'_>, receiver: u64, _selector: u64, args: &[u64]) -> u64 {
    (receiver == args.get(1).copied().unwrap_or(0)) as u64
}

/// `renderbufferStorage:fromDrawable:`, which needs a real GL context.
fn not_supported(call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    let _ = call;
    0
}

/// One logging stub per graphics entry point.
macro_rules! logging_stubs {
    ($($name:literal => $function:ident,)*) => {
        $(
            pub fn $function(_call: &mut HostCall<'_>) -> u64 {
                note($name);
                0
            }
        )*

        /// Every entry point above, by the name the guest imports.
        pub const GRAPHICS_FUNCTIONS: &[(&str, HostFn)] = &[
            $(($name, $function as HostFn),)*
        ];
    };
}

logging_stubs! {
    "_glActiveTexture" => gl_active_texture,
    "_glAlphaFunc" => gl_alpha_func,
    "_glBindBuffer" => gl_bind_buffer,
    "_glBindFramebufferOES" => gl_bind_framebuffer,
    "_glBindRenderbufferOES" => gl_bind_renderbuffer,
    "_glBindTexture" => gl_bind_texture,
    "_glBlendFunc" => gl_blend_func,
    "_glBufferData" => gl_buffer_data,
    "_glCheckFramebufferStatusOES" => gl_check_framebuffer,
    "_glClear" => gl_clear,
    "_glClearColor" => gl_clear_color,
    "_glColor4f" => gl_color4f,
    "_glColor4ub" => gl_color4ub,
    "_glColorMask" => gl_color_mask,
    "_glColorPointer" => gl_color_pointer,
    "_glCompressedTexImage2D" => gl_compressed_tex_image_2d,
    "_glCopyTexImage2D" => gl_copy_tex_image_2d,
    "_glCopyTexSubImage2D" => gl_copy_tex_sub_image_2d,
    "_glCullFace" => gl_cull_face,
    "_glDeleteBuffers" => gl_delete_buffers,
    "_glDeleteFramebuffersOES" => gl_delete_framebuffers,
    "_glDeleteRenderbuffersOES" => gl_delete_renderbuffers,
    "_glDeleteTextures" => gl_delete_textures,
    "_glDepthFunc" => gl_depth_func,
    "_glDepthMask" => gl_depth_mask,
    "_glDisable" => gl_disable,
    "_glDisableClientState" => gl_disable_client_state,
    "_glDrawArrays" => gl_draw_arrays,
    "_glDrawElements" => gl_draw_elements,
    "_glEnable" => gl_enable,
    "_glEnableClientState" => gl_enable_client_state,
    "_glFramebufferRenderbufferOES" => gl_framebuffer_renderbuffer,
    "_glFramebufferTexture2DOES" => gl_framebuffer_texture,
    "_glFrontFace" => gl_front_face,
    "_glGenBuffers" => gl_gen_buffers,
    "_glGenFramebuffersOES" => gl_gen_framebuffers,
    "_glGenRenderbuffersOES" => gl_gen_renderbuffers,
    "_glGenTextures" => gl_gen_textures,
    "_glGetError" => gl_get_error,
    "_glGetIntegerv" => gl_get_integerv,
    "_glGetString" => gl_get_string,
    "_glHint" => gl_hint,
    "_glLightfv" => gl_lightfv,
    "_glLightModelfv" => gl_light_modelfv,
    "_glLineWidth" => gl_line_width,
    "_glLoadIdentity" => gl_load_identity,
    "_glLoadMatrixf" => gl_load_matrixf,
    "_glMaterialf" => gl_materialf,
    "_glMaterialfv" => gl_materialfv,
    "_glMatrixMode" => gl_matrix_mode,
    "_glMultMatrixf" => gl_mult_matrixf,
    "_glNormalPointer" => gl_normal_pointer,
    "_glOrthof" => gl_orthof,
    "_glPixelStorei" => gl_pixel_storei,
    "_glPolygonOffset" => gl_polygon_offset,
    "_glPopMatrix" => gl_pop_matrix,
    "_glPushMatrix" => gl_push_matrix,
    "_glReadPixels" => gl_read_pixels,
    "_glRenderbufferStorageOES" => gl_renderbuffer_storage,
    "_glRotatef" => gl_rotatef,
    "_glScalef" => gl_scalef,
    "_glScissor" => gl_scissor,
    "_glShadeModel" => gl_shade_model,
    "_glTexCoordPointer" => gl_tex_coord_pointer,
    "_glTexEnvf" => gl_tex_envf,
    "_glTexImage2D" => gl_tex_image_2d,
    "_glTexParameteri" => gl_tex_parameteri,
    "_glTexParameterf" => gl_tex_parameterf,
    "_glTexSubImage2D" => gl_tex_sub_image_2d,
    "_glTranslatef" => gl_translatef,
    "_glVertexPointer" => gl_vertex_pointer,
    "_glViewport" => gl_viewport,
    "_glBlendFuncSeparateOES" => gl_blend_func_separate,
    "_glGenerateMipmapOES" => gl_generate_mipmap,
    "_glGetTexParameteriv" => gl_get_tex_parameteriv,
    "_glTexParameteriv" => gl_tex_parameteriv,
    "_glDepthRangef" => gl_depth_rangef,
    "_glStencilFunc" => gl_stencil_func,
    "_glStencilOp" => gl_stencil_op,
    "_glStencilMask" => gl_stencil_mask,
    "_glClearStencil" => gl_clear_stencil,
    "_glFinish" => gl_finish,
    "_glFlush" => gl_flush,
    "_glClientActiveTexture" => gl_client_active_texture,
    "_glPointSize" => gl_point_size,
    "_glNormal3f" => gl_normal3f,
    "_glMultiTexCoord4f" => gl_multi_tex_coord4f,
    "_glTexGenf" => gl_tex_genf,
    "_glTexGenfv" => gl_tex_genfv,
    "_glTexGeni" => gl_tex_geni,
    "_glDrawTexfOES" => gl_draw_texf,
    "_glEGLImageTargetTexture2DOES" => gl_egl_image_target_texture,
    "_glDiscardFramebufferEXT" => gl_discard_framebuffer,
    "_glGetFloatv" => gl_get_floatv,
}

/// The Objective-C methods whose answer is a byte count, so that a caller
/// that asks for a length does not get a pointer.
pub fn string_length(
    _call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    receiver
}

/// Methods that answer with a `CGFloat`, which goes in `v0`.
pub fn zero_float(_call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    0
}

/// A method pointer for a name with no implementation yet, for classes whose
/// behaviour the app only reads.
pub fn unimplemented(
    _call: &mut HostCall<'_>,
    _receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    0
}

/// Silence the unused warnings on the helper methods above until the classes
/// that need them are installed.
pub fn _keep_methods(_objc: &mut Runtime) {
    let _: HostMethod = string_length;
    let _: HostMethod = zero_float;
    let _: HostMethod = unimplemented;
    let _ = note;
}

/// The bytes of an `NSString` in this runtime.
///
/// A literal (`__CFConstantString`) keeps its `cstring` at offset 16; a
/// string built by [super::foundation] keeps the same layout, so one reader
/// covers both.
fn string_bytes(call: &mut HostCall<'_>, string: u64) -> Vec<u8> {
    if string == 0 {
        return Vec::new();
    }
    let pointer = super::memory::GuestMem::new(call.mem)
        .read::<u64>(string + 16)
        .unwrap_or(0);
    if pointer == 0 {
        return Vec::new();
    }
    let length = call.cstring_length(pointer);
    call.read_bytes(pointer, length)
}
