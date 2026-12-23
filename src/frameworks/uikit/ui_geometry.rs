//! `UIGeometry.h`
//!
//! See also [crate::frameworks::core_graphics::cg_geometry].

use crate::abi::{impl_GuestRet_for_large_struct, GuestArg};
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string;
use crate::mem::{ConstVoidPtr, GuestUSize, MutVoidPtr, Ptr, SafeRead};
use crate::objc::{autorelease, id, nil};
use crate::Environment;
use std::collections::HashMap;

/// Allocate a 16-byte block of zeros and return a pointer to it. This matches
/// the in-memory layout of `UIEdgeInsets { top, left, bottom, right }` where
/// each field is a 4-byte CGFloat. The block is leaked once at first lookup,
/// matching how Apple's UIKit exposes it.
fn ui_edge_insets_zero(env: &mut Environment) -> ConstVoidPtr {
    let ptr = env.mem.alloc(16);
    // Memory from `alloc` is uninitialized; explicitly zero it.
    for i in 0..16 {
        env.mem.write(ptr.cast::<u8>() + i, 0u8);
    }
    Ptr::from_bits(ptr.to_bits())
}

/// `UIEdgeInsets` — `{ top, left, bottom, right }`, four CGFloats passed by
/// value. See [ui_edge_insets_zero] for the layout Apple exposes as
/// `UIEdgeInsetsZero`.
#[derive(Copy, Clone, Debug, Default)]
#[repr(C, packed)]
pub struct UIEdgeInsets {
    pub top: CGFloat,
    pub left: CGFloat,
    pub bottom: CGFloat,
    pub right: CGFloat,
}
unsafe impl SafeRead for UIEdgeInsets {}
impl_GuestRet_for_large_struct!(UIEdgeInsets);
impl GuestArg for UIEdgeInsets {
    const REG_COUNT: usize = 4;
    fn from_regs(regs: &[u32]) -> Self {
        UIEdgeInsets {
            top: GuestArg::from_regs(&regs[0..1]),
            left: GuestArg::from_regs(&regs[1..2]),
            bottom: GuestArg::from_regs(&regs[2..3]),
            right: GuestArg::from_regs(&regs[3..4]),
        }
    }
    fn to_regs(self, regs: &mut [u32]) {
        GuestArg::to_regs(self.top, &mut regs[0..1]);
        GuestArg::to_regs(self.left, &mut regs[1..2]);
        GuestArg::to_regs(self.bottom, &mut regs[2..3]);
        GuestArg::to_regs(self.right, &mut regs[3..4]);
    }
}

#[derive(Copy, Clone, Debug, Default)]
#[repr(C, packed)]
pub struct UIOffset {
    pub horizontal: CGFloat,
    pub vertical: CGFloat,
}
unsafe impl SafeRead for UIOffset {}
impl_GuestRet_for_large_struct!(UIOffset);
impl GuestArg for UIOffset {
    const REG_COUNT: usize = 2;

    fn from_regs(regs: &[u32]) -> Self {
        Self {
            horizontal: f32::from_bits(regs[0]),
            vertical: f32::from_bits(regs[1]),
        }
    }

    fn to_regs(self, regs: &mut [u32]) {
        regs[0] = self.horizontal.to_bits();
        regs[1] = self.vertical.to_bits();
    }
}

#[derive(Default)]
pub struct State {
    pub default_malloc_zone: Option<MutVoidPtr>,
    /// `NSAllocateMemoryPages` blocks: page-aligned address given to the guest
    /// -> the raw allocation to free later.
    memory_pages: HashMap<u32, MutVoidPtr>,
}

// Apple's documentation says all of these return zeroes if the input is not
// well-formed. A nil string counts as not well-formed.
pub fn CGPointFromString(env: &mut Environment, string: id) -> CGPoint {
    if string == nil {
        return CGPoint::default();
    }
    // TODO: avoid copy
    ns_string::to_rust_string(env, string)
        .parse()
        .unwrap_or_default()
}
pub fn CGSizeFromString(env: &mut Environment, string: id) -> CGSize {
    if string == nil {
        return CGSize::default();
    }
    // TODO: avoid copy
    ns_string::to_rust_string(env, string)
        .parse()
        .unwrap_or_default()
}
pub fn CGRectFromString(env: &mut Environment, string: id) -> CGRect {
    if string == nil {
        return CGRect::default();
    }
    // TODO: avoid copy
    ns_string::to_rust_string(env, string)
        .parse()
        .unwrap_or_default()
}

/// `UIEdgeInsets UIEdgeInsetsFromString(NSString *string)`
/// Parses UIKit's `{top, left, bottom, right}` representation. Apple
/// documents that malformed input produces `UIEdgeInsetsZero`.
/// <https://developer.apple.com/documentation/uikit/uiedgeinsetsfromstring>
pub fn UIEdgeInsetsFromString(env: &mut Environment, string: id) -> UIEdgeInsets {
    if string == nil {
        return UIEdgeInsets::default();
    }
    let raw = ns_string::to_rust_string(env, string);
    let trimmed = raw.trim().trim_start_matches('{').trim_end_matches('}');
    // Every part must parse: dropping bad parts could turn a malformed
    // string into a valid-looking one.
    let values: Option<Vec<f32>> = trimmed
        .split(',')
        .map(|part| part.trim().parse::<f32>().ok())
        .collect();
    match values {
        Some(v) if v.len() == 4 => UIEdgeInsets {
            top: v[0],
            left: v[1],
            bottom: v[2],
            right: v[3],
        },
        _ => UIEdgeInsets::default(),
    }
}

pub fn NSStringFromCGPoint(env: &mut Environment, point: CGPoint) -> id {
    let s = ns_string::from_rust_string(env, point.to_string());
    autorelease(env, s)
}
pub fn NSStringFromCGSize(env: &mut Environment, size: CGSize) -> id {
    let s = ns_string::from_rust_string(env, size.to_string());
    autorelease(env, s)
}
pub fn NSStringFromCGRect(env: &mut Environment, rect: CGRect) -> id {
    let s = ns_string::from_rust_string(env, rect.to_string());
    autorelease(env, s)
}

// Apple's
// <https://developer.apple.com/documentation/uikit/1624473-nsstringfromuiedgeinsets>:
// "Returns a string formatted to contain the data from an edge insets data
// structure", e.g. `{1, 2, 3, 4}` for top, left, bottom, right.
pub fn NSStringFromUIEdgeInsets(env: &mut Environment, insets: UIEdgeInsets) -> id {
    // `UIEdgeInsets` is `repr(packed)`, so reading the fields into locals
    // before formatting avoids taking references to unaligned fields.
    let UIEdgeInsets {
        top,
        left,
        bottom,
        right,
    } = insets;
    let s = ns_string::from_rust_string(env, format!("{{{top}, {left}, {bottom}, {right}}}"));
    autorelease(env, s)
}

fn NSDefaultMallocZone(env: &mut Environment) -> MutVoidPtr {
    if let Some(ptr) = env.framework_state.uikit.ui_geometry.default_malloc_zone {
        return ptr;
    }
    let ptr = env.mem.alloc(4);
    env.framework_state.uikit.ui_geometry.default_malloc_zone = Some(ptr);
    log_dbg!("NSDefaultMallocZone: allocated dummy zone at {:?}", ptr);
    ptr
}

const PAGE_SIZE: u32 = 4096;

/// `void *NSAllocateMemoryPages(NSUInteger bytes)`
/// Returns zero-filled, page-aligned memory, rounded up to whole pages (as
/// `vm_allocate` does). The guest allocator only promises small alignment,
/// so this over-allocates by one page and aligns the pointer by hand.
fn NSAllocateMemoryPages(env: &mut Environment, bytes: GuestUSize) -> MutVoidPtr {
    if bytes == 0 {
        return Ptr::null();
    }
    let Some(rounded) = bytes
        .checked_add(PAGE_SIZE - 1)
        .map(|n| n & !(PAGE_SIZE - 1))
    else {
        return Ptr::null();
    };
    let Some(total) = rounded.checked_add(PAGE_SIZE) else {
        return Ptr::null();
    };

    let raw: MutVoidPtr = env.mem.alloc(total);
    env.mem.bytes_at_mut(raw.cast(), total).fill(0);

    let aligned = (raw.to_bits() as u64 + (PAGE_SIZE as u64 - 1)) & !(PAGE_SIZE as u64 - 1);
    let Ok(aligned) = u32::try_from(aligned) else {
        env.mem.free(raw);
        return Ptr::null();
    };

    env.framework_state
        .uikit
        .ui_geometry
        .memory_pages
        .insert(aligned, raw);
    log_dbg!("NSAllocateMemoryPages({}) => {:#x}", bytes, aligned);
    Ptr::from_bits(aligned)
}

/// `void NSDeallocateMemoryPages(void *ptr, NSUInteger bytes)`
/// `bytes` is not needed: the block is looked up by address.
fn NSDeallocateMemoryPages(env: &mut Environment, ptr: MutVoidPtr, _bytes: GuestUSize) {
    if ptr.is_null() {
        return;
    }
    let raw = env
        .framework_state
        .uikit
        .ui_geometry
        .memory_pages
        .remove(&ptr.to_bits());
    match raw {
        Some(raw) => env.mem.free(raw),
        None => {
            log!(
                "Warning: NSDeallocateMemoryPages({:?}) is not a block from NSAllocateMemoryPages, ignoring",
                ptr
            );
        }
    }
}

// Legacy UIKit geometry exports. Keep rotations and scale factors intact
// when aligning a view's translation to whole points.
// https://github.com/PoomSmart/IDAObjcTypes/blob/master/UIKit/UIKit.h
fn UIIntegralTransform(_env: &mut Environment, mut t: CGAffineTransform) -> CGAffineTransform {
    t.tx = t.tx.round();
    t.ty = t.ty.round();
    t
}

fn UIRectCenteredIntegralRect(_env: &mut Environment, mut rect: CGRect, bounds: CGRect) -> CGRect {
    rect.origin.x = (bounds.origin.x + (bounds.size.width - rect.size.width) / 2.0).round();
    rect.origin.y = (bounds.origin.y + (bounds.size.height - rect.size.height) / 2.0).round();
    rect
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(UIIntegralTransform(_)),
    export_c_func!(UIRectCenteredIntegralRect(_, _)),
    export_c_func!(CGPointFromString(_)),
    export_c_func!(CGSizeFromString(_)),
    export_c_func!(CGRectFromString(_)),
    export_c_func!(UIEdgeInsetsFromString(_)),
    export_c_func!(NSStringFromCGPoint(_)),
    export_c_func!(NSStringFromCGSize(_)),
    export_c_func!(NSStringFromCGRect(_)),
    export_c_func!(NSStringFromUIEdgeInsets(_)),
    export_c_func!(NSDefaultMallocZone()),
    export_c_func!(NSAllocateMemoryPages(_)),
    export_c_func!(NSDeallocateMemoryPages(_, _)),
];

pub const CONSTANTS: ConstantExports = &[(
    "_UIEdgeInsetsZero",
    HostConstant::Custom(ui_edge_insets_zero),
)];
