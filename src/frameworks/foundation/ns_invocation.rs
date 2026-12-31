/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSInvocation` and `NSMethodSignature`.

use crate::abi::{extend_stack_for_args, write_next_arg};
use crate::cpu::Cpu;
use crate::frameworks::foundation::{ns_string, NSGetSizeAndAlignment, NSInteger, NSUInteger};
use crate::libc::string::strdup;
use crate::mem::{guest_size_of, ConstPtr, GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, objc_exception_throw, objc_msgSend,
    objc_msgSend_stret_from_host, release, retain, ClassExports, HostObject, NSZonePtr, SEL,
};
use crate::Environment;

// =========================================================================
// MARK: - NSMethodSignature Host Object
// =========================================================================

#[derive(Default)]
struct NSMethodSignatureHostObject {
    return_type: String,
    argument_types: Vec<String>,
    // Кэшированные указатели на строки в памяти гостя для возврата через методы
    return_type_ptr: Option<MutPtr<u8>>,
    argument_type_ptrs: Vec<Option<MutPtr<u8>>>,
}
impl HostObject for NSMethodSignatureHostObject {}

// =========================================================================
// MARK: - NSInvocation Host Object
// =========================================================================

#[derive(Default)]
struct NSInvocationHostObject {
    /// `NSMethodSignature *`
    sig: id,
    /// Строки типов аргументов, полученные из `sig` во время создания
    argument_types: Vec<String>,
    /// Size in bytes of each argument.
    argument_sizes: Vec<GuestUSize>,
    target: id,
    selector: Option<SEL>,
    /// Выделенный буфер для каждого аргумента. Option указывает, был ли
    //аргумент задан через `setArgument:atIndex:`
    arguments: Vec<Option<MutVoidPtr>>,
    arguments_retained: bool,
    /// Объекты, удержанные через `retainArguments`
    retained_objects: Vec<id>,
    /// Копии C-строк, созданные через `retainArguments`
    copied_strings: Vec<MutPtr<u8>>,
    /// The value the invoked method returned, or that `setReturnValue:` set.
    /// Read by `getReturnValue:`.
    return_value: Vec<u8>,
}
impl HostObject for NSInvocationHostObject {}

/// Apple: "This method raises `NSInvalidArgumentException` if `index` is
/// greater than the actual number of arguments for the selector."
/// <https://developer.apple.com/documentation/foundation/nsinvocation/1437834-setargument>
fn raise_out_of_bounds(env: &mut Environment, method: &str, index: NSInteger, count: usize) {
    let reason = format!(
        "*** -[NSInvocation {method}]: index ({index}) out of bounds [-1, {}]",
        count as i64 - 1
    );
    let name = ns_string::get_static_str(env, "NSInvalidArgumentException");
    let reason = ns_string::from_rust_string(env, reason);
    autorelease(env, reason);
    let exception: id = msg_class![env; NSException exceptionWithName:name
                                                  reason:reason userInfo:nil];
    objc_exception_throw(env, exception);
}

/// Type encoding without `const`, `in`, `oneway` etc.
fn unqualified_type(encoding: &str) -> &str {
    encoding.trim_start_matches(|c| "rnNoORV".contains(c))
}

fn type_size(env: &mut Environment, encoding: ConstPtr<u8>) -> GuestUSize {
    let size_ptr: MutPtr<NSUInteger> = env.mem.alloc_and_write(0);
    NSGetSizeAndAlignment(env, encoding, size_ptr, Ptr::null());
    let size = env.mem.read(size_ptr);
    env.mem.free(size_ptr.cast());
    size
}

/// Convert an argument to the words it is passed in.
///
/// Integers smaller than a word are extended by the caller, everything else is
/// padded to whole words.
///
/// Source: "ARMv6 Function Calling Conventions",
/// <https://developer.apple.com/library/archive/documentation/Xcode/Conceptual/iPhoneOSABIReference/Articles/ARMv6FunctionCallingConventions.html>
fn argument_words(encoding: &str, value: &[u8]) -> Vec<u32> {
    match (unqualified_type(encoding).as_bytes().first(), value) {
        (Some(b'c'), &[byte, ..]) => vec![byte as i8 as u32],
        (Some(b's'), &[low, high, ..]) => vec![i16::from_le_bytes([low, high]) as u32],
        _ => value
            .chunks(4)
            .map(|chunk| {
                let mut word = [0; 4];
                word[..chunk.len()].copy_from_slice(chunk);
                u32::from_le_bytes(word)
            })
            .collect(),
    }
}

/// Whether a return value of this type is written through a hidden pointer.
fn returns_via_pointer(encoding: &str, size: GuestUSize) -> bool {
    unqualified_type(encoding).starts_with(['{', '(', '[']) && size > 4
}

/// Make the `NSInvocation` for a message that `objc_msgSend` has no method for.
/// `word` returns the words that were passed, starting with the receiver.
pub fn new_for_message(
    env: &mut Environment,
    signature: id,
    receiver: id,
    selector: SEL,
    word: impl Fn(&Environment, usize) -> u32,
) -> id {
    let invocation: id = msg_class![env; NSInvocation invocationWithMethodSignature:signature];
    () = msg![env; invocation setTarget:receiver];
    () = msg![env; invocation setSelector:selector];
    let sizes = env
        .objc
        .borrow::<NSInvocationHostObject>(invocation)
        .argument_sizes
        .clone();
    let mut next_word = 2;
    for (index, &size) in sizes.iter().enumerate().skip(2) {
        let words = size.div_ceil(4);
        let buffer: MutPtr<u32> = env.mem.alloc(words * 4).cast();
        for i in 0..words {
            let value = word(env, next_word);
            env.mem.write(buffer + i, value);
            next_word += 1;
        }
        let index = index as NSInteger;
        () = msg![env; invocation setArgument:(buffer.cast_void()) atIndex:index];
        env.mem.free(buffer.cast());
    }
    invocation
}

/// The bytes of an invocation's return value.
pub fn return_value(env: &mut Environment, invocation: id) -> Vec<u8> {
    let sig = env.objc.borrow::<NSInvocationHostObject>(invocation).sig;
    let len: NSUInteger = msg![env; sig methodReturnLength];
    let host = env.objc.borrow::<NSInvocationHostObject>(invocation);
    let mut value = host.return_value.clone();
    value.resize(len as usize, 0);
    value
}

/// An invocation's return value as it is returned in registers.
pub fn return_words(env: &mut Environment, invocation: id) -> [u32; 2] {
    let value = return_value(env, invocation);
    let sig = env.objc.borrow::<NSInvocationHostObject>(invocation).sig;
    let host = env.objc.borrow::<NSMethodSignatureHostObject>(sig);
    let mut words = argument_words(&host.return_type, &value);
    words.resize(2, 0);
    [words[0], words[1]]
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// =========================================================================
// MARK: - NSMethodSignature
// =========================================================================

@implementation NSMethodSignature: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSMethodSignatureHostObject {
        return_type: String::from("v"),
        argument_types: vec![String::from("@"), String::from(":")], // self, _cmd
        return_type_ptr: None,
        argument_type_ptrs: vec![None, None],
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)signatureWithObjCTypes:(MutVoidPtr)_types {
    let sig: id = msg_class![env; NSMethodSignature alloc];
    let sig: id = msg![env; sig init];

    if !_types.is_null() {
        // ИСПРАВЛЕНИЕ E0308: Приводим Ptr<c_void> к Ptr<u8> через .cast()
        let types_str = env.mem.cstr_at_utf8(_types.cast_const().cast()).unwrap_or("");
        let mut parsed_types = Vec::new();
        let mut chars = types_str.chars().peekable();

        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() {
                chars.next(); // Игнорируем размеры и смещения
                continue;
            }

            let mut current_type = String::new();

            // Читаем модификаторы (const, in, inout, out, bycopy, byref,
            // oneway) и указатели
            while let Some(&m) = chars.peek() {
                if "rnNoORV^".contains(m) {
                    current_type.push(chars.next().unwrap());
                } else {
                    break;
                }
            }

            // Читаем основной тип (включая структуры, массивы и объединения)
            if let Some(c) = chars.next() {
                current_type.push(c);
                if c == '@' {
                    // Block (`@?`) or object with a class name (`@"NSData"`)
                    if chars.peek() == Some(&'?') {
                        current_type.push(chars.next().unwrap());
                    } else if chars.peek() == Some(&'"') {
                        current_type.push(chars.next().unwrap());
                        for sc in chars.by_ref() {
                            current_type.push(sc);
                            if sc == '"' { break; }
                        }
                    }
                } else if c == '{' || c == '[' || c == '(' {
                    let (open, close) = match c {
                        '{' => ('{', '}'),
                        '[' => ('[', ']'),
                        '(' => ('(', ')'),
                        _ => unreachable!()
                    };
                    let mut depth = 1;
                    for sc in chars.by_ref() {
                        current_type.push(sc);
                        if sc == open { depth += 1; }
                        else if sc == close {
                            depth -= 1;
                            if depth == 0 { break; }
                        }
                    }
                } else if c == '"' {
                    // Обработка именованных полей в структурах
                    for sc in chars.by_ref() {
                        current_type.push(sc);
                        if sc == '"' { break; }
                    }
                }
            }

            if !current_type.is_empty() {
                parsed_types.push(current_type);
            }
        }

        if !parsed_types.is_empty() {
            let host = env.objc.borrow_mut::<NSMethodSignatureHostObject>(sig);
            host.return_type = parsed_types.remove(0);
            host.argument_type_ptrs = vec![None; parsed_types.len()];
            host.argument_types = parsed_types;
            host.return_type_ptr = None;
        }
    }

    autorelease(env, sig)
}

- (id)init {
    this
}

- (NSUInteger)numberOfArguments {
    env.objc.borrow::<NSMethodSignatureHostObject>(this).argument_types.len() as NSUInteger
}

- (())_touchHLE_setNumberOfArguments:(NSUInteger)count {
    let host = env.objc.borrow_mut::<NSMethodSignatureHostObject>(this);
    let count_usize = count as usize;
    host.argument_types.resize(count_usize, String::from("@"));
    host.argument_type_ptrs.resize(count_usize, None);
}

- (crate::mem::ConstPtr<std::ffi::c_char>)methodReturnType {
    let host = env.objc.borrow_mut::<NSMethodSignatureHostObject>(this);
    if host.return_type_ptr.is_none() {
        let bytes = host.return_type.as_bytes();
        let ptr: crate::mem::MutPtr<u8> = env.mem.alloc(bytes.len() as u32 + 1).cast();
        for (i, &b) in bytes.iter().enumerate() {
            // ИСПРАВЛЕНИЕ E0599: Используем оператор сложения (ptr + i) вместо
            // .offset()
            env.mem.write(ptr + (i as u32), b);
        }
        env.mem.write(ptr + (bytes.len() as u32), 0u8);
        host.return_type_ptr = Some(ptr);
    }
    host.return_type_ptr.unwrap().cast_const().cast()
}

- (crate::mem::ConstPtr<std::ffi::c_char>)getArgumentTypeAtIndex:(NSUInteger)_index {
    let host = env.objc.borrow_mut::<NSMethodSignatureHostObject>(this);
    let idx = _index as usize;

    if idx < host.argument_types.len() {
        if host.argument_type_ptrs[idx].is_none() {
            let bytes = host.argument_types[idx].as_bytes();
            let ptr: crate::mem::MutPtr<u8> = env.mem.alloc(bytes.len() as u32 + 1).cast();
            for (i, &b) in bytes.iter().enumerate() {
                // ИСПРАВЛЕНИЕ E0599: Используем ptr + i
                env.mem.write(ptr + (i as u32), b);
            }
            env.mem.write(ptr + (bytes.len() as u32), 0u8);
            host.argument_type_ptrs[idx] = Some(ptr);
        }
        host.argument_type_ptrs[idx].unwrap().cast_const().cast()
    } else {
        // Fallback на случай выхода за границы
        let ptr: crate::mem::MutPtr<u8> = env.mem.alloc(2).cast();
        // ИСПРАВЛЕНИЕ E0599: Используем ptr и ptr + 1
        env.mem.write(ptr, b'@');
        env.mem.write(ptr + 1u32, 0);
        ptr.cast_const().cast()
    }
}

- (NSUInteger)methodReturnLength {
    let ret_type_ptr: crate::mem::ConstPtr<std::ffi::c_char> = msg![env; this methodReturnType];
    if ret_type_ptr.is_null() {
        return 0;
    }

    let ret_type_str = env.mem.cstr_at_utf8(ret_type_ptr.cast()).unwrap_or("");
    let core_type = ret_type_str.trim_start_matches(|c| "rnNoORV".contains(c));

    match core_type.chars().next() {
        Some('v') => 0,
        Some('c') | Some('C') | Some('B') => 1,
        Some('s') | Some('S') => 2,
        Some('i') | Some('I') | Some('l') | Some('L') | Some('f') => 4,
        Some('q') | Some('Q') | Some('d') => 8,
        Some('@') | Some('#') | Some('*') | Some('^') | Some(':') | Some('?') => 4,
        Some('{' | '(' | '[') => type_size(env, ret_type_ptr.cast()),
        _ => {
            log!("Warning: methodReturnLength unknown type '{}', returning 4", core_type);
            4
        }
    }
}

- (())dealloc {
    {
        let host = env.objc.borrow::<NSMethodSignatureHostObject>(this);
        if let Some(ptr) = host.return_type_ptr {
            env.mem.free(ptr.cast());
        }
        for ptr in host.argument_type_ptrs.iter().flatten() {
            env.mem.free(ptr.cast());
        }
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

@end

// =========================================================================
// MARK: - NSInvocation
// =========================================================================

@implementation NSInvocation: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSInvocationHostObject {
        sig: nil,
        argument_types: Vec::new(),
        argument_sizes: Vec::new(),
        target: nil,
        selector: None,
        arguments: Vec::new(),
        arguments_retained: false,
        retained_objects: Vec::new(),
        copied_strings: Vec::new(),
        return_value: Vec::new(),
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)invocationWithMethodSignature:(id)sig {
    retain(env, sig);
    let num_of_args: NSUInteger = msg![env; sig numberOfArguments];
    let mut argument_types: Vec<String> = Vec::with_capacity(num_of_args as usize);
    let mut argument_sizes = Vec::with_capacity(num_of_args as usize);

    for i in 0..num_of_args {
        let type_ptr: ConstPtr<u8> = msg![env; sig getArgumentTypeAtIndex:i];
        argument_types.push(env.mem.cstr_at_utf8(type_ptr).unwrap().to_string());
        // A size of 0 is an incomplete encoding: pass such arguments as words.
        let size = match type_size(env, type_ptr) {
            0 => guest_size_of::<u32>(),
            size => size,
        };
        argument_sizes.push(size);
    }

    let host_object = Box::new(NSInvocationHostObject {
        sig,
        argument_types,
        argument_sizes,
        target: nil,
        selector: None,
        arguments: vec![None; num_of_args as usize],
        arguments_retained: false,
        retained_objects: Vec::new(),
        copied_strings: Vec::new(),
        return_value: Vec::new(),
    });
    let res = env.objc.alloc_object(this, host_object, &mut env.mem);
    autorelease(env, res)
}

- (id)init {
    this
}

- (id)methodSignature {
    env.objc.borrow::<NSInvocationHostObject>(this).sig
}

- (id)target {
    env.objc.borrow::<NSInvocationHostObject>(this).target
}

- (())setTarget:(id)target {
    let old_target = env.objc.borrow::<NSInvocationHostObject>(this).target;
    let arguments_retained = env.objc.borrow::<NSInvocationHostObject>(this).arguments_retained;
    env.objc.borrow_mut::<NSInvocationHostObject>(this).target = target;
    if arguments_retained {
        retain(env, target);
        release(env, old_target);
    }
}

- (SEL)selector {
    env.objc.borrow::<NSInvocationHostObject>(this).selector.unwrap_or(SEL::null())
}

- (())setSelector:(SEL)selector {
    env.objc.borrow_mut::<NSInvocationHostObject>(this).selector = Some(selector);
}

- (bool)argumentsRetained {
    env.objc.borrow::<NSInvocationHostObject>(this).arguments_retained
}

- (())retainArguments {
    if env.objc.borrow::<NSInvocationHostObject>(this).arguments_retained {
        return;
    }

    let target = env.objc.borrow::<NSInvocationHostObject>(this).target;
    retain(env, target);

    let mut retained_objects: Vec<id> = Vec::new();
    let mut copied_strings: Vec<MutPtr<u8>> = Vec::new();

    let num_of_args = env.objc.borrow::<NSInvocationHostObject>(this).argument_types.len();
    for i in 2..num_of_args {
        let host = env.objc.borrow::<NSInvocationHostObject>(this);
        let Some(arg_loc) = host.arguments[i] else { continue };
        let arg_type = unqualified_type(&host.argument_types[i]).to_string();
        match arg_type.as_str() {
            "@?" => {
                // Blocks live on the stack until they are copied.
                let block: id = env.mem.read(arg_loc.cast().cast_const());
                let block: id = msg![env; block copy];
                env.mem.write(arg_loc.cast(), block);
                retained_objects.push(block);
            }
            _ if arg_type.starts_with('@') => {
                let obj: id = env.mem.read(arg_loc.cast().cast_const());
                retain(env, obj);
                retained_objects.push(obj);
            }
            "*" => {
                let str: MutPtr<u8> = env.mem.read(arg_loc.cast().cast_const());
                let str_copy = strdup(env, str.cast_const());
                env.mem.write(arg_loc.cast(), str_copy);
                copied_strings.push(str_copy);
            }
            _ => {}
        }
    }

    let host = env.objc.borrow_mut::<NSInvocationHostObject>(this);
    host.retained_objects = retained_objects;
    host.copied_strings = copied_strings;
    host.arguments_retained = true;
}

// https://developer.apple.com/documentation/foundation/nsinvocation
// Indices 0 and 1 are the hidden arguments self and _cmd.
- (())getArgument:(MutVoidPtr)buffer atIndex:(NSInteger)index {
    let host = env.objc.borrow::<NSInvocationHostObject>(this);
    match index {
        0 => {
            let target = host.target;
            env.mem.write(buffer.cast(), target);
        }
        1 => {
            let selector = host.selector.unwrap_or(SEL::null());
            env.mem.write(buffer.cast(), selector);
        }
        _ => {
            let index = index as usize;
            let Some(&arg_loc) = host.arguments.get(index) else {
                let count = host.arguments.len();
                raise_out_of_bounds(env, "getArgument:atIndex:", index as NSInteger, count);
                return;
            };
            let Some(arg_loc) = arg_loc else {
                return;
            };
            let size = host.argument_sizes[index];
            env.mem.memmove(buffer, arg_loc.cast_const(), size);
        }
    }
}

- (())setArgument:(MutVoidPtr)arg_loc atIndex:(NSInteger)idx {
    match idx {
        0 => {
            let target: id = env.mem.read(arg_loc.cast().cast_const());
            () = msg![env; this setTarget:target];
            return;
        }
        1 => {
            let selector: SEL = env.mem.read(arg_loc.cast().cast_const());
            () = msg![env; this setSelector:selector];
            return;
        }
        _ => (),
    }

    let idx = idx as usize;
    let host = env.objc.borrow::<NSInvocationHostObject>(this);
    let arguments_retained = host.arguments_retained;
    if idx >= host.arguments.len() {
        let count = host.arguments.len();
        raise_out_of_bounds(env, "setArgument:atIndex:", idx as NSInteger, count);
        return;
    }
    let prev_arg = host.arguments[idx];
    let size = host.argument_sizes[idx];
    let arg_type = unqualified_type(&host.argument_types[idx]).to_string();

    let new: MutVoidPtr = env.mem.alloc(size);
    env.mem.memmove(new, arg_loc.cast_const(), size);

    // Retain the new value before releasing the old one: they can be the same.
    if arguments_retained {
        if arg_type.starts_with('@') {
            let arg: id = env.mem.read(new.cast().cast_const());
            let arg: id = if arg_type == "@?" {
                msg![env; arg copy]
            } else {
                retain(env, arg)
            };
            env.mem.write(new.cast(), arg);
            env.objc
                .borrow_mut::<NSInvocationHostObject>(this)
                .retained_objects
                .push(arg);
        } else if arg_type == "*" {
            let arg: MutPtr<u8> = env.mem.read(new.cast().cast_const());
            let copy = strdup(env, arg.cast_const());
            env.mem.write(new.cast(), copy);
            env.objc
                .borrow_mut::<NSInvocationHostObject>(this)
                .copied_strings
                .push(copy);
        }
    }

    env.objc.borrow_mut::<NSInvocationHostObject>(this).arguments[idx] = Some(new);

    let Some(prev_buf) = prev_arg else {
        return;
    };
    if arguments_retained {
        if arg_type.starts_with('@') {
            let old: id = env.mem.read(prev_buf.cast().cast_const());
            let retained = &mut env
                .objc
                .borrow_mut::<NSInvocationHostObject>(this)
                .retained_objects;
            if let Some(found) = retained.iter().position(|&obj| obj == old) {
                retained.swap_remove(found);
                release(env, old);
            }
        } else if arg_type == "*" {
            let old: MutPtr<u8> = env.mem.read(prev_buf.cast().cast_const());
            let copied = &mut env
                .objc
                .borrow_mut::<NSInvocationHostObject>(this)
                .copied_strings;
            if let Some(found) = copied.iter().position(|&str| str == old) {
                copied.swap_remove(found);
                env.mem.free(old.cast());
            }
        }
    }
    env.mem.free(prev_buf);
}

- (())invokeWithTarget:(id)target {
    () = msg![env; this setTarget:target];
    () = msg![env; this invoke];
}

- (())invoke {
    let selector_opt = env.objc.borrow::<NSInvocationHostObject>(this).selector;
    if selector_opt.is_none() {
        log!("Warning: NSInvocation invoked without a selector!");
        return;
    }

    let arguments: &Vec<Option<MutVoidPtr>> = env.objc.borrow::<NSInvocationHostObject>(this).arguments.as_ref();
    let set_count = arguments.iter().flatten().count();
    let all_count = arguments.len();

    if set_count + 2 != all_count && all_count >= 2 {
        log!("Warning: NSInvocation invoked without all arguments set");
    }

    let sig = env.objc.borrow::<NSInvocationHostObject>(this).sig;
    let ret_type: ConstPtr<u8> = msg![env; sig methodReturnType];
    let return_buffer: Option<(MutVoidPtr, GuestUSize)> = if ret_type.is_null() {
        None
    } else {
        let size = type_size(env, ret_type);
        let encoding = env.mem.cstr_at_utf8(ret_type).unwrap_or("");
        returns_via_pointer(encoding, size).then(|| (env.mem.alloc(size), size))
    };

    let host = env.objc.borrow::<NSInvocationHostObject>(this);
    let target = host.target;
    let selector = host.selector.unwrap();
    let mut words: Vec<u32> = Vec::new();
    if let Some((buffer, _)) = return_buffer {
        words.push(buffer.to_bits());
    }
    words.push(target.to_bits());
    words.push(selector.to_bits());
    for i in 2..host.arguments.len() {
        let size = host.argument_sizes[i];
        // An argument that was never set still takes up its place.
        let value = match host.arguments[i] {
            Some(ptr) => env.mem.bytes_at(ptr.cast().cast_const(), size).to_vec(),
            None => vec![0; size as usize],
        };
        words.extend(argument_words(&host.argument_types[i], &value));
    }

    let regs = env.cpu.regs_mut();
    let old_sp = extend_stack_for_args(words.len(), regs);
    let mut reg_offset = 0;
    for word in words {
        write_next_arg::<u32>(&mut reg_offset, regs, &mut env.mem, word);
    }

    // The return value is needed right after the call, so this must not count
    // as a direct guest call: objc_msgSend tail-calls guest methods for those,
    // and would come back before the method ran.
    let previous_origin = env.replace_direct_guest_call(false);
    if let Some((buffer, _)) = return_buffer {
        objc_msgSend_stret_from_host(env, buffer, target, selector);
    } else {
        objc_msgSend(env, target, selector);
    }
    env.replace_direct_guest_call(previous_origin);

    let regs = env.cpu.regs_mut();
    let result = [regs[0], regs[1]];
    regs[Cpu::SP] = old_sp;
    let return_value = if let Some((buffer, size)) = return_buffer {
        let bytes = env.mem.bytes_at(buffer.cast().cast_const(), size).to_vec();
        env.mem.free(buffer);
        bytes
    } else {
        result.iter().flat_map(|word| word.to_le_bytes()).collect()
    };
    env.objc.borrow_mut::<NSInvocationHostObject>(this).return_value = return_value;
}

- (())getReturnValue:(MutVoidPtr)buffer {
    if buffer.is_null() {
        return;
    }
    let bytes = return_value(env, this);
    env.mem.bytes_at_mut(buffer.cast(), bytes.len() as GuestUSize).copy_from_slice(&bytes);
}

- (())setReturnValue:(MutVoidPtr)buffer {
    if buffer.is_null() {
        return;
    }
    let sig = env.objc.borrow::<NSInvocationHostObject>(this).sig;
    let len: NSUInteger = msg![env; sig methodReturnLength];
    let bytes = env.mem.bytes_at(buffer.cast().cast_const(), len).to_vec();
    env.objc.borrow_mut::<NSInvocationHostObject>(this).return_value = bytes;
}

- (())dealloc {
    let &NSInvocationHostObject { sig, target, arguments_retained, .. } = env.objc.borrow::<NSInvocationHostObject>(this);
    release(env, sig);

    if arguments_retained {
        release(env, target);
        let retained_objects = std::mem::take(
            &mut env.objc.borrow_mut::<NSInvocationHostObject>(this).retained_objects
        );
        for obj in retained_objects {
            release(env, obj);
        }
        let copied_strings = std::mem::take(
            &mut env.objc.borrow_mut::<NSInvocationHostObject>(this).copied_strings
        );
        for s in copied_strings {
            env.mem.free(s.cast());
        }
    } else {
        assert!(env.objc.borrow::<NSInvocationHostObject>(this).retained_objects.is_empty());
        assert!(env.objc.borrow::<NSInvocationHostObject>(this).copied_strings.is_empty());
    }

    for ptr in env.objc.borrow::<NSInvocationHostObject>(this).arguments.iter().flatten() {
        env.mem.free(ptr.cast());
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

@end

};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_passed_as_extended_words() {
        assert_eq!(argument_words("c", &[0xff]), [0xffff_ffff]);
        assert_eq!(argument_words("C", &[0xff]), [0xff]);
        assert_eq!(argument_words("B", &[1]), [1]);
        assert_eq!(argument_words("s", &[0xfe, 0xff]), [0xffff_fffe]);
        assert_eq!(argument_words("S", &[0xfe, 0xff]), [0xfffe]);
        assert_eq!(argument_words("d", &1.0f64.to_le_bytes()), [0, 0x3ff0_0000]);
        assert_eq!(
            argument_words("r{CGPoint=ff}", &[1, 0, 0, 0, 2, 0, 0, 0]),
            [1, 2]
        );
    }

    #[test]
    fn only_large_aggregates_are_returned_via_a_pointer() {
        assert!(returns_via_pointer("{CGPoint=ff}", 8));
        assert!(!returns_via_pointer("{Small=ss}", 4));
        assert!(!returns_via_pointer("d", 8));
        assert!(!returns_via_pointer("@", 4));
    }
}
