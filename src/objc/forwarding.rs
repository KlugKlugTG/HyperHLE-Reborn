/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! What happens to messages that an object has no method for.
//!
//! Resources:
//! - Apple's [Objective-C Runtime Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/ObjCRuntimeGuide/Articles/ocrtForwarding.html),
//!   "Dynamic Method Resolution" and "Message Forwarding"
//! - [`-[NSObject forwardingTargetForSelector:]`](https://developer.apple.com/documentation/objectivec/nsobject/1418855-forwardingtargetforselector)

use super::messages::{ensure_class_initialized, objc_msgSend, objc_msgSend_stret};
use super::{id, msg, nil, Class, ClassHostObject, ObjC, IMP, SEL};
use crate::cpu::Cpu;
use crate::frameworks::foundation::ns_invocation;
use crate::mem::{GuestUSize, MutPtr, MutVoidPtr, Ptr};
use crate::Environment;
use std::any::TypeId;

impl ObjC {
    /// Whether a class has a method that isn't the root classes' default one.
    fn class_overrides_root_method(&self, class: Class, sel_name: &str) -> bool {
        let Some(sel) = self.lookup_selector(sel_name) else {
            return false;
        };
        let mut class = class;
        while class != nil {
            let Some(host) = self
                .get_host_object(class)
                .and_then(|host| host.as_any().downcast_ref::<ClassHostObject>())
            else {
                return false;
            };
            if let Some(imp) = host.methods.get(&sel) {
                let is_default = matches!(imp, IMP::Host(_))
                    && matches!(host.name.as_str(), "NSObject" | "NSProxy");
                return !is_default;
            }
            class = host.superclass;
        }
        false
    }
}

/// Let a class provide a method for a selector at run time, with
/// `+resolveInstanceMethod:` or `+resolveClassMethod:`. Returns whether it did.
///
/// `class` is the class to look for the method on: for a message to a class,
/// that's the metaclass.
pub fn resolve_method(env: &mut Environment, class: Class, selector: SEL) -> bool {
    let Some(host) = env
        .objc
        .get_host_object(class)
        .and_then(|host| host.as_any().downcast_ref::<ClassHostObject>())
    else {
        return false;
    };
    let (receiver, resolver) = if host.is_metaclass {
        let name = host.name.clone();
        let Some(class) = env.objc.get_class(&name, false, &env.mem) else {
            return false;
        };
        (class, "resolveClassMethod:")
    } else {
        (class, "resolveInstanceMethod:")
    };
    let metaclass = ObjC::read_isa(receiver, &env.mem);
    if !env.objc.class_overrides_root_method(metaclass, resolver) {
        return false;
    }
    ensure_class_initialized(env, receiver);
    // The runtime doesn't trust the return value either.
    let _: bool = if resolver == "resolveClassMethod:" {
        msg![env; receiver resolveClassMethod:selector]
    } else {
        msg![env; receiver resolveInstanceMethod:selector]
    };
    env.objc.class_has_method(class, selector)
}

/// A message as it was sent: the registers have the arguments.
struct Message {
    registers: [u32; 4],
    receiver: id,
    selector: SEL,
    type_info: Option<(TypeId, &'static str)>,
}
impl Message {
    fn new(
        env: &Environment,
        receiver: id,
        selector: SEL,
        type_info: Option<(TypeId, &'static str)>,
    ) -> Self {
        Message {
            registers: env.cpu.regs()[..4].try_into().unwrap(),
            receiver,
            selector,
            type_info,
        }
    }

    /// The variants for messages that return a structure have an extra argument
    /// before the receiver.
    fn is_stret(&self) -> bool {
        self.registers[1] == self.receiver.to_bits() && self.registers[2] == self.selector.to_bits()
    }

    fn restore_registers(&self, env: &mut Environment) {
        env.cpu.regs_mut()[..4].copy_from_slice(&self.registers);
    }

    fn send_to(&self, env: &mut Environment, receiver: id) {
        self.restore_registers(env);
        env.objc.message_type_info = self.type_info;
        if self.is_stret() {
            env.cpu.regs_mut()[1] = receiver.to_bits();
            let buffer = MutVoidPtr::from_bits(self.registers[0]);
            objc_msgSend_stret(env, buffer, receiver, self.selector);
        } else {
            env.cpu.regs_mut()[0] = receiver.to_bits();
            objc_msgSend(env, receiver, self.selector);
        }
    }

    /// The order of the steps is that of `___forwarding___` in Core Foundation.
    /// Returns [false] if the receiver doesn't want to handle the message.
    fn forward(&self, env: &mut Environment, class: Class) -> bool {
        let &Message {
            receiver, selector, ..
        } = self;

        if env
            .objc
            .class_overrides_root_method(class, "forwardingTargetForSelector:")
        {
            let target: id = msg![env; receiver forwardingTargetForSelector:selector];
            if target != nil && target != receiver {
                self.send_to(env, target);
                return true;
            }
        }

        if !env
            .objc
            .class_overrides_root_method(class, "forwardInvocation:")
        {
            return false;
        }
        let signature: id = msg![env; receiver methodSignatureForSelector:selector];
        if signature == nil {
            return false;
        }
        let stack: MutPtr<u32> = Ptr::from_bits(env.cpu.regs()[Cpu::SP]);
        let first_word = usize::from(self.is_stret());
        let invocation =
            ns_invocation::new_for_message(env, signature, receiver, selector, |env, index| {
                match index + first_word {
                    register @ 0..=3 => self.registers[register],
                    word => env.mem.read(stack + (word as u32 - 4)),
                }
            });
        () = msg![env; receiver forwardInvocation:invocation];
        if self.is_stret() {
            let value = ns_invocation::return_value(env, invocation);
            let buffer: MutPtr<u8> = Ptr::from_bits(self.registers[0]);
            if !buffer.is_null() {
                env.mem
                    .bytes_at_mut(buffer, value.len() as GuestUSize)
                    .copy_from_slice(&value);
            }
        } else {
            let words = ns_invocation::return_words(env, invocation);
            env.cpu.regs_mut()[..2].copy_from_slice(&words);
        }
        true
    }
}

/// Called by `objc_msgSend` and its variants with the registers and the stack
/// as they were when the message was sent, if `class` has no method for it.
/// Returns [false] and changes nothing if the receiver doesn't want to handle
/// the message in another way.
pub(super) fn handle_missing_method(
    env: &mut Environment,
    receiver: id,
    selector: SEL,
    class: Class,
    type_info: Option<(TypeId, &'static str)>,
) -> bool {
    let message = Message::new(env, receiver, selector, type_info);
    let is_super_call = ObjC::read_isa(receiver, &env.mem) != class;
    if !is_super_call && resolve_method(env, class, selector) {
        message.send_to(env, receiver);
        return true;
    }
    let handled = message.forward(env, class);
    if !handled {
        message.restore_registers(env);
    }
    handled
}

/// `_objc_msgForward` is the implementation of the methods an object doesn't
/// have. Apps also install it as the implementation of a method, to handle it
/// in `forwardInvocation:`.
pub fn objc_msgForward(env: &mut Environment, receiver: id, selector: SEL) {
    if receiver == nil {
        env.cpu.regs_mut()[..2].fill(0);
        return;
    }
    let class = ObjC::read_isa(receiver, &env.mem);
    if !Message::new(env, receiver, selector, None).forward(env, class) {
        log!(
            "Warning: _objc_msgForward: {:?} ({}) doesn't handle \"{}\"",
            receiver,
            env.objc.get_class_name(class),
            selector.as_str(&env.mem)
        );
        env.cpu.regs_mut()[..2].fill(0);
    }
}

/// Variant of [objc_msgForward] for methods that return a structure.
pub fn objc_msgForward_stret(
    env: &mut Environment,
    _stret: MutVoidPtr,
    receiver: id,
    selector: SEL,
) {
    objc_msgForward(env, receiver, selector);
}
