/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */

//! A small Objective-C runtime for 64-bit guests.
//!
//! 64-bit apps do not link libobjc into themselves any more than 32-bit ones
//! did: they call `objc_msgSend` and friends in the shared cache, so those
//! entry points have to exist here. This module reads the metadata the
//! compiler emitted into an image (`__objc_classlist`, the class structures
//! behind it, and their method lists) and dispatches messages itself.
//!
//! Dispatch is a tail call, not a call: `msgSend` looks the selector up and
//! then lets the CPU continue *at the method*, with the argument registers
//! untouched, which is what the real function does and what methods that
//! forward their arguments (`...`) rely on.
//!
//! Layouts come from objective-c4's `objc-runtime-new.h`:
//!
//! * `class_t` is `{ isa, superclass, cache, vtable, data }`, and the low bits
//!   of `data` are flags (`RO_META`), not part of the `class_ro_t` pointer.
//! * `class_ro_t` starts `{ flags, instanceStart, instanceSize, reserved,
//!   ivarLayout, name, baseMethods, ... }`.
//! * `method_list_t` starts `{ entsizeAndFlags, count }`. The top bit of
//!   `entsizeAndFlags` means the entries are relative: three `int32` offsets
//!   from the field itself instead of three pointers.
//! * A `SEL` on 64-bit is a plain `char*`, so a selector's name is read
//!   straight through it.

#![allow(dead_code)]

use std::collections::HashMap;

use super::host::{HostCall, HostFn};
use super::load::Image;
use super::memory::{GuestAddr, GuestMem};
use crate::mem::Mem;

/// `class_t.data` mask: the low three bits are flags.
const FAST_DATA_MASK: u64 = 0x0000_7fff_ffff_fff8;
/// `class_ro_t.flags` bit set for the class object of a metaclass.
const RO_META: u32 = 1 << 0;
/// `method_list_t.entsizeAndFlags` bit meaning "entries are relative".
const METHOD_LIST_RELATIVE: u32 = 0x8000_0000;
/// `method_list_t.entsizeAndFlags` low bits hold the entry size.
const METHOD_LIST_ENTSIZE_MASK: u32 = 0x0000_ffff;

/// What a message send ended up doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    /// The selector resolved to guest code at this address: continue there.
    Jump(GuestAddr),
    /// The message was answered here, usually because the receiver is nil or
    /// because a host class implements the method.
    Value(u64),
    /// Nothing implements the selector. A real runtime would raise
    /// `doesNotRecognizeSelector:`; the caller logs and returns zero.
    Unimplemented(GuestAddr),
}

/// One method found in a method list.
#[derive(Debug, Clone, Copy)]
pub struct Method {
    pub selector: GuestAddr,
    pub types: GuestAddr,
    pub implementation: GuestAddr,
}

/// A class, as described by the image it came from.
#[derive(Debug, Clone)]
pub struct Class {
    /// Address of the class structure in guest memory.
    pub address: GuestAddr,
    pub name: String,
    /// Address of the superclass structure, or zero for a root class.
    pub superclass: GuestAddr,
    /// Where the class methods live, if it has any.
    pub metaclass: Option<GuestAddr>,
}

/// A host-side method: the emulator answering a message itself.
pub type HostMethod =
    fn(&mut HostCall<'_>, receiver: u64, selector: GuestAddr, args: &[u64]) -> u64;

/// The Objective-C metadata of one image, plus the messages it can answer.
#[derive(Debug, Default)]
pub struct Runtime {
    /// Classes by structure address, including the metaclasses.
    classes: HashMap<GuestAddr, Class>,
    /// Classes by name, for `objc_getClass` and friends.
    by_name: HashMap<String, GuestAddr>,
    /// Method lists, decoded once per class.
    methods: HashMap<GuestAddr, Vec<Method>>,
    /// Implementations the emulator provides, by (class, selector name).
    ///
    /// Keyed by name rather than by selector address because the guest passes
    /// the selector it got from `sel_registerName`, which is a different
    /// address from the one this runtime would intern for the same string.
    host_methods: HashMap<(GuestAddr, String), HostMethod>,
    /// The class of `@"..."` literals, defined once on demand.
    constant_string_class: Option<GuestAddr>,
    /// Selector name -> SEL, so that `sel_registerName` is stable.
    selectors: HashMap<String, GuestAddr>,
    /// (class, selector) -> implementation, negative results included.
    cache: HashMap<(GuestAddr, GuestAddr), Option<GuestAddr>>,
    /// Where the next synthetic class is written in guest memory.
    next_class_address: GuestAddr,
    /// Instances a class method handed out once (`+mainBundle`), by class.
    shared: HashMap<GuestAddr, GuestAddr>,
}

impl Runtime {
    /// Read every class in `image`'s `__objc_classlist`.
    pub fn from_image(image: &Image, mem: &mut Mem) -> Self {
        let mut runtime = Runtime {
            next_class_address: image.end() + 0x1000,
            ..Runtime::default()
        };
        let Some(list) = image.section("__DATA", "__objc_classlist") else {
            return runtime;
        };
        let count = (list.size / 8) as usize;
        // Read the list first: `read_class` needs `mem` to itself.
        let mut addresses = Vec::with_capacity(count);
        {
            let mut guest_mem = GuestMem::new(mem);
            for index in 0..count {
                let Ok(address) = guest_mem.read::<u64>(list.address + index as u64 * 8) else {
                    continue;
                };
                if address != 0 {
                    addresses.push(address);
                }
            }
        }
        for address in addresses {
            runtime.read_class(mem, address);
        }
        runtime
    }

    /// Decode one class structure and, if needed, its metaclass.
    fn read_class(&mut self, mem: &mut Mem, address: GuestAddr) {
        let mut guest_mem = GuestMem::new(mem);
        let Ok(isa) = guest_mem.read::<u64>(address) else {
            return;
        };
        let Ok(superclass) = guest_mem.read::<u64>(address + 8) else {
            return;
        };
        let Ok(data) = guest_mem.read::<u64>(address + 32) else {
            return;
        };
        let ro = data & !0b111;
        let Ok(name_pointer) = guest_mem.read::<u64>(ro + 24) else {
            return;
        };
        let name = guest_mem
            .cstr_at_utf8_lossy(name_pointer)
            .unwrap_or_default();
        let class = Class {
            address,
            name: name.clone(),
            superclass: superclass & !0b111,
            metaclass: if isa != 0 { Some(isa & !0b111) } else { None },
        };
        if !name.is_empty() {
            self.by_name.entry(name.clone()).or_insert(address);
        }
        let metaclass = class.metaclass;
        self.classes.insert(address, class);
        if let Some(metaclass) = metaclass {
            let metaclass_class = Class {
                address: metaclass,
                name: format!("{name}(meta)"),
                superclass: 0,
                metaclass: None,
            };
            self.classes.insert(metaclass, metaclass_class);
        }
    }

    /// The methods of the class or metaclass at `address`.
    fn method_list(&mut self, mem: &mut Mem, address: GuestAddr) -> Vec<Method> {
        if let Some(methods) = self.methods.get(&address) {
            return methods.clone();
        }
        let mut methods = Vec::new();
        let mut guest_mem = GuestMem::new(mem);
        let Ok(data) = guest_mem.read::<u64>(address + 32) else {
            return methods;
        };
        let ro = data & !0b111;
        let Ok(list) = guest_mem.read::<u64>(ro + 32) else {
            return methods;
        };
        if list == 0 {
            return methods;
        }
        let Ok(header) = guest_mem.read::<u64>(list) else {
            return methods;
        };
        let entsize_and_flags = (header & 0xffff_ffff) as u32;
        let count = (header >> 32) as u32;
        let relative = entsize_and_flags & METHOD_LIST_RELATIVE != 0;
        let entsize = (entsize_and_flags & METHOD_LIST_ENTSIZE_MASK) as u64;
        let stride = if entsize >= 12 { entsize } else { 12 };
        let mut entry = list + 8;
        for _ in 0..count {
            if relative {
                let Ok(name_offset) = guest_mem.read::<i32>(entry) else {
                    break;
                };
                let Ok(types_offset) = guest_mem.read::<i32>(entry + 4) else {
                    break;
                };
                let Ok(imp_offset) = guest_mem.read::<i32>(entry + 8) else {
                    break;
                };
                let Ok(cell) = guest_mem.read::<u64>(entry.wrapping_add_signed(name_offset as i64))
                else {
                    break;
                };
                let selector = read_selector_cell_in(&mut guest_mem, cell);
                methods.push(Method {
                    selector,
                    types: entry.wrapping_add_signed(types_offset as i64),
                    implementation: entry.wrapping_add_signed(imp_offset as i64),
                });
            } else {
                let Ok(selector) = guest_mem.read::<u64>(entry) else {
                    break;
                };
                let Ok(types) = guest_mem.read::<u64>(entry + 8) else {
                    break;
                };
                let Ok(implementation) = guest_mem.read::<u64>(entry + 16) else {
                    break;
                };
                methods.push(Method {
                    selector,
                    types,
                    implementation,
                });
            }
            entry += stride;
        }
        self.methods.insert(address, methods.clone());
        methods
    }

    /// Find the implementation of `selector` starting at `class` and walking
    /// up the superclass chain, the way `class_getMethodImplementation` does.
    pub fn lookup(
        &mut self,
        mem: &mut Mem,
        class: GuestAddr,
        selector: GuestAddr,
    ) -> Option<GuestAddr> {
        if let Some(cached) = self.cache.get(&(class, selector)) {
            return *cached;
        }
        let name = self.selector_name(mem, selector);
        let mut current = class;
        let mut depth = 0;
        let mut found = None;
        // A malformed image can describe a cycle; a real class hierarchy is
        // never deeper than a few dozen levels.
        while current != 0 && depth < 64 {
            if self.host_methods.contains_key(&(current, name.clone())) {
                found = Some(HOST_METHOD_MARKER);
                break;
            }
            let methods = self.method_list(mem, current);
            if let Some(method) = methods.iter().find(|method| method.selector == selector) {
                found = Some(method.implementation);
                break;
            }
            current = self
                .classes
                .get(&current)
                .map(|class| class.superclass)
                .unwrap_or(0);
            depth += 1;
        }
        self.cache.insert((class, selector), found);
        found
    }

    /// The class structure for a name, if the image defines one.
    pub fn class_named(&self, name: &str) -> Option<GuestAddr> {
        self.by_name.get(name).copied()
    }

    /// The name a class structure belongs to.
    pub fn name_of(&self, class: GuestAddr) -> Option<&str> {
        self.classes.get(&class).map(|class| class.name.as_str())
    }

    /// The superclass of a class, as the class structure records it.
    pub fn superclass_of(&self, class: GuestAddr) -> GuestAddr {
        self.classes
            .get(&class)
            .map(|class| class.superclass)
            .unwrap_or(0)
    }

    /// The class of an object, following its `isa`.
    pub fn class_of(&self, mem: &mut Mem, object: GuestAddr) -> GuestAddr {
        let mut guest_mem = GuestMem::new(mem);
        guest_mem.read::<u64>(object).unwrap_or(0) & !0b111
    }

    /// The name of a selector, for logs and for `sel_getName`.
    pub fn selector_name(&self, mem: &mut Mem, selector: GuestAddr) -> String {
        GuestMem::new(mem)
            .cstr_at_utf8_lossy(selector)
            .unwrap_or_else(|_| format!("{selector:#x}"))
    }

    /// Intern a selector name, writing the string into guest memory once.
    pub fn register_selector(&mut self, mem: &mut Mem, name: &str) -> GuestAddr {
        if let Some(&address) = self.selectors.get(name) {
            return address;
        }
        let mut bytes = name.as_bytes().to_vec();
        bytes.push(0);
        let address = GuestMem::new(mem).alloc(bytes.len() as u32);
        let _ = GuestMem::new(mem).write_bytes(address, &bytes);
        self.selectors.insert(name.to_owned(), address);
        address
    }

    /// The metaclass of a class, which is where `+` methods live.
    pub fn metaclass_of(&self, class: GuestAddr) -> GuestAddr {
        self.classes
            .get(&class)
            .and_then(|class| class.metaclass)
            .unwrap_or(0)
    }

    /// Give a class a method the emulator implements itself.
    pub fn add_host_method(&mut self, class: GuestAddr, name: &str, method: HostMethod) {
        self.host_methods.insert((class, name.to_owned()), method);
        self.cache.clear();
    }

    /// Register a class that exists only in the emulator (`NSObject`, ...).
    ///
    /// The structure is written into guest memory so that guest code can read
    /// `isa`, `superclass` and `name` exactly as it would for a real class.
    pub fn define_host_class(
        &mut self,
        mem: &mut Mem,
        name: &str,
        superclass: GuestAddr,
    ) -> GuestAddr {
        if let Some(&address) = self.by_name.get(name) {
            return address;
        }
        let address = self.next_class_address;
        self.next_class_address += 0x1000;
        let name_bytes = {
            let mut bytes = name.as_bytes().to_vec();
            bytes.push(0);
            bytes
        };
        let name_address = GuestMem::new(mem).alloc(name_bytes.len() as u32);
        let _ = GuestMem::new(mem).write_bytes(name_address, &name_bytes);
        let ro = GuestMem::new(mem).alloc(0x40);
        // class_ro_t: flags, instanceStart, instanceSize, reserved, name
        let fields = [RO_META as u64, 0, 8, 0, 0, name_address, 0, 0];
        for (index, value) in fields.iter().enumerate() {
            let _ = GuestMem::new(mem).write(ro + index as u64 * 8, *value);
        }
        let structure = [address, superclass, 0u64, 0, ro];
        for (index, value) in structure.iter().enumerate() {
            let _ = GuestMem::new(mem).write(address + index as u64 * 8, *value);
        }
        // A class method is a message to the class object, and the class
        // object's `isa` is its metaclass, so the two need separate method
        // spaces. Sharing one address makes `+alloc` and `-alloc` the same
        // entry, which quietly answers the wrong message.
        let metaclass = self.next_class_address;
        self.next_class_address += 0x1000;
        let metaclass_name = format!("{name}(meta)");
        let metaclass_name_bytes = {
            let mut bytes = metaclass_name.as_bytes().to_vec();
            bytes.push(0);
            bytes
        };
        let metaclass_name_address = GuestMem::new(mem).alloc(metaclass_name_bytes.len() as u32);
        let _ = GuestMem::new(mem).write_bytes(metaclass_name_address, &metaclass_name_bytes);
        let metaclass_ro = GuestMem::new(mem).alloc(0x40);
        let metaclass_fields = [RO_META as u64, 0, 8, 0, 0, metaclass_name_address, 0, 0];
        for (index, value) in metaclass_fields.iter().enumerate() {
            let _ = GuestMem::new(mem).write(metaclass_ro + index as u64 * 8, *value);
        }
        let superclass_meta = self
            .classes
            .get(&superclass)
            .and_then(|class| class.metaclass)
            .unwrap_or(metaclass);
        let metaclass_structure = [metaclass, superclass_meta, 0u64, 0, metaclass_ro];
        for (index, value) in metaclass_structure.iter().enumerate() {
            let _ = GuestMem::new(mem).write(metaclass + index as u64 * 8, *value);
        }
        // The class object's `isa` is the metaclass, so that `class_of` on a
        // class object lands in the class-method space.
        let _ = GuestMem::new(mem).write(address, metaclass);
        let class = Class {
            address,
            name: name.to_owned(),
            superclass,
            metaclass: Some(metaclass),
        };
        self.classes.insert(address, class);
        self.classes.insert(
            metaclass,
            Class {
                address: metaclass,
                name: metaclass_name,
                superclass: superclass_meta,
                metaclass: None,
            },
        );
        self.by_name.insert(name.to_owned(), address);
        address
    }

    /// Write a new object of `class` into guest memory, with `payload` words
    /// after the `isa`.
    ///
    /// Objects the emulator creates (`[NSString alloc]`, `[NSBundle
    /// mainBundle]`) need somewhere for their state to live and an `isa` the
    /// guest can message, exactly like an object the app allocated.
    pub fn alloc_object(&mut self, mem: &mut Mem, class: GuestAddr, payload: &[u64]) -> GuestAddr {
        let size = ((payload.len() + 1) * 8) as u32;
        let address = GuestMem::new(mem).alloc(size.max(16));
        if address == 0 {
            return 0;
        }
        let _ = GuestMem::new(mem).write(address, class);
        for (index, value) in payload.iter().enumerate() {
            let _ = GuestMem::new(mem).write(address + (index as u64 + 1) * 8, *value);
        }
        address
    }

    /// True if `class` is the class of `@"..."` literals.
    pub fn is_constant_string(&self, class: GuestAddr) -> bool {
        self.constant_string_class == Some(class)
    }

    /// The class a class object stands for, given the class object itself.
    pub fn class_for_class_object(&self, mem: &mut Mem, object: GuestAddr) -> GuestAddr {
        let meta = self.isa_of(mem, object);
        self.classes
            .values()
            .find(|class| class.metaclass == Some(meta))
            .map(|class| class.address)
            .unwrap_or(meta)
    }

    /// The instance a class method already handed out, if any.
    pub fn shared_instance_of(&self, class: GuestAddr) -> Option<GuestAddr> {
        self.shared.get(&class).copied()
    }

    /// Remember the instance a class method handed out.
    pub fn set_shared_instance(&mut self, class: GuestAddr, instance: GuestAddr) {
        self.shared.insert(class, instance);
    }

    /// Build a string object in the compiler's `__CFConstantString` layout.
    ///
    /// The characters are copied into guest memory because the guest may keep
    /// the string after the call that produced it returned; handing back a
    /// host pointer would be a host address the guest cannot read.
    pub fn make_string(&mut self, mem: &mut Mem, text: &str) -> Option<GuestAddr> {
        let class = self.constant_string_class(mem);
        if class == 0 {
            return None;
        }
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(0);
        let characters = GuestMem::new(mem).alloc(bytes.len() as u32);
        if characters == 0 {
            return None;
        }
        GuestMem::new(mem).write_bytes(characters, &bytes).ok()?;
        let object = GuestMem::new(mem).alloc(32);
        if object == 0 {
            return None;
        }
        let fields = [class, 0, characters, text.len() as u64];
        for (index, value) in fields.iter().enumerate() {
            GuestMem::new(mem)
                .write(object + index as u64 * 8, *value)
                .ok()?;
        }
        Some(object)
    }

    /// The `isa` of an object, which is how a fetch of its class starts.
    pub fn isa_of(&self, mem: &mut Mem, object: GuestAddr) -> GuestAddr {
        GuestMem::new(mem).read::<u64>(object).unwrap_or(0) & !0b111
    }
}

impl Runtime {
    /// The class of `@"..."` literals, defined on demand.
    ///
    /// Every literal in a 64-bit Objective-C binary is a `__CFConstantString`:
    /// `isa`, `flags`, `cstring`, `length`. The `isa` comes from
    /// `___CFConstantStringClassReference`, a *data* import, so leaving that
    /// symbol unbound gives every literal in the app a null class, and the
    /// first message sent to one of them faults.
    pub fn constant_string_class(&mut self, mem: &mut Mem) -> GuestAddr {
        if let Some(address) = self.constant_string_class {
            return address;
        }
        let address = match self
            .class_named("__NSCFConstantString")
            .or_else(|| self.class_named("NSConstantString"))
        {
            Some(address) => address,
            None => {
                let string_class = self
                    .class_named("NSString")
                    .unwrap_or_else(|| self.define_host_class(mem, "NSString", 0));
                self.define_host_class(mem, "__NSCFConstantString", string_class)
            }
        };
        self.constant_string_class = Some(address);
        for (name, method) in CONSTANT_STRING_METHODS {
            self.add_host_method(address, name, *method);
        }
        address
    }

    /// `NSObject`, defined on demand: every object in a Foundation app is
    /// ultimately this class, including the ones the runtime invents.
    pub fn object_class(&mut self, mem: &mut Mem) -> GuestAddr {
        match self.class_named("NSObject") {
            Some(address) => address,
            None => match self.class_named("NSProxy") {
                Some(address) => address,
                None => self.define_host_class(mem, "NSObject", 0),
            },
        }
    }

    /// Where the characters of a `__CFConstantString` are.
    pub fn constant_string_pointer(&self, mem: &mut Mem, object: GuestAddr) -> u64 {
        GuestMem::new(mem).read::<u64>(object + 16).unwrap_or(0)
    }

    /// The length a `__CFConstantString` records for itself.
    pub fn constant_string_length(&self, mem: &mut Mem, object: GuestAddr) -> u64 {
        GuestMem::new(mem).read::<u64>(object + 24).unwrap_or(0)
    }

    /// The bytes of a `__CFConstantString`, if `object` is one.
    pub fn constant_string_bytes(&self, mem: &mut Mem, object: GuestAddr) -> Option<Vec<u8>> {
        let class = self.constant_string_class?;
        let mut guest_mem = GuestMem::new(mem);
        let isa = guest_mem.read::<u64>(object).ok()? & !0b111;
        if isa != class {
            return None;
        }
        let pointer = guest_mem.read::<u64>(object + 16).ok()?;
        let length = guest_mem.read::<u64>(object + 24).ok()?;
        if pointer == 0 {
            return Some(Vec::new());
        }
        let length = length.min(1 << 24) as u32;
        guest_mem
            .read_bytes(pointer, length)
            .ok()
            .map(|bytes| bytes.to_vec())
    }
}

/// The messages a `__CFConstantString` understands.
///
/// The type is an `NSString` the compiler emits as a plain structure rather
/// than as an allocated object, so the methods an app sends to a literal
/// (`length`, `UTF8String`, ...) are answered from the structure's fields.
pub const CONSTANT_STRING_METHODS: &[(&str, HostMethod)] = &[
    ("length", constant_string_length),
    ("UTF8String", constant_string_cstring),
    ("cString", constant_string_cstring),
    ("cStringUsingEncoding:", constant_string_cstring),
    ("fastCStringContents:", constant_string_cstring),
    ("isEqualToString:", constant_string_is_equal),
    ("characterAtIndex:", constant_string_character),
    ("description", constant_string_identity),
    ("self", constant_string_identity),
    ("copy", constant_string_identity),
    ("mutableCopy", constant_string_identity),
    ("retain", constant_string_identity),
    ("autorelease", constant_string_identity),
    ("release", constant_string_release),
    ("hash", constant_string_length),
    ("class", constant_string_class_method),
    ("superclass", constant_string_class_method),
];

fn constant_string_length(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    call.objc.constant_string_length(call.mem, receiver)
}

fn constant_string_cstring(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    call.objc.constant_string_pointer(call.mem, receiver)
}

fn constant_string_identity(
    _call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    receiver
}

fn constant_string_release(
    _call: &mut HostCall<'_>,
    _receiver: u64,
    _selector: u64,
    _args: &[u64],
) -> u64 {
    0
}

fn constant_string_class_method(
    call: &mut HostCall<'_>,
    receiver: u64,
    selector: u64,
    _args: &[u64],
) -> u64 {
    let name = call.objc.selector_name(call.mem, selector);
    let class = call.objc.class_of(call.mem, receiver);
    if name == "superclass" {
        call.objc.superclass_of(class)
    } else {
        class
    }
}

fn constant_string_is_equal(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let other = args.first().copied().unwrap_or(0);
    if other == receiver {
        return 1;
    }
    let left = call.objc.constant_string_bytes(call.mem, receiver);
    let right = call.objc.constant_string_bytes(call.mem, other);
    (left.is_some() && left == right) as u64
}

fn constant_string_character(
    call: &mut HostCall<'_>,
    receiver: u64,
    _selector: u64,
    args: &[u64],
) -> u64 {
    let index = args.first().copied().unwrap_or(0) as usize;
    call.objc
        .constant_string_bytes(call.mem, receiver)
        .and_then(|bytes| bytes.get(index).copied())
        .unwrap_or(0) as u64
}

/// Stand-in returned by [`Runtime::lookup`] for methods the emulator answers
/// itself. It is not a real address in the guest's window on purpose, so that
/// it can never be mistaken for guest code.
pub const HOST_METHOD_MARKER: GuestAddr = 0xdead_0000_0000_0001;

/// A relative method list stores a pointer to the selector cell; a plain
/// pointer points at the string. Both forms are in the wild depending on the
/// linker and the objc version.
#[cfg(test)]
fn read_selector_cell(mem: &mut Mem, value: u64) -> GuestAddr {
    read_selector_cell_in(&mut GuestMem::new(mem), value)
}

fn read_selector_cell_in(guest_mem: &mut GuestMem<'_>, value: u64) -> GuestAddr {
    let Ok(pointer) = guest_mem.read::<u64>(value) else {
        return value;
    };
    // A selector string lives in the image's `__TEXT`/`__DATA`, so a pointer
    // that lands inside the guest window is the string itself.
    if (0x1_0000_0000..0x8_0000_0000).contains(&pointer) {
        pointer
    } else {
        value
    }
}

impl HostCall<'_> {
    /// Run a host-implemented method, if `(class, selector)` names one.
    ///
    /// This lives on the call rather than on [Runtime] so that the method
    /// pointer and the call it needs can be borrowed at the same time.
    pub fn call_host_method(
        &mut self,
        receiver: GuestAddr,
        selector: GuestAddr,
        args: &[u64],
    ) -> Option<u64> {
        let class = {
            let mut guest_mem = GuestMem::new(self.mem);
            guest_mem.read::<u64>(receiver).ok()? & !0b111
        };
        let name = self.objc.selector_name(self.mem, selector);
        let mut current = class;
        let mut depth = 0;
        while current != 0 && depth < 64 {
            let method = self
                .objc
                .host_methods
                .get(&(current, name.clone()))
                .copied();
            if let Some(method) = method {
                return Some(method(self, receiver, selector, args));
            }
            current = self
                .objc
                .classes
                .get(&current)
                .map(|class| class.superclass)
                .unwrap_or(0);
            depth += 1;
        }
        None
    }
}

/// The table of Objective-C entry points the emulator provides.
pub const HOST_FUNCTIONS: &[(&str, HostFn)] = &[
    ("_objc_msgSend", msg_send),
    ("_objc_msgSendSuper2", msg_send_super2),
    ("_objc_getClass", get_class),
    ("_objc_lookUpClass", get_class),
    ("_sel_registerName", sel_register_name),
    ("_sel_getName", sel_get_name),
    ("_sel_getUid", sel_register_name),
    ("_object_getClass", object_get_class),
    ("_class_getName", class_get_name),
    ("_class_getSuperclass", class_get_superclass),
    ("_objc_retain", identity),
    ("_objc_release", release),
    ("_objc_autorelease", identity),
    ("_objc_retainAutoreleasedReturnValue", identity),
    ("_objc_autoreleaseReturnValue", identity),
    ("_objc_retainBlock", identity),
    ("_objc_opt_self", identity),
];

fn msg_send(call: &mut HostCall<'_>) -> u64 {
    let receiver = call.arg(0);
    let selector = call.arg(1);
    send(call, receiver, selector)
}

/// `objc_msgSendSuper2` passes `struct objc_super { id receiver; Class
/// current_class; }`, and lookup starts at the *superclass* of
/// `current_class`.
fn msg_send_super2(call: &mut HostCall<'_>) -> u64 {
    let super_pointer = call.arg(1);
    let (receiver, current) = {
        let mut guest_mem = GuestMem::new(call.mem);
        let receiver = guest_mem.read::<u64>(super_pointer).unwrap_or(0);
        let current = guest_mem.read::<u64>(super_pointer + 8).unwrap_or(0);
        (receiver, current & !0b111)
    };
    let selector = call.arg(2);
    let superclass = call
        .objc
        .classes
        .get(&current)
        .map(|class| class.superclass)
        .unwrap_or(0);
    if superclass == 0 {
        return 0;
    }
    let arguments = call.args;
    let found = call.objc.lookup(call.mem, superclass, selector);
    match found {
        Some(HOST_METHOD_MARKER) | None => call
            .call_host_method(receiver, selector, &arguments[1..])
            .unwrap_or(0),
        Some(implementation) => {
            call.jump = Some(implementation);
            0
        }
    }
}

fn send(call: &mut HostCall<'_>, receiver: u64, selector: u64) -> u64 {
    if receiver == 0 || selector == 0 {
        return 0;
    }
    let class = call.objc.class_of(call.mem, receiver);
    let arguments = call.args;
    // A method the emulator implements itself answers in place; anything else
    // is guest code, and the CPU continues there with the registers untouched.
    if let Some(value) = call.call_host_method(receiver, selector, &arguments[1..]) {
        return value;
    }
    let found = call.objc.lookup(call.mem, class, selector);
    match found {
        Some(HOST_METHOD_MARKER) => 0,
        Some(implementation) => {
            call.jump = Some(implementation);
            0
        }
        None => {
            let name = call.objc.selector_name(call.mem, selector);
            let class_name = call
                .objc
                .name_of(class)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{class:#x}"));
            log_dbg!("{class_name} does not respond to -{name}");
            0
        }
    }
}

fn get_class(call: &mut HostCall<'_>) -> u64 {
    let name = call.objc.selector_name(call.mem, call.arg(0));
    call.objc.class_named(&name).unwrap_or(0)
}

fn sel_register_name(call: &mut HostCall<'_>) -> u64 {
    let name = call.objc.selector_name(call.mem, call.arg(0));
    call.objc.register_selector(call.mem, &name)
}

fn sel_get_name(call: &mut HostCall<'_>) -> u64 {
    call.arg(0)
}

fn object_get_class(call: &mut HostCall<'_>) -> u64 {
    call.objc.class_of(call.mem, call.arg(0))
}

fn class_get_name(call: &mut HostCall<'_>) -> u64 {
    let class = call.arg(0);
    let name = call
        .objc
        .name_of(class)
        .map(str::to_owned)
        .unwrap_or_default();
    call.objc.register_selector(call.mem, &name)
}

fn class_get_superclass(call: &mut HostCall<'_>) -> u64 {
    call.objc
        .classes
        .get(&call.arg(0))
        .map(|class| class.superclass)
        .unwrap_or(0)
}

fn identity(call: &mut HostCall<'_>) -> u64 {
    call.arg(0)
}

/// Reference counting is not modelled yet, so `release` keeps the object
/// alive and only reports that nothing was done.
fn release(call: &mut HostCall<'_>) -> u64 {
    let _ = call;
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_cells_are_pointer_or_string() {
        let mut mem = Mem::new();
        let string = GuestMem::new(&mut mem).alloc(8);
        let _ = GuestMem::new(&mut mem).write_bytes(string, b"_alloc\0");
        // A plain pointer to the string is used as-is.
        assert_eq!(read_selector_cell(&mut mem, string), string);
    }

    #[test]
    fn host_classes_are_readable_from_guest_memory() {
        let mut mem = Mem::new();
        let mut runtime = Runtime::default();
        runtime.next_class_address = 0x4000_0000;
        let class = runtime.define_host_class(&mut mem, "NSObject", 0);
        assert_eq!(runtime.class_named("NSObject"), Some(class));
        assert_eq!(runtime.class_of(&mut mem, class), class);
        assert_eq!(runtime.name_of(class), Some("NSObject"));
    }
}
