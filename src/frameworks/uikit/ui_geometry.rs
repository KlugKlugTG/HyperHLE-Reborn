//! `UIGeometry.h`
//!
//! See also [crate::frameworks::core_graphics::cg_geometry].

use crate::abi::{impl_GuestRet_for_large_struct, GuestArg};
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::core_graphics::cg_affine_transform::{
    CGAffineTransform, CGAffineTransformIdentity,
};
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::ns_string;
use crate::mem::{ConstVoidPtr, MutVoidPtr, Ptr, SafeRead};
use crate::objc::{autorelease, id, nil};
use crate::Environment;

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
}

// Apple's documentation says all of these return zeroes if the input is not
// well-formed.
pub fn CGPointFromString(env: &mut Environment, string: id) -> CGPoint {
    // TODO: avoid copy
    ns_string::to_rust_string(env, string)
        .parse()
        .unwrap_or_default()
}
pub fn CGSizeFromString(env: &mut Environment, string: id) -> CGSize {
    // TODO: avoid copy
    ns_string::to_rust_string(env, string)
        .parse()
        .unwrap_or_default()
}
pub fn CGRectFromString(env: &mut Environment, string: id) -> CGRect {
    // TODO: avoid copy
    ns_string::to_rust_string(env, string)
        .parse()
        .unwrap_or_default()
}

/// `CGAffineTransform CGAffineTransformFromString(NSString *string)`
/// Parses `[a, b, c, d, tx, ty]`. Apple documents that malformed input
/// produces the identity transform. Curly brackets, as in the other strings
/// for geometry, work too: Blosics passes the positions in its levels so.
/// <https://developer.apple.com/documentation/uikit/nscoder/cgaffinetransform(for:)>
fn CGAffineTransformFromString(env: &mut Environment, string: id) -> CGAffineTransform {
    if string == nil {
        return CGAffineTransformIdentity;
    }
    parse_affine_transform(&ns_string::to_rust_string(env, string))
        .unwrap_or(CGAffineTransformIdentity)
}

fn parse_affine_transform(string: &str) -> Option<CGAffineTransform> {
    let values = string.trim();
    let values = match values.strip_prefix('[') {
        Some(values) => values.strip_suffix(']')?,
        None => values.strip_prefix('{')?.strip_suffix('}')?,
    };
    let values: Vec<f32> = values
        .split(',')
        .map(|value| value.trim().parse().ok())
        .collect::<Option<_>>()?;
    let [a, b, c, d, tx, ty] = values[..] else {
        return None;
    };
    Some(CGAffineTransform { a, b, c, d, tx, ty })
}

fn affine_transform_to_string(transform: CGAffineTransform) -> String {
    let CGAffineTransform { a, b, c, d, tx, ty } = transform;
    format!("[{a}, {b}, {c}, {d}, {tx}, {ty}]")
}

/// The reverse of [CGAffineTransformFromString].
/// <https://developer.apple.com/documentation/uikit/nscoder/string(for:)>
fn NSStringFromCGAffineTransform(env: &mut Environment, transform: CGAffineTransform) -> id {
    let s = ns_string::from_rust_string(env, affine_transform_to_string(transform));
    autorelease(env, s)
}

/// `UIEdgeInsets UIEdgeInsetsFromString(NSString *string)`
/// Parses UIKit's `{top, left, bottom, right}` representation. Apple
/// documents that malformed input produces `UIEdgeInsetsZero`.
/// <https://developer.apple.com/documentation/uikit/uiedgeinsetsfromstring>
pub fn UIEdgeInsetsFromString(env: &mut Environment, string: id) -> UIEdgeInsets {
    let raw = ns_string::to_rust_string(env, string);
    let trimmed = raw.trim().trim_start_matches('{').trim_end_matches('}');
    let values: Vec<f32> = trimmed
        .split(',')
        .filter_map(|part| part.trim().parse::<f32>().ok())
        .collect();
    if values.len() != 4 {
        return UIEdgeInsets::default();
    }
    UIEdgeInsets {
        top: values[0],
        left: values[1],
        bottom: values[2],
        right: values[3],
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
    export_c_func!(CGAffineTransformFromString(_)),
    export_c_func!(UIEdgeInsetsFromString(_)),
    export_c_func!(NSStringFromCGPoint(_)),
    export_c_func!(NSStringFromCGSize(_)),
    export_c_func!(NSStringFromCGRect(_)),
    export_c_func!(NSStringFromCGAffineTransform(_)),
    export_c_func!(NSStringFromUIEdgeInsets(_)),
    export_c_func!(NSDefaultMallocZone()),
];

pub const CONSTANTS: ConstantExports = &[(
    "_UIEdgeInsetsZero",
    HostConstant::Custom(ui_edge_insets_zero),
)];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affine_transform_strings() {
        let transform = CGAffineTransform {
            a: 0.5,
            b: -1.0,
            c: 1.0,
            d: 0.25,
            tx: 12.0,
            ty: -7.5,
        };
        let text = "[0.5, -1, 1, 0.25, 12, -7.5]";
        assert_eq!(affine_transform_to_string(transform), text);
        assert_eq!(parse_affine_transform(text), Some(transform));
        assert_eq!(
            parse_affine_transform("[0.5,-1,1,0.25,12,-7.5]"),
            Some(transform)
        );
        assert_eq!(parse_affine_transform("[1, 0, 0, 1, 0]"), None);
        assert_eq!(
            parse_affine_transform("{0.5,-1,1,0.25,12,-7.5}"),
            Some(transform)
        );
        assert_eq!(parse_affine_transform("{1, 0, 0, 1, 0, 0]"), None);
        assert_eq!(parse_affine_transform(""), None);
    }
}
