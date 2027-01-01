/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Handling of Objective-C methods.
//!
//! Resources:
//! - [Apple's documentation of `class_addMethod`](https://developer.apple.com/documentation/objectivec/1418901-class_addmethod?language=objc)

use super::{
    id, nil, objc_super, Class, ClassHostObject, MsgSendSignature, MsgSendSuperSignature, ObjC, SEL,
};
use crate::abi::{
    arg_type_encoding, ret_type_encoding, CallFromGuest, DotDotDot, GuestArg, GuestFunction,
    GuestRet,
};
use crate::mem::{guest_size_of, ConstPtr, GuestUSize, Mem, Ptr, SafeRead};
use crate::Environment;
use std::any::TypeId;

/// Type for any function implementating a method.
///
/// The name is standard Objective-C.
///
/// In our implementation, we have both "host methods" (Rust functions)
/// and "guest methods" (functions in the guest app). Either way, the
/// function needs to conform to the same ABI: [id] and [SEL] must be
/// its first two parameters.
///
/// Both variants are cheap to copy (`&'static dyn HostIMP` is a reference and
/// [GuestIMP] is a plain pointer), so `IMP` is `Copy`. This lets the runtime
/// move implementations between method slots — e.g. for the swizzling
/// performed by `method_exchangeImplementations` / `method_setImplementation`.
#[allow(clippy::upper_case_acronyms)]
#[derive(Copy, Clone)]
pub enum IMP {
    Host(&'static dyn HostIMP),
    Guest(GuestIMP),
}

/// Type for any host function implementing a method (see also [IMP]).
pub trait HostIMP: CallFromGuest {
    /// See [MsgSendSignature::type_info].
    fn type_info(&self) -> (TypeId, &'static str);
    /// Objective-C type encoding of the method. Variable arguments don't have
    /// one.
    fn type_encoding(&self) -> String;
    /// Whether this continues with a method of the app, whose Rust type isn't
    /// known. See `crate::achievements::sdk`.
    fn replaces_guest_method(&self) -> bool {
        false
    }
}

macro_rules! impl_HostIMP {
    ( $($P:ident),* ) => {
        impl<R, $($P,)*> HostIMP
            for fn(&mut Environment, id, SEL, $($P,)*) -> R
        where
            R: GuestRet + 'static,
            $($P: GuestArg + 'static,)*
        {
            fn type_info(&self) -> (TypeId, &'static str) {
                <(R, (id, SEL, $($P,)*)) as MsgSendSignature>::type_info()
            }
            fn type_encoding(&self) -> String {
                [ret_type_encoding::<R>(), "@:".to_string(), $(arg_type_encoding::<$P>(),)*].concat()
            }
        }
        impl<R, $($P,)*> HostIMP
            for fn(&mut Environment, id, SEL, $($P,)* DotDotDot) -> R
        where
            R: GuestRet + 'static,
            $($P: GuestArg + 'static,)*
        {
            fn type_info(&self) -> (TypeId, &'static str) {
                // Host-to-host message calls with var-args are not yet
                // supported; surface a unique unit type so the runtime can
                // detect a mismatch without panicking from inside the host
                // method registration path.
                (TypeId::of::<fn(DotDotDot) -> R>(), "host_varargs_unsupported")
            }
            fn type_encoding(&self) -> String {
                [ret_type_encoding::<R>(), "@:".to_string(), $(arg_type_encoding::<$P>(),)*].concat()
            }
        }

        // Currently there is a one-to-one mapping between valid host
        // IMP parameters and valid host message send arguments, so the
        // traits for the latter are also implemented here for
        // convenience.

        impl<R, $($P,)*> MsgSendSignature for (R, (id, SEL, $($P,)*))
        where
            R: GuestRet + 'static,
            $($P: GuestArg + 'static,)*
        {
        }
        impl<R, $($P,)*> MsgSendSuperSignature
            for (R, (ConstPtr<objc_super>, SEL, $($P,)*))
        where
            R: GuestRet + 'static,
            $($P: GuestArg + 'static,)*
        {
            type WithoutSuper = (R, (id, SEL, $($P,)*));
        }
    }
}

impl_HostIMP!();
impl_HostIMP!(P1);
impl_HostIMP!(P1, P2);
impl_HostIMP!(P1, P2, P3);
impl_HostIMP!(P1, P2, P3, P4);
impl_HostIMP!(P1, P2, P3, P4, P5);
impl_HostIMP!(P1, P2, P3, P4, P5, P6);

// --- Extended HostIMP/MsgSendSuperSignature for higher-arity selectors ---
//
// A handful of Apple selectors take 7+ message arguments, e.g.
// -[NSString getBytes:maxLength:usedLength:encoding:options:range:remainingRange:].
// The matching MsgSendSignature impls already live in messages.rs, so to
// avoid trait-impl conflicts we only fill in the HostIMP and
// MsgSendSuperSignature halves here.
macro_rules! impl_HostIMP_high_arity {
    ( $($P:ident),* ) => {
        impl<R, $($P,)*> HostIMP
            for fn(&mut Environment, id, SEL, $($P,)*) -> R
        where
            R: GuestRet + 'static,
            $($P: GuestArg + 'static,)*
        {
            fn type_info(&self) -> (TypeId, &'static str) {
                <(R, (id, SEL, $($P,)*)) as MsgSendSignature>::type_info()
            }
            fn type_encoding(&self) -> String {
                [ret_type_encoding::<R>(), "@:".to_string(), $(arg_type_encoding::<$P>(),)*].concat()
            }
        }
        impl<R, $($P,)*> HostIMP
            for fn(&mut Environment, id, SEL, $($P,)* DotDotDot) -> R
        where
            R: GuestRet + 'static,
            $($P: GuestArg + 'static,)*
        {
            fn type_info(&self) -> (TypeId, &'static str) {
                (TypeId::of::<fn(DotDotDot) -> R>(), "host_varargs_unsupported")
            }
            fn type_encoding(&self) -> String {
                [ret_type_encoding::<R>(), "@:".to_string(), $(arg_type_encoding::<$P>(),)*].concat()
            }
        }
        // NOTE: MsgSendSignature and MsgSendSuperSignature impls for 7–9
        // arities already live in src/objc/messages.rs.
    }
}

impl_HostIMP_high_arity!(P1, P2, P3, P4, P5, P6, P7);
impl_HostIMP_high_arity!(P1, P2, P3, P4, P5, P6, P7, P8);
impl_HostIMP_high_arity!(P1, P2, P3, P4, P5, P6, P7, P8, P9);

/// Type for a guest function implementing a method. See [GuestFunction].
pub type GuestIMP = GuestFunction;

/// The layout of a method list in an app binary.
///
/// The name, field names and field layout are based on what Ghidra
/// outputs.
#[repr(C, packed)]
pub(super) struct method_list_t {
    entsize: GuestUSize,
    count: GuestUSize,
    // entries follow the struct
}
unsafe impl SafeRead for method_list_t {}

/// The layout of a method in an app binary.
///
/// The name, field names and field layout are based on what Ghidra
/// outputs.
#[repr(C, packed)]
struct method_t {
    name: ConstPtr<u8>,
    types: ConstPtr<u8>,
    imp: GuestIMP,
}
unsafe impl SafeRead for method_t {}

impl ClassHostObject {
    // See classes.rs for host method parsing

    pub(super) fn add_methods_from_bin(
        &mut self,
        method_list_ptr: ConstPtr<method_list_t>,
        mem: &Mem,
        objc: &mut ObjC,
    ) {
        let method_list_t { entsize, count } = mem.read(method_list_ptr);
        let min_entsize = guest_size_of::<method_t>();
        if entsize < min_entsize {
            log!(
                "Warning: add_methods_from_bin: method_list_t at {:?} declares entsize {} smaller than method_t ({}); skipping list.",
                method_list_ptr,
                entsize,
                min_entsize
            );
            return;
        }

        let methods_base_ptr: ConstPtr<method_t> = (method_list_ptr + 1).cast();

        for i in 0..count {
            let method_ptr: ConstPtr<method_t> =
                Ptr::from_bits(methods_base_ptr.to_bits() + i * entsize);

            let method_t { name, types, imp } = mem.read(method_ptr);

            // There is no guarantee this string is unique or known.
            // We must deduplicate it like any other.
            // register_bin_selector returns None if the selector name
            // is not valid UTF-8 (e.g. corrupt binary section); in
            // that case we skip the method entry entirely.
            let Some(sel) = objc.register_bin_selector(name, mem) else {
                continue;
            };
            self.methods.insert(sel, IMP::Guest(imp));
            // TODO: avoid storing duplicated signatures globally
            self.guest_method_signatures.insert(sel, types);
        }
    }
}

impl ObjC {
    /// Replaces methods that a class from the app implements itself. `replace`
    /// gets the selector and the implementation. Returns how many methods it
    /// replaced.
    pub fn replace_guest_methods(
        &mut self,
        class_name: &str,
        is_class_method: bool,
        mem: &Mem,
        mut replace: impl FnMut(&str, GuestIMP) -> Option<IMP>,
    ) -> usize {
        let Some(&class) = self.classes.get(class_name) else {
            return 0;
        };
        let class = if is_class_method {
            Self::read_isa(class, mem)
        } else {
            class
        };
        let is_real = self
            .get_host_object(class)
            .is_some_and(|host| host.as_any().is::<ClassHostObject>());
        if !is_real {
            return 0;
        }
        let host = self.borrow_mut::<ClassHostObject>(class);
        if host.is_inert {
            return 0;
        }
        let mut count = 0;
        for (selector, imp) in &mut host.methods {
            if let IMP::Guest(original) = *imp {
                if let Some(new) = replace(selector.as_str(mem), original) {
                    *imp = new;
                    count += 1;
                }
            }
        }
        count
    }

    /// Checks if the provided class has a method in its class chain
    /// (that is to say, objects of the given class respond to a
    /// selector).
    pub fn class_has_method(&self, class: Class, sel: SEL) -> bool {
        let mut class = class;
        loop {
            let &ClassHostObject {
                superclass,
                ref methods,
                ..
            } = self.borrow(class);
            if methods.contains_key(&sel) {
                return true;
            } else if superclass == nil {
                return false;
            } else {
                class = superclass;
            }
        }
    }

    /// Variant of `class_has_method` which doesn't account for inheritance.
    pub fn class_has_uninherited_method(&self, class: Class, sel: SEL) -> bool {
        let ClassHostObject { methods, .. } = self.borrow(class);
        methods.contains_key(&sel)
    }

    pub fn class_get_method_signature(&self, class: Class, sel: SEL) -> Option<&ConstPtr<u8>> {
        // TODO: support `host` method signatures
        let mut class = class;
        loop {
            let &ClassHostObject {
                superclass,
                ref methods,
                ref guest_method_signatures,
                ..
            } = self.borrow(class);
            if methods.contains_key(&sel) {
                return guest_method_signatures.get(&sel);
            } else if superclass == nil {
                return None;
            } else {
                class = superclass;
            }
        }
    }

    /// Resolve the current implementation, including inherited overrides.
    pub(crate) fn class_get_method_implementation(&self, mut class: Class, sel: SEL) -> Option<IMP> {
        while class != nil {
            let host = self
                .get_host_object(class)?
                .as_any()
                .downcast_ref::<ClassHostObject>()?;
            if let Some(method) = host.methods.get(&sel) {
                return Some(*method);
            }
            class = host.superclass;
        }
        None
    }

    /// The Rust signature of the method that actually handles this selector.
    pub(crate) fn class_get_host_method_type(&self, class: Class, sel: SEL) -> Option<TypeId> {
        match self.class_get_method_implementation(class, sel)? {
            IMP::Host(imp) if !imp.replaces_guest_method() => Some(imp.type_info().0),
            _ => None,
        }
    }

    /// Same as [Self::class_has_method], but using a named selector
    /// (rather than a pointer).
    #[allow(dead_code)]
    pub fn class_has_method_named(&self, class: Class, sel_name: &str) -> bool {
        if let Some(sel) = self.lookup_selector(sel_name) {
            self.class_has_method(class, sel)
        } else {
            false
        }
    }

    /// Checks if a given object has a method (responds to a selector).
    pub fn object_has_method(&self, mem: &Mem, obj: id, sel: SEL) -> bool {
        self.class_has_method(ObjC::read_isa(obj, mem), sel)
    }

    /// Variant of `object_has_method` which doesn't account for inheritance.
    pub fn object_has_uninherited_method(&self, mem: &Mem, obj: id, sel: SEL) -> bool {
        self.class_has_uninherited_method(ObjC::read_isa(obj, mem), sel)
    }

    #[allow(dead_code)]
    pub fn object_get_method_signature(
        &self,
        mem: &Mem,
        obj: id,
        sel: SEL,
    ) -> Option<&ConstPtr<u8>> {
        self.class_get_method_signature(ObjC::read_isa(obj, mem), sel)
    }

    /// Same as [Self::object_has_method], but using a named selector
    /// (rather than a pointer).
    pub fn object_has_method_named(&self, mem: &Mem, obj: id, sel_name: &str) -> bool {
        if let Some(sel) = self.lookup_selector(sel_name) {
            self.object_has_method(mem, obj, sel)
        } else {
            false
        }
    }

    /// Checks if a class overrides a method provided by its
    /// superclass.
    ///
    /// This looks through a superclass chain looking for the selector,
    /// stopping when the superclass is hit (and panicking if it never
    /// is). It does not check whether the selector is actually a
    /// method on the superclass.
    pub fn class_overrides_method_of_superclass(
        &self,
        class: Class,
        sel: SEL,
        superclass: Class,
    ) -> bool {
        let mut class = class;
        loop {
            if class == superclass {
                return false;
            }

            let &ClassHostObject {
                superclass,
                ref methods,
                ..
            } = self.borrow(class);
            if methods.contains_key(&sel) {
                return true;
            } else if superclass == nil {
                // Reached the root class without ever encountering the
                // requested superclass. Treat this as "does not override":
                // older callers panicked here, but a guest binary with an
                // inconsistent class hierarchy should not bring down the
                // host emulator.
                log!(
                    "Warning: class_overrides_method_of_superclass: superclass not found in chain for selector; reporting no override."
                );
                return false;
            } else {
                class = superclass;
            }
        }
    }

    pub fn debug_all_class_selectors_as_strings(&self, mem: &Mem, class: Class) -> Vec<String> {
        let mut class = class;
        let mut selector_strings = Vec::new();
        loop {
            let &ClassHostObject {
                superclass,
                ref methods,
                ..
            } = self.borrow(class);
            let mut class_selector_strings = methods
                .keys()
                .map(|sel| sel.as_str(mem).to_string())
                .collect();
            selector_strings.append(&mut class_selector_strings);
            if superclass == nil {
                break;
            } else {
                class = superclass;
            }
        }
        selector_strings
    }
}
