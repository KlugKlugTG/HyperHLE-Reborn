/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Function-based axial and radial shadings.
//! https://developer.apple.com/library/archive/documentation/GraphicsImaging/Conceptual/drawingwithquartz2d/dq_shadings/dq_shadings.html

use super::cg_color_space::{
    kCGColorSpaceModelCMYK, kCGColorSpaceModelMonochrome, kCGColorSpaceModelRGB,
    CGColorSpaceGetModel, CGColorSpaceGetNumberOfComponents, CGColorSpaceRef, CGColorSpaceRelease,
    CGColorSpaceRetain,
};
use super::cg_context::{draw_gradient, radial_gradient_parameter, CGContextRef};
use super::cg_function::{
    evaluate, CGFunctionHostObject, CGFunctionRef, CGFunctionRelease, CGFunctionRetain,
};
use super::{CGFloat, CGPoint};
use crate::dyld::{export_c_func, FunctionExports};
use crate::frameworks::core_foundation::{cf_type::CFTypeID, CFRelease, CFRetain, CFTypeRef};
use crate::objc::{nil, objc_classes, ClassExports, HostObject};
use crate::Environment;

type CGShadingRef = CFTypeRef;

#[derive(Clone, Copy, Default)]
struct Shading {
    space: CGColorSpaceRef,
    start: CGPoint,
    end: CGPoint,
    radii: Option<(CGFloat, CGFloat)>,
    function: CGFunctionRef,
    options: u32,
}
impl HostObject for Shading {}

pub const CLASSES: ClassExports = objc_classes! {
(env, this, _cmd);

@implementation _touchHLE_CGShading: NSObject
- (())dealloc {
    let shading = *env.objc.borrow::<Shading>(this);
    CGFunctionRelease(env, shading.function);
    CGColorSpaceRelease(env, shading.space);
    env.objc.dealloc_object(this, &mut env.mem)
}
@end
};

impl Shading {
    fn create(self, env: &mut Environment) -> CGShadingRef {
        if self.function == nil
            || ![self.start.x, self.start.y, self.end.x, self.end.y].iter().all(|x| x.is_finite())
            || !matches!(
                CGColorSpaceGetModel(env, self.space),
                kCGColorSpaceModelMonochrome | kCGColorSpaceModelRGB | kCGColorSpaceModelCMYK
            )
        {
            return nil;
        }
        let outputs = CGColorSpaceGetNumberOfComponents(env, self.space) + 1;
        let f = env.objc.borrow::<CGFunctionHostObject>(self.function);
        if f.domain_dimension != 1 || f.range_dimension != outputs {
            return nil;
        }
        CGFunctionRetain(env, self.function);
        CGColorSpaceRetain(env, self.space);
        let class = env.objc.get_known_class("_touchHLE_CGShading", &mut env.mem);
        env.objc.alloc_object(class, Box::new(self), &mut env.mem)
    }

    fn parameter(&self, p: CGPoint) -> Option<CGFloat> {
        if let Some((r0, r1)) = self.radii {
            return radial_gradient_parameter(p, self.start, r0, self.end, r1, self.options);
        }
        let dx = self.end.x - self.start.x;
        let dy = self.end.y - self.start.y;
        let t = ((p.x - self.start.x) * dx + (p.y - self.start.y) * dy) / (dx * dx + dy * dy);
        if !t.is_finite()
            || (t < 0.0 && self.options & 1 == 0)
            || (t > 1.0 && self.options & 2 == 0)
        {
            return None;
        }
        Some(t.clamp(0.0, 1.0))
    }
}

fn CGShadingCreateAxial(
    env: &mut Environment,
    space: CGColorSpaceRef,
    start: CGPoint,
    end: CGPoint,
    function: CGFunctionRef,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    Shading {
        space,
        start,
        end,
        radii: None,
        function,
        options: u32::from(extend_start) | (u32::from(extend_end) << 1),
    }
    .create(env)
}

#[allow(clippy::too_many_arguments)]
fn CGShadingCreateRadial(
    env: &mut Environment,
    space: CGColorSpaceRef,
    start: CGPoint,
    start_radius: CGFloat,
    end: CGPoint,
    end_radius: CGFloat,
    function: CGFunctionRef,
    extend_start: bool,
    extend_end: bool,
) -> CGShadingRef {
    if ![start_radius, end_radius].iter().all(|r| r.is_finite() && *r >= 0.0) {
        return nil;
    }
    Shading {
        space,
        start,
        end,
        radii: Some((start_radius, end_radius)),
        function,
        options: u32::from(extend_start) | (u32::from(extend_end) << 1),
    }
    .create(env)
}

fn CGShadingGetTypeID(env: &mut Environment) -> CFTypeID {
    let class = env.objc.get_known_class("_touchHLE_CGShading", &mut env.mem);
    class.to_bits() as CFTypeID
}

fn CGShadingRetain(env: &mut Environment, shading: CGShadingRef) -> CGShadingRef {
    if shading == nil {
        nil
    } else {
        CFRetain(env, shading)
    }
}

fn CGShadingRelease(env: &mut Environment, shading: CGShadingRef) {
    if shading != nil {
        CFRelease(env, shading);
    }
}

fn CGContextDrawShading(env: &mut Environment, context: CGContextRef, shading: CGShadingRef) {
    if context == nil || shading == nil {
        return;
    }
    let s = *env.objc.borrow::<Shading>(shading);
    // Sample the guest function before borrowing the bitmap. Interpolate
    // between samples to avoid crossing the guest ABI for every pixel.
    const STEPS: usize = 256;
    let mut table = [[0.0; 4]; STEPS + 1];
    for (i, rgba) in table.iter_mut().enumerate() {
        let color = evaluate(env, s.function, &[i as CGFloat / STEPS as CGFloat]);
        *rgba = match *color.as_slice() {
            [w, a] => [w, w, w, a],
            [r, g, b, a] => [r, g, b, a],
            [c, m, y, k, a] => [
                (1.0 - c) * (1.0 - k),
                (1.0 - m) * (1.0 - k),
                (1.0 - y) * (1.0 - k),
                a,
            ],
            _ => return,
        };
    }
    let sample = |t: CGFloat| {
        let index = t * STEPS as CGFloat;
        let lo = (index as usize).min(STEPS - 1);
        let f = index - lo as CGFloat;
        let [r, g, b, a]: [CGFloat; 4] = std::array::from_fn(|i| {
            table[lo][i] + (table[lo + 1][i] - table[lo][i]) * f
        });
        (r, g, b, a)
    };
    draw_gradient(env, context, |p| s.parameter(p), sample);
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CGShadingCreateAxial(_, _, _, _, _, _)),
    export_c_func!(CGShadingCreateRadial(_, _, _, _, _, _, _, _)),
    export_c_func!(CGShadingGetTypeID()),
    export_c_func!(CGShadingRetain(_)),
    export_c_func!(CGShadingRelease(_)),
    export_c_func!(CGContextDrawShading(_, _)),
];

#[test]
fn axial_projection_and_radial_distance_observe_extensions() {
    let mut shading = Shading {
        end: CGPoint { x: 2.0, y: 0.0 },
        options: 1,
        ..Default::default()
    };
    let point = CGPoint { x: 1.0, y: 2.0 };
    assert_eq!(shading.parameter(point), Some(0.5));
    assert_eq!(shading.parameter(CGPoint { x: -1.0, y: 0.0 }), Some(0.0));
    assert_eq!(shading.parameter(CGPoint { x: 3.0, y: 0.0 }), None);
    shading.end = shading.start;
    shading.radii = Some((0.0, 2.0));
    assert_eq!(shading.parameter(point), None);
    shading.options = 2;
    assert_eq!(shading.parameter(point), Some(1.0));
}

#[test]
fn shading_owns_color_space_and_evaluates_retained_guest_function() {
    use super::cg_bitmap_context::{CGBitmapContextCreate, CGBitmapContextGetData};
    use super::cg_color_space::CGColorSpaceCreateDeviceRGB;
    use super::cg_context::CGContextRelease;
    use super::cg_function::CGFunctionCreate;
    use super::cg_image::kCGImageAlphaPremultipliedLast;
    use crate::frameworks::core_foundation::cf_type::CFGetTypeID;
    use crate::mem::{ConstPtr, MutPtr, MutVoidPtr};

    fn ramp(env: &mut Environment, _: MutVoidPtr, input: ConstPtr<f32>, output: MutPtr<f32>) {
        let t = env.mem.read(input);
        env.mem.write(output, t * t);
        env.mem.write(output + 1, 0.0);
        env.mem.write(output + 2, 1.0 - t);
        env.mem.write(output + 3, 1.0);
    }

    let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
    let options = crate::options::Options {
        headless: true,
        popup_errors: false,
        ..Default::default()
    };
    let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
    let mut env = Environment::new_without_app(options, icon).unwrap();
    let callback = env.dyld.create_guest_function(
        &mut env.mem,
        "[test shading]",
        &(ramp as fn(&mut Environment, MutVoidPtr, ConstPtr<f32>, MutPtr<f32>)),
    );
    let callbacks: MutPtr<u32> = env.mem.alloc(12).cast();
    env.mem.write(callbacks, 0);
    env.mem.write(callbacks + 1, callback.to_ptr().to_bits());
    env.mem.write(callbacks + 2, 0);
    let f = CGFunctionCreate(
        &mut env, MutVoidPtr::null(), 1, ConstPtr::null(), 4, ConstPtr::null(),
        callbacks.cast_const().cast(),
    );
    env.mem.free(callbacks.cast());
    let space = CGColorSpaceCreateDeviceRGB(&mut env);
    let context = CGBitmapContextCreate(
        &mut env, MutVoidPtr::null(), 3, 1, 8, 12, space, kCGImageAlphaPremultipliedLast,
    );
    let center = CGPoint { x: 0.5, y: 0.5 };
    let s = CGShadingCreateRadial(&mut env, space, center, 0.0, center, 2.0, f, false, false);
    assert_ne!(s, nil);
    assert_eq!(CGShadingGetTypeID(&mut env), CFGetTypeID(&mut env, s));
    CGFunctionRelease(&mut env, f);
    CGColorSpaceRelease(&mut env, space);
    assert_eq!(CGShadingRetain(&mut env, s), s);
    CGShadingRelease(&mut env, s);
    CGContextDrawShading(&mut env, context, s);
    let data: MutPtr<u8> = CGBitmapContextGetData(&mut env, context).cast();
    assert_eq!(env.mem.read(data), 0);
    assert!((62..=65).contains(&env.mem.read(data + 4)));
    assert!(env.mem.read(data + 8) >= 254);
    CGShadingRelease(&mut env, s);
    assert!(env.objc.get_host_object(f).is_none());
    assert!(env.objc.get_host_object(space).is_none());
    CGContextRelease(&mut env, context);
}
