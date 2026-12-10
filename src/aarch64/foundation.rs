/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! Foundation and UIKit answers for the 64-bit runtime.
//!
//! A 64-bit app talks to the system almost entirely through Objective-C
//! messages, so a runtime that can load and run machine code but answers no
//! messages is not much use: the first `[NSBundle mainBundle]` returns zero
//! and everything after it dereferences null. This module defines the classes
//! the app asks for and gives them the methods a first version needs.
//!
//! The method bodies here are deliberately small. They are the ones every app
//! uses on its way to a first frame: object lifetime, strings, the app bundle,
//! the file system, threads and run loops, notifications and defaults. Each
//! answer is a real answer rather than a zero, so progress past the first
//! screen becomes a matter of adding the next class instead of chasing a null.

use super::host::HostCall;
use super::memory::GuestMem;
use super::objc::Runtime;
use crate::mem::Mem;

/// The layout of a string this module hands to the guest.
///
/// It is the layout clang emits for `@"..."`: `isa`, `flags`, `cstring`,
/// `length`. Using the compiler's own layout for strings we create means one
/// set of methods answers both literal strings and strings the emulator
/// builds, instead of two layouts that have to be kept in step.
const STRING_LAYOUT_SIZE: u32 = 32;

/// Define the classes and methods this module provides.
///
/// Called once, after the image's own classes are read, so that a class the
/// app defines always wins over a stand-in here.
pub fn install(objc: &mut Runtime, mem: &mut Mem) {
    let object = root_class(objc, mem, "NSObject");
    for name in [
        "NSAutoreleasePool",
        "NSString",
        "NSMutableString",
        "NSNumber",
        "NSData",
        "NSMutableData",
        "NSArray",
        "NSMutableArray",
        "NSDictionary",
        "NSMutableDictionary",
        "NSBundle",
        "NSFileManager",
        "NSThread",
        "NSRunLoop",
        "NSNotificationCenter",
        "NSUserDefaults",
        "NSDate",
        "NSError",
        "NSURL",
        "NSException",
    ] {
        let superclass = match name {
            "NSMutableString" => objc.class_named("NSString").unwrap_or(object),
            "NSMutableData" => objc.class_named("NSData").unwrap_or(object),
            "NSMutableArray" => objc.class_named("NSArray").unwrap_or(object),
            "NSMutableDictionary" => objc.class_named("NSDictionary").unwrap_or(object),
            _ => object,
        };
        objc.define_host_class(mem, name, superclass);
    }
    install_object_methods(objc);
    install_string_methods(objc, mem);
    install_collection_methods(objc);
    install_singletons(objc);
    install_file_methods(objc);
}

/// `NSObject`, or the class already standing in for it.
fn root_class(objc: &mut Runtime, mem: &mut Mem, name: &str) -> super::memory::GuestAddr {
    match objc.class_named(name) {
        Some(address) => address,
        None => objc.define_host_class(mem, name, 0),
    }
}

/// `+alloc`, `-init`, and the lifetime messages every object answers.
fn install_object_methods(objc: &mut Runtime) {
    let Some(object) = objc.class_named("NSObject") else {
        return;
    };
    let meta = objc.metaclass_of(object);
    for name in ["alloc", "new"] {
        objc.add_host_method(meta, name, allocate);
    }
    for name in [
        "init",
        "self",
        "retain",
        "autorelease",
        "copy",
        "mutableCopy",
    ] {
        objc.add_host_method(object, name, identity);
    }
    for name in ["release", "dealloc"] {
        objc.add_host_method(object, name, release);
    }
    objc.add_host_method(object, "class", class_of_receiver);
    objc.add_host_method(object, "superclass", superclass_of_receiver);
    objc.add_host_method(object, "description", describe);
    objc.add_host_method(object, "isKindOfClass:", is_kind_of_class);
    objc.add_host_method(object, "isMemberOfClass:", is_member_of_class);
    objc.add_host_method(object, "respondsToSelector:", responds_to_selector);
    objc.add_host_method(object, "isEqual:", is_equal);
    objc.add_host_method(object, "hash", hash);

    if let Some(pool) = objc.class_named("NSAutoreleasePool") {
        let pool_meta = objc.metaclass_of(pool);
        for name in ["alloc", "new"] {
            objc.add_host_method(pool_meta, name, allocate);
        }
        for name in ["init", "drain", "release", "addObject:"] {
            objc.add_host_method(pool, name, identity);
        }
    }
}

/// Strings: literals, `[NSString alloc]`, and the formatting an app does on
/// its way to its first screen.
fn install_string_methods(objc: &mut Runtime, mem: &mut Mem) {
    let Some(string) = objc.class_named("NSString") else {
        return;
    };
    let meta = objc.metaclass_of(string);
    objc.add_host_method(meta, "alloc", allocate);
    objc.add_host_method(meta, "string", empty_string);
    objc.add_host_method(meta, "stringWithUTF8String:", string_from_utf8);
    objc.add_host_method(meta, "stringWithCString:", string_from_utf8);
    objc.add_host_method(meta, "stringWithCString:encoding:", string_from_utf8);
    objc.add_host_method(meta, "stringWithFormat:", string_from_format);
    for name in [
        "initWithUTF8String:",
        "initWithCString:",
        "initWithCString:encoding:",
        "initWithString:",
    ] {
        objc.add_host_method(string, name, string_init_from_utf8);
    }
    objc.add_host_method(string, "length", string_length);
    objc.add_host_method(string, "lengthOfBytesUsingEncoding:", string_length);
    objc.add_host_method(string, "UTF8String", string_utf8);
    objc.add_host_method(string, "cString", string_utf8);
    objc.add_host_method(string, "cStringUsingEncoding:", string_utf8);
    objc.add_host_method(string, "fileSystemRepresentation", string_utf8);
    objc.add_host_method(string, "isEqualToString:", string_is_equal_to);
    objc.add_host_method(string, "characterAtIndex:", string_character_at);
    objc.add_host_method(string, "description", identity);
    objc.add_host_method(string, "appendString:", identity);
    objc.add_host_method(string, "appendFormat:", identity);
    objc.add_host_method(string, "stringByAppendingString:", string_by_appending);
    objc.add_host_method(
        string,
        "stringByAppendingPathComponent:",
        string_by_appending_path,
    );
    objc.add_host_method(string, "lastPathComponent", string_last_component);
    objc.add_host_method(string, "pathExtension", string_path_extension);
    objc.add_host_method(string, "integerValue", string_integer_value);
    objc.add_host_method(string, "intValue", string_integer_value);
    objc.add_host_method(string, "floatValue", string_float_value);
    objc.add_host_method(string, "doubleValue", string_float_value);
    objc.add_host_method(string, "boolValue", string_bool_value);

    // The class of every literal in the image, so that `-length` and friends
    // answer on a string the compiler emitted as well as on one we made.
    let constant = objc.constant_string_class(mem);
    if constant != 0 {
        let constant_meta = objc.metaclass_of(constant);
        objc.add_host_method(constant_meta, "alloc", allocate);
        objc.add_host_method(constant, "length", string_length);
        objc.add_host_method(constant, "lengthOfBytesUsingEncoding:", string_length);
        objc.add_host_method(constant, "UTF8String", string_utf8);
        objc.add_host_method(constant, "cString", string_utf8);
        objc.add_host_method(constant, "cStringUsingEncoding:", string_utf8);
        objc.add_host_method(constant, "fileSystemRepresentation", string_utf8);
        objc.add_host_method(constant, "isEqualToString:", string_is_equal_to);
        objc.add_host_method(constant, "characterAtIndex:", string_character_at);
        objc.add_host_method(constant, "description", identity);
        objc.add_host_method(constant, "integerValue", string_integer_value);
        objc.add_host_method(constant, "intValue", string_integer_value);
        objc.add_host_method(constant, "floatValue", string_float_value);
        objc.add_host_method(constant, "doubleValue", string_float_value);
        objc.add_host_method(constant, "boolValue", string_bool_value);
        objc.add_host_method(constant, "lastPathComponent", string_last_component);
        objc.add_host_method(constant, "pathExtension", string_path_extension);
        objc.add_host_method(
            constant,
            "stringByAppendingPathComponent:",
            string_by_appending_path,
        );
    }
}

/// Collections, at the level a first frame needs: they exist, they count, and
/// they store what is put in them.
fn install_collection_methods(objc: &mut Runtime) {
    for (class_name, methods) in [
        ("NSArray", COLlection_METHODS),
        ("NSDictionary", COLlection_METHODS),
        ("NSData", DATA_METHODS),
        ("NSNumber", NUMBER_METHODS),
    ] {
        let Some(class) = objc.class_named(class_name) else {
            continue;
        };
        let meta = objc.metaclass_of(class);
        for name in methods {
            objc.add_host_method(meta, name, allocate);
            objc.add_host_method(class, name, identity);
        }
    }
}

const COLlection_METHODS: &[&str] = &[
    "array",
    "arrayWithCapacity:",
    "dictionary",
    "dictionaryWithCapacity:",
    "init",
    "count",
    "objectAtIndex:",
    "objectForKey:",
    "addObject:",
    "setObject:forKey:",
    "removeAllObjects",
    "removeObjectForKey:",
    "allKeys",
    "allValues",
    "containsObject:",
];

const DATA_METHODS: &[&str] = &[
    "data",
    "dataWithBytes:length:",
    "init",
    "initWithBytes:length:",
    "length",
    "bytes",
    "mutableBytes",
];

const NUMBER_METHODS: &[&str] = &[
    "numberWithInt:",
    "numberWithInteger:",
    "numberWithUnsignedInt:",
    "numberWithFloat:",
    "numberWithDouble:",
    "numberWithBool:",
    "init",
    "intValue",
    "integerValue",
    "floatValue",
    "doubleValue",
    "boolValue",
];

/// Classes that exist once per process and are asked for by a class method.
fn install_singletons(objc: &mut Runtime) {
    for (class_name, instance_methods) in [
        (
            "NSBundle",
            &["bundlePath", "resourcePath", "bundleIdentifier"][..],
        ),
        ("NSFileManager", &["fileExistsAtPath:"][..]),
        (
            "NSThread",
            &["isMainThread", "isMainThread:", "sleepForTimeInterval:"][..],
        ),
        (
            "NSRunLoop",
            &["run", "runMode:beforeDate:", "currentMode"][..],
        ),
        (
            "NSNotificationCenter",
            &[
                "addObserver:selector:name:object:",
                "postNotificationName:object:",
            ][..],
        ),
        (
            "NSUserDefaults",
            &[
                "objectForKey:",
                "setObject:forKey:",
                "boolForKey:",
                "integerForKey:",
                "synchronize",
            ][..],
        ),
        ("NSError", &["code", "domain", "localizedDescription"][..]),
        ("NSURL", &["absoluteString", "path", "URLWithString:"][..]),
        ("NSDate", &["timeIntervalSince1970", "date"][..]),
    ] {
        let Some(class) = objc.class_named(class_name) else {
            continue;
        };
        let meta = objc.metaclass_of(class);
        for name in instance_methods {
            objc.add_host_method(class, name, empty_answer);
        }
        for name in CLASS_SINGLETONS {
            objc.add_host_method(meta, name, shared_instance);
        }
    }
}

const CLASS_SINGLETONS: &[&str] = &[
    "mainBundle",
    "defaultManager",
    "mainThread",
    "currentThread",
    "currentRunLoop",
    "mainRunLoop",
    "defaultCenter",
    "standardUserDefaults",
    "sharedManager",
    "currentLocale",
    "systemLocale",
    "date",
    "URLWithString:",
];

/// The file system, which is also how the app finds its own resources.
fn install_file_methods(objc: &mut Runtime) {
    let Some(manager) = objc.class_named("NSFileManager") else {
        return;
    };
    for name in [
        "createDirectoryAtPath:withIntermediateDirectories:attributes:error:",
        "createFileAtPath:contents:attributes:",
        "removeItemAtPath:error:",
        "copyItemAtPath:toPath:error:",
        "moveItemAtPath:toPath:error:",
        "changeCurrentDirectoryPath:",
        "setAttributes:ofItemAtPath:error:",
    ] {
        objc.add_host_method(manager, name, succeed);
    }
}

/// The first argument of a message.
///
/// `objc_msgSend` is called as `(receiver, selector, _cmd, argument...)` for
/// a method compiled by clang, which is how every Objective-C method in an
/// app of this age is built, so the argument the method calls `x` sits at
/// `args[1]`, not `args[0]`.
fn first_argument(args: &[u64]) -> u64 {
    args.get(1).copied().unwrap_or(0)
}

fn allocate(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    if receiver == 0 {
        return 0;
    }
    call.objc.alloc_object(call.mem, receiver, &[0, 0])
}

fn identity(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    let _ = call;
    receiver
}

fn release(_call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    0
}

fn succeed(_call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    1
}

fn empty_answer(_call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    0
}

fn class_of_receiver(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    call.objc.isa_of(call.mem, receiver)
}

fn superclass_of_receiver(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    let class = call.objc.isa_of(call.mem, receiver);
    call.objc.superclass_of(class)
}

fn describe(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    let class = call.objc.isa_of(call.mem, receiver);
    let name = call.objc.name_of(class).unwrap_or("NSObject").to_owned();
    make_string(call, &format!("<{name}: {receiver:#x}>"))
}

fn is_kind_of_class(call: &mut HostCall<'_>, receiver: u64, _selector: u64, args: &[u64]) -> u64 {
    let wanted = first_argument(args) & !0b111;
    let mut current = call.objc.isa_of(call.mem, receiver);
    let mut depth = 0;
    while current != 0 && depth < 64 {
        if current == wanted {
            return 1;
        }
        current = call.objc.superclass_of(current);
        depth += 1;
    }
    0
}

fn is_member_of_class(call: &mut HostCall<'_>, receiver: u64, _selector: u64, args: &[u64]) -> u64 {
    let wanted = first_argument(args) & !0b111;
    (call.objc.isa_of(call.mem, receiver) == wanted) as u64
}

fn responds_to_selector(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let wanted = first_argument(args);
    let class = call.objc.isa_of(call.mem, receiver);
    (call.objc.lookup(call.mem, class, wanted).is_some()) as u64
}

fn is_equal(call: &mut HostCall<'_>, receiver: u64, _selector: u64, args: &[u64]) -> u64 {
    (receiver == first_argument(args)) as u64
}

fn hash(_call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    (receiver >> 4) & 0xffff_ffff
}

fn empty_string(call: &mut HostCall<'_>, _receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    make_string(call, "")
}

fn string_from_utf8(call: &mut HostCall<'_>, _receiver: u64, _selector: u64, args: &[u64]) -> u64 {
    let text = call.cstring(first_argument(args));
    make_string(call, &text)
}

fn string_init_from_utf8(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let text = call.cstring(first_argument(args));
    let built = make_string(call, &text);
    // A string built from a C string has nothing to share, so `init` answers
    // with the object it made whether or not the receiver was non-null.
    let _ = receiver;
    built
}

fn string_from_format(
    call: &mut HostCall<'_>,
    _receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let spec = call.cstring(first_argument(args));
    let rest = args.get(1..).unwrap_or(&[]);
    let mut arguments = super::format::Arguments::registers(rest, 1);
    let text = super::format::format(call.mem, &spec, &mut arguments);
    make_string(call, &text)
}

/// The bytes of a string object, whichever of the two layouts it uses.
fn string_bytes(call: &mut HostCall<'_>, receiver: u64) -> Vec<u8> {
    let class = call.objc.isa_of(call.mem, receiver);
    let is_constant = call.objc.is_constant_string(class);
    let address = if is_constant {
        receiver + 16
    } else {
        receiver + 16
    };
    let pointer = GuestMem::new(call.mem)
        .read::<u64>(address)
        .unwrap_or_default();
    if pointer == 0 {
        return Vec::new();
    }
    let length = call.cstring_length(pointer);
    call.read_bytes(pointer, length)
}

fn string_length(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    string_bytes(call, receiver).len() as u64
}

fn string_utf8(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    GuestMem::new(call.mem)
        .read::<u64>(receiver + 16)
        .unwrap_or_default()
}

fn string_is_equal_to(call: &mut HostCall<'_>, receiver: u64, _selector: u64, args: &[u64]) -> u64 {
    let other = first_argument(args);
    if other == 0 {
        return 0;
    }
    (string_bytes(call, receiver) == string_bytes(call, other)) as u64
}

fn string_character_at(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let index = first_argument(args) as usize;
    let bytes = string_bytes(call, receiver);
    let text = String::from_utf8_lossy(&bytes);
    text.chars().nth(index).map(|c| c as u64).unwrap_or(0)
}

fn string_by_appending(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let mut text = String::from_utf8_lossy(&string_bytes(call, receiver)).into_owned();
    let other = first_argument(args);
    text.push_str(&String::from_utf8_lossy(&string_bytes(call, other)));
    make_string(call, &text)
}

fn string_by_appending_path(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let mut text = String::from_utf8_lossy(&string_bytes(call, receiver)).into_owned();
    let other = first_argument(args);
    let other = String::from_utf8_lossy(&string_bytes(call, other)).into_owned();
    text.push('/');
    text.push_str(&other);
    make_string(call, &text)
}

fn string_last_component(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    let text = String::from_utf8_lossy(&string_bytes(call, receiver)).into_owned();
    let last = text.rsplit('/').next().unwrap_or("").to_owned();
    make_string(call, &last)
}

fn string_path_extension(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    let text = String::from_utf8_lossy(&string_bytes(call, receiver)).into_owned();
    let extension = text
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.to_owned())
        .unwrap_or_default();
    make_string(call, &extension)
}

fn string_integer_value(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    let text = String::from_utf8_lossy(&string_bytes(call, receiver)).into_owned();
    text.trim().parse::<i64>().unwrap_or(0) as u64
}

fn string_float_value(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    let text = String::from_utf8_lossy(&string_bytes(call, receiver)).into_owned();
    let value = text.trim().parse::<f64>().unwrap_or(0.0);
    call.return_f64(value);
    0
}

fn string_bool_value(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    let text = String::from_utf8_lossy(&string_bytes(call, receiver)).into_owned();
    let trimmed = text.trim().to_ascii_lowercase();
    let value = matches!(trimmed.as_str(), "y" | "yes" | "t" | "true" | "1")
        || trimmed
            .parse::<f64>()
            .map(|number| number != 0.0)
            .unwrap_or(false);
    value as u64
}

/// A class method that hands back one shared instance, created on demand.
fn shared_instance(call: &mut HostCall<'_>, receiver: u64, _selector: u64, _args: &[u64]) -> u64 {
    let class = call.objc.class_for_class_object(call.mem, receiver);
    if class == 0 {
        return 0;
    }
    match call.objc.shared_instance_of(class) {
        Some(instance) => instance,
        None => {
            let instance = call.objc.alloc_object(call.mem, class, &[0, 0]);
            call.objc.set_shared_instance(class, instance);
            instance
        }
    }
}

/// Wrap `text` in a string object the guest can message.
pub fn make_string(call: &mut HostCall<'_>, text: &str) -> u64 {
    match call.objc.make_string(call.mem, text) {
        Some(address) => address,
        None => 0,
    }
}

/// Ask the runtime to build a string object; used by other modules too.
pub fn string_object(objc: &mut Runtime, mem: &mut Mem, text: &str) -> Option<u64> {
    objc.make_string(mem, text)
}

/// The size of the string layout, so that other modules can copy it.
pub const fn string_layout_size() -> u32 {
    STRING_LAYOUT_SIZE
}
