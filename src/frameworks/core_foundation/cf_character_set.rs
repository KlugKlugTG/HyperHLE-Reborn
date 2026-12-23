/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Toll-free bridged CFCharacterSet operations.

use super::cf_allocator::CFAllocatorRef;
use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::foundation::NSRange;
use crate::objc::{id, msg, msg_class, nil, retain};
use crate::Environment;

fn CFCharacterSetAddCharactersInRange(env: &mut Environment, set: id, range: NSRange) -> () {
    msg![env; set addCharactersInRange:range]
}

fn CFCharacterSetRemoveCharactersInRange(env: &mut Environment, set: id, range: NSRange) -> () {
    msg![env; set removeCharactersInRange:range]
}

fn CFCharacterSetAddCharactersInString(env: &mut Environment, set: id, string: id) -> () {
    msg![env; set addCharactersInString:string]
}

fn CFCharacterSetRemoveCharactersInString(env: &mut Environment, set: id, string: id) -> () {
    msg![env; set removeCharactersInString:string]
}

fn CFCharacterSetIntersect(env: &mut Environment, set: id, other: id) -> () {
    msg![env; set intersectWithCharacterSet:other]
}

fn CFCharacterSetUnion(env: &mut Environment, set: id, other: id) -> () {
    msg![env; set unionWithCharacterSet:other]
}

fn CFCharacterSetInvert(env: &mut Environment, set: id) -> () {
    msg![env; set invert]
}

fn CFCharacterSetCreateInvertedSet(env: &mut Environment, _allocator: CFAllocatorRef, set: id) -> id {
    let inverted: id = msg![env; set invertedSet];
    retain(env, inverted)
}

fn CFCharacterSetCreateMutableCopy(env: &mut Environment, _allocator: CFAllocatorRef, set: id) -> id {
    msg![env; set mutableCopy]
}

fn CFCharacterSetHasMemberInPlane(env: &mut Environment, set: id, plane: u8) -> bool {
    msg![env; set hasMemberInPlane:plane]
}

fn CFCharacterSetIsLongCharacterMember(env: &mut Environment, set: id, character: u32) -> bool {
    u16::try_from(character).is_ok_and(|unit| msg![env; set characterIsMember:unit])
}

fn CFCharacterSetIsSupersetOfSet(env: &mut Environment, set: id, other: id) -> bool {
    msg![env; set isSupersetOfSet:other]
}

fn CFCharacterSetCreateMutable(env: &mut Environment, _allocator: CFAllocatorRef) -> id {
    msg_class![env; NSMutableCharacterSet new]
}

fn CFCharacterSetCreateWithCharactersInString(env: &mut Environment, _allocator: CFAllocatorRef, string: id) -> id {
    let set: id = msg_class![env; NSCharacterSet characterSetWithCharactersInString:string];
    retain(env, set)
}

fn CFCharacterSetCreateWithCharactersInRange(env: &mut Environment, _allocator: CFAllocatorRef, range: NSRange) -> id {
    let set: id = msg_class![env; NSCharacterSet characterSetWithRange:range];
    retain(env, set)
}

fn CFCharacterSetGetPredefined(env: &mut Environment, kind: i32) -> id {
    let selector = match kind {
        1 => "controlCharacterSet",
        2 => "whitespaceCharacterSet",
        3 => "whitespaceAndNewlineCharacterSet",
        4 => "decimalDigitCharacterSet",
        5 => "letterCharacterSet",
        6 => "lowercaseLetterCharacterSet",
        7 => "uppercaseLetterCharacterSet",
        8 => "nonBaseCharacterSet",
        9 => "decomposableCharacterSet",
        10 => "alphanumericCharacterSet",
        11 => "punctuationCharacterSet",
        12 => "illegalCharacterSet",
        13 => "capitalizedLetterCharacterSet",
        14 => "symbolCharacterSet",
        15 => "newlineCharacterSet",
        _ => return nil,
    };
    if let Some(&set) = env.framework_state.core_foundation.predefined_character_sets.get(&kind) {
        return set;
    }
    let class = env.objc.get_known_class("NSCharacterSet", &mut env.mem);
    let selector = env.objc.lookup_selector_or_register(selector, &mut env.mem);
    let set: id = crate::objc::msg_send(env, (class, selector));
    retain(env, set);
    env.framework_state.core_foundation.predefined_character_sets.insert(kind, set);
    set
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CFCharacterSetAddCharactersInRange(_, _)),
    export_c_func!(CFCharacterSetRemoveCharactersInRange(_, _)),
    export_c_func!(CFCharacterSetAddCharactersInString(_, _)),
    export_c_func!(CFCharacterSetRemoveCharactersInString(_, _)),
    export_c_func!(CFCharacterSetIntersect(_, _)),
    export_c_func!(CFCharacterSetUnion(_, _)),
    export_c_func!(CFCharacterSetInvert(_)),
    export_c_func!(CFCharacterSetCreateInvertedSet(_, _)),
    export_c_func!(CFCharacterSetCreateMutableCopy(_, _)),
    export_c_func!(CFCharacterSetHasMemberInPlane(_, _)),
    export_c_func!(CFCharacterSetIsLongCharacterMember(_, _)),
    export_c_func!(CFCharacterSetIsSupersetOfSet(_, _)),
    export_c_func!(CFCharacterSetCreateMutable(_)),
    export_c_func!(CFCharacterSetCreateWithCharactersInString(_, _)),
    export_c_func!(CFCharacterSetCreateWithCharactersInRange(_, _)),
    export_c_func!(CFCharacterSetGetPredefined(_)),
];
