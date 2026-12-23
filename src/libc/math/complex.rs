/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Double-complex compiler builtins for the Darwin ARM soft-float ABI.
//! See https://github.com/llvm/llvm-project/tree/main/compiler-rt/lib/builtins

use crate::abi::GuestRet;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Complex {
    pub real: f64,
    pub imag: f64,
}

// Darwin ARM returns a C double _Complex in r0-r3. Treating it as a
// two-field struct would consume r0 for a hidden pointer and shift all
// four arguments, including the two doubles passed on the stack.
impl GuestRet for Complex {
    fn from_regs(regs: &[u32]) -> Self {
        Self {
            real: f64::from_regs(regs),
            imag: f64::from_regs(&regs[2..]),
        }
    }

    fn to_regs(self, regs: &mut [u32]) {
        self.real.to_regs(regs);
        self.imag.to_regs(&mut regs[2..]);
    }
}

fn unit_if_infinite(x: f64) -> f64 {
    (if x.is_infinite() { 1.0_f64 } else { 0.0 }).copysign(x)
}

fn zero_if_nan(x: f64) -> f64 {
    if x.is_nan() {
        0.0_f64.copysign(x)
    } else {
        x
    }
}

pub(super) fn multiply(a: f64, b: f64, c: f64, d: f64) -> Complex {
    let (ac, bd, ad, bc) = (a * c, b * d, a * d, b * c);
    let result = Complex {
        real: ac - bd,
        imag: ad + bc,
    };
    if !result.real.is_nan() || !result.imag.is_nan() {
        return result;
    }

    // Recover the direction of an infinite product lost to inf * 0,
    // NaN components or overflow of an intermediate product.
    let lhs_inf = a.is_infinite() || b.is_infinite();
    let rhs_inf = c.is_infinite() || d.is_infinite();
    if !lhs_inf && !rhs_inf && ![ac, bd, ad, bc].into_iter().any(f64::is_infinite) {
        return result;
    }
    let normalize = |x, inf| {
        if inf {
            unit_if_infinite(x)
        } else {
            zero_if_nan(x)
        }
    };
    let (a, b) = (normalize(a, lhs_inf), normalize(b, lhs_inf));
    let (c, d) = (normalize(c, rhs_inf), normalize(d, rhs_inf));
    Complex {
        real: f64::INFINITY * (a * c - b * d),
        imag: f64::INFINITY * (a * d + b * c),
    }
}

// The divisor's exponent can be as low as -1074. Split the exact power
// of two into normal factors to avoid overflowing the scaling factor.
fn scale(value: f64, exponent: i32) -> f64 {
    let power = |e: i32| f64::from_bits(((e + 1023) as u64) << 52);
    let half = exponent / 2;
    value * power(half) * power(exponent - half)
}

pub(super) fn divide(a: f64, b: f64, c: f64, d: f64) -> Complex {
    let magnitude = c.abs().max(d.abs());
    let exponent = if magnitude.is_finite() && magnitude != 0.0 {
        super::ilogb_impl(magnitude)
    } else {
        0
    };
    let (c, d) = (scale(c, -exponent), scale(d, -exponent));
    let norm = c * c + d * d;
    let result = Complex {
        real: scale((a * c + b * d) / norm, -exponent),
        imag: scale((b * c - a * d) / norm, -exponent),
    };
    if !result.real.is_nan() || !result.imag.is_nan() {
        return result;
    }

    if norm == 0.0 && (!a.is_nan() || !b.is_nan()) {
        let infinity = f64::INFINITY.copysign(c);
        Complex {
            real: infinity * a,
            imag: infinity * b,
        }
    } else if (a.is_infinite() || b.is_infinite()) && c.is_finite() && d.is_finite() {
        let (a, b) = (unit_if_infinite(a), unit_if_infinite(b));
        Complex {
            real: f64::INFINITY * (a * c + b * d),
            imag: f64::INFINITY * (b * c - a * d),
        }
    } else if magnitude.is_infinite() && a.is_finite() && b.is_finite() {
        let (c, d) = (unit_if_infinite(c), unit_if_infinite(d));
        Complex {
            real: 0.0 * (a * c + b * d),
            imag: 0.0 * (b * c - a * d),
        }
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complex_return_uses_four_registers() {
        let mut regs = [0x12345678; 5];
        let value = Complex { real: 11., imag: -2. };
        value.to_regs(&mut regs);
        assert_eq!(regs, [0, 0x40260000, 0, 0xc0000000, 0x12345678]);
        assert_eq!(Complex::from_regs(&regs), value);
        assert_eq!(Complex::SIZE_IN_MEM, None);
    }

    #[test]
    fn double_complex_arithmetic() {
        assert_eq!(
            multiply(3., 4., 1., -2.),
            Complex {
                real: 11.,
                imag: -2.
            }
        );
        assert_eq!(
            divide(3., 4., 1., -2.),
            Complex {
                real: -1.,
                imag: 2.
            }
        );
        for n in [f64::from_bits(1), 1e-300, 1e300] {
            assert_eq!(divide(n, n, n, n), Complex { real: 1., imag: 0. });
        }
    }

    #[test]
    fn non_finite_components() {
        let inf = f64::INFINITY;
        assert_eq!(
            divide(1., -2., -0., 0.),
            Complex {
                real: -inf,
                imag: inf
            }
        );
        assert_eq!(divide(1., 2., inf, inf), Complex { real: 0., imag: 0. });
        assert_eq!(
            multiply(inf, f64::NAN, 1., -1.),
            Complex {
                real: inf,
                imag: -inf
            }
        );
        assert!(divide(0., 0., 0., 0.).real.is_nan());
    }
}
