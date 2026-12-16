/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSDecimalNumber` and `NSDecimal`.

use super::ns_string::{from_rust_string, to_rust_string};
use super::NSUInteger;
use crate::frameworks::foundation::{ns_string, NSInteger};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};

// MARK: - Rounding modes

type NSRoundingMode = NSUInteger;
const NSRoundPlain: NSRoundingMode = 0; // round half up
const NSRoundDown: NSRoundingMode = 1;
const NSRoundUp: NSRoundingMode = 2;
const NSRoundBankers: NSRoundingMode = 3; // round half to even

// MARK: - Calculation error codes

type NSCalculationError = NSUInteger;
const NSCalculationNoError: NSCalculationError = 0;
const NSCalculationLossOfPrecision: NSCalculationError = 1;
const NSCalculationUnderflow: NSCalculationError = 2;
const NSCalculationOverflow: NSCalculationError = 3;
const NSCalculationDivideByZero: NSCalculationError = 4;

// MARK: - Host object

/// Preserve decimal inputs exactly for formatting and rounding. Existing
/// arithmetic operations still use the floating-point approximation.
#[derive(Default)]
struct NSDecimalNumberHostObject {
    value: f64,
    exact: Option<NSDecimal>,
}
impl HostObject for NSDecimalNumberHostObject {}

// MARK: - NSDecimalNumberHandler host object

#[derive(Default)]
struct NSDecimalNumberHandlerHostObject {
    rounding_mode: NSRoundingMode,
    scale: i16,
    raise_on_exactness: bool,
    raise_on_overflow: bool,
    raise_on_underflow: bool,
    raise_on_divide_by_zero: bool,
}
impl HostObject for NSDecimalNumberHandlerHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// =========================================================================
// NSDecimalNumber
// =========================================================================

@implementation NSDecimalNumber: NSNumber

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSDecimalNumberHostObject::default());
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

// MARK: - Sentinel values

+ (id)zero {
    let n: id = msg![env; this alloc];
    env.objc.borrow_mut::<NSDecimalNumberHostObject>(n).value = 0.0;
    autorelease(env, n)
}

+ (id)one {
    let n: id = msg![env; this alloc];
    env.objc.borrow_mut::<NSDecimalNumberHostObject>(n).value = 1.0;
    autorelease(env, n)
}

+ (id)minimumDecimalNumber {
    let n: id = msg![env; this alloc];
    env.objc.borrow_mut::<NSDecimalNumberHostObject>(n).value = f64::MIN;
    autorelease(env, n)
}

+ (id)maximumDecimalNumber {
    let n: id = msg![env; this alloc];
    env.objc.borrow_mut::<NSDecimalNumberHostObject>(n).value = f64::MAX;
    autorelease(env, n)
}

// MARK: - Default behavior

+ (id)defaultBehavior {
    msg_class![env; NSDecimalNumberHandler defaultDecimalNumberHandler]
}

+ (id)notANumber {
    let n: id = msg![env; this alloc];
    env.objc.borrow_mut::<NSDecimalNumberHostObject>(n).value = f64::NAN;
    autorelease(env, n)
}

// MARK: - Constructors

+ (id)decimalNumberWithString:(id)string { // NSString*
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithString:string];
    autorelease(env, new)
}

+ (id)decimalNumberWithString:(id)string
                       locale:(id)_locale { // NSString*, id
    msg_class![env; NSDecimalNumber decimalNumberWithString:string]
}

+ (id)decimalNumberWithDecimal:(NSDecimal)decimal {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithDecimal:decimal];
    autorelease(env, new)
}

+ (id)decimalNumberWithMantissa:(u64)mantissa
                       exponent:(i16)exponent
                     isNegative:(bool)is_negative {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithMantissa:mantissa exponent:exponent isNegative:is_negative];
    autorelease(env, new)
}

- (id)initWithString:(id)string { // NSString*
    if string == nil {
        release(env, this);
        return nil;
    }
    let s = to_rust_string(env, string).into_owned();
    let decimal = NSDecimal::parse(&s);
    msg![env; this initWithDecimal:decimal]
}

- (id)initWithString:(id)string locale:(id)_locale {
    msg![env; this initWithString:string]
}

- (id)initWithDecimal:(NSDecimal)decimal {
    let host = env.objc.borrow_mut::<NSDecimalNumberHostObject>(this);
    host.exact = Some(decimal);
    host.value = decimal.string(".").parse().unwrap_or(f64::NAN);
    this
}

- (id)initWithMantissa:(u64)mantissa
              exponent:(i16)exponent
            isNegative:(bool)is_negative {
    let decimal = NSDecimal::new(mantissa.into(), exponent.into(), is_negative);
    msg![env; this initWithDecimal:decimal]
}

// Convenience init from double.
- (id)initWithDouble:(f64)value {
    env.objc.borrow_mut::<NSDecimalNumberHostObject>(this).value = value;
    this
}

- (())dealloc {
    env.objc.dealloc_object(this, &mut env.mem)
}

// MARK: - NSNumber primitive overrides

- (bool)boolValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value != 0.0
}

- (i32)intValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as i32
}

- (NSInteger)integerValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as NSInteger
}

- (i32)longValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as i32
}

- (i64)longLongValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as i64
}

- (u32)unsignedIntValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as u32
}

- (NSUInteger)unsignedIntegerValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as NSUInteger
}

- (u64)unsignedLongLongValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as u64
}

- (f32)floatValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as f32
}

- (f64)doubleValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value
}

- (i16)shortValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as i16
}

- (u16)unsignedShortValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as u16
}

- (i8)charValue {
    env.objc.borrow::<NSDecimalNumberHostObject>(this).value as i8
}

// MARK: - Arithmetic

- (id)decimalNumberByAdding:(id)other { // NSDecimalNumber*
    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let b = env.objc.borrow::<NSDecimalNumberHostObject>(other).value;
    let result = decimal_from_f64(env, a + b);
    autorelease(env, result)
}

- (id)decimalNumberBySubtracting:(id)other {
    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let b = env.objc.borrow::<NSDecimalNumberHostObject>(other).value;
    let result = decimal_from_f64(env, a - b);
    autorelease(env, result)
}

- (id)decimalNumberByMultiplyingBy:(id)other {
    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let b = env.objc.borrow::<NSDecimalNumberHostObject>(other).value;
    let result = decimal_from_f64(env, a * b);
    autorelease(env, result)
}

- (id)decimalNumberByDividingBy:(id)other {
    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let b = env.objc.borrow::<NSDecimalNumberHostObject>(other).value;
    if b == 0.0 {
        log!("NSDecimalNumber: divide by zero");
        return msg_class![env; NSDecimalNumber notANumber];
    }
    let result = decimal_from_f64(env, a / b);
    autorelease(env, result)
}

- (id)decimalNumberByRaisingToPower:(NSUInteger)power {
    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let result = decimal_from_f64(env, a.powi(power as i32));
    autorelease(env, result)
}

- (id)decimalNumberByMultiplyingByPowerOf10:(i16)power {
    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let result = decimal_from_f64(env, a * 10f64.powi(power as i32));
    autorelease(env, result)
}

// Arithmetic with behaviour (behaviour controls rounding/error — ignored here).
- (id)decimalNumberByAdding:(id)other withBehavior:(id)_behavior {
    msg![env; this decimalNumberByAdding:other]
}
- (id)decimalNumberBySubtracting:(id)other withBehavior:(id)_behavior {
    msg![env; this decimalNumberBySubtracting:other]
}
- (id)decimalNumberByMultiplyingBy:(id)other withBehavior:(id)_behavior {
    msg![env; this decimalNumberByMultiplyingBy:other]
}
- (id)decimalNumberByDividingBy:(id)other withBehavior:(id)_behavior {
    msg![env; this decimalNumberByDividingBy:other]
}
- (id)decimalNumberByRaisingToPower:(NSUInteger)power withBehavior:(id)_behavior {
    msg![env; this decimalNumberByRaisingToPower:power]
}
- (id)decimalNumberByMultiplyingByPowerOf10:(i16)power withBehavior:(id)_behavior {
    msg![env; this decimalNumberByMultiplyingByPowerOf10:power]
}

// MARK: - Rounding

- (id)decimalNumberByRoundingAccordingToBehavior:(id)behavior {
    let behavior: id = if behavior == nil {
        msg_class![env; NSDecimalNumber defaultBehavior]
    } else {
        behavior
    };
    let mode: NSRoundingMode = msg![env; behavior roundingMode];
    let scale: i16 = msg![env; behavior scale];
    let decimal: NSDecimal = msg![env; this decimalValue];
    let result = decimal.rounded(i32::from(scale), mode);
    msg_class![env; NSDecimalNumber decimalNumberWithDecimal:result]
}

// MARK: - Comparison

- (NSComparisonResult)compare:(id)other {
    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let b = env.objc.borrow::<NSDecimalNumberHostObject>(other).value;
    if a < b  { return -1; } // NSOrderedAscending
    if a > b  { return  1; } // NSOrderedDescending
    0                        // NSOrderedSame
}

- (bool)isEqual:(id)other {
    if this == other { return true; }
    if other == nil  { return false; }

    // ИСПРАВЛЕНИЕ: Безопасная проверка класса вместо try_borrow
    let other_class: crate::objc::Class = msg![env; other class];
    let ns_decimal_class = env.objc.get_known_class("NSDecimalNumber", &mut env.mem);
    if !env.objc.class_is_subclass_of(other_class, ns_decimal_class) {
        return false;
    }

    let a = env.objc.borrow::<NSDecimalNumberHostObject>(this).value;
    let b = env.objc.borrow::<NSDecimalNumberHostObject>(other).value;
    a == b
}

// MARK: - Accessors

- (NSDecimal)decimalValue {
    let host = env.objc.borrow::<NSDecimalNumberHostObject>(this);
    host.exact.unwrap_or_else(|| NSDecimal::parse(&format!("{:e}", host.value)))
}

- (id)objCType {
    // Type encoding for double.
    ns_string::get_static_str(env, "d")
}

// MARK: - String representation

- (id)stringValue {
    msg![env; this description]
}

- (id)descriptionWithLocale:(id)_locale {
    msg![env; this description]
}

- (id)description {
    let decimal: NSDecimal = msg![env; this decimalValue];
    let s = decimal.string(".");
    let ns = from_rust_string(env, s);
    autorelease(env, ns)
}

// MARK: - NSCopying

- (id)copyWithZone:(NSZonePtr)_zone {
    retain(env, this)
}

@end

// =========================================================================
// NSDecimalNumberHandler
// =========================================================================

@implementation NSDecimalNumberHandler: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(NSDecimalNumberHandlerHostObject {
        rounding_mode: NSRoundPlain,
        scale: 38,
        raise_on_exactness: false,
        raise_on_overflow: true,
        raise_on_underflow: true,
        raise_on_divide_by_zero: true,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (id)defaultDecimalNumberHandler {
    env.objc.alloc_static_object(
        this,
        Box::new(NSDecimalNumberHandlerHostObject {
            rounding_mode: NSRoundPlain,
            scale: 38,
            raise_on_exactness: false,
            raise_on_overflow: true,
            raise_on_underflow: true,
            raise_on_divide_by_zero: true,
        }),
        &mut env.mem,
    )
}

// Apple's
// <https://developer.apple.com/documentation/foundation/nsdecimalnumberhandler/1408725-decimalnumberhandlerwithroundingm>:
// "Creates and returns an `NSDecimalNumberHandler` object initialized with
// the given parameters."
+ (id)decimalNumberHandlerWithRoundingMode:(NSRoundingMode)rounding_mode
                                     scale:(i16)scale
                          raiseOnExactness:(bool)raise_on_exactness
                           raiseOnOverflow:(bool)raise_on_overflow
                          raiseOnUnderflow:(bool)raise_on_underflow
                       raiseOnDivideByZero:(bool)raise_on_divide_by_zero {
    let handler = env.objc.alloc_object(
        this,
        Box::new(NSDecimalNumberHandlerHostObject {
            rounding_mode,
            scale,
            raise_on_exactness,
            raise_on_overflow,
            raise_on_underflow,
            raise_on_divide_by_zero,
        }),
        &mut env.mem,
    );
    autorelease(env, handler)
}

- (())dealloc {
    env.objc.dealloc_object(this, &mut env.mem)
}

- (NSRoundingMode)roundingMode {
    env.objc.borrow::<NSDecimalNumberHandlerHostObject>(this).rounding_mode
}

- (i16)scale {
    env.objc.borrow::<NSDecimalNumberHandlerHostObject>(this).scale
}

// NSDecimalNumberBehaviors protocol stubs.
// (roundingMode is defined above; not duplicated here.)

- (id)exceptionDuringOperation:(id)_operation
                          error:(NSCalculationError)error
                    leftOperand:(id)_left
                   rightOperand:(id)_right {
    log!(
        "NSDecimalNumberHandler exceptionDuringOperation: error={} — returning notANumber",
        error
    );
    msg_class![env; NSDecimalNumber notANumber]
}

@end

};

// NSDecimal.h packs an exponent, length and flags into the first word,
// followed by eight little-endian 16-bit limbs. Keep the guest layout for
// both by-value arguments and objc_msgSend_stret.
// https://developer.apple.com/documentation/foundation/nsdecimal
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C, packed)]
pub(super) struct NSDecimal([u32; 5]);
unsafe impl crate::mem::SafeRead for NSDecimal {}
crate::abi::impl_GuestRet_for_large_struct!(NSDecimal);
impl crate::abi::GuestArg for NSDecimal {
    const REG_COUNT: usize = 5;
    fn from_regs(regs: &[u32]) -> Self {
        Self(regs[..5].try_into().unwrap())
    }
    fn to_regs(self, regs: &mut [u32]) {
        let words = self.0;
        regs[..5].copy_from_slice(&words);
    }
}

impl NSDecimal {
    const NAN: Self = Self([1 << 12, 0, 0, 0, 0]);
    fn new(mut value: u128, mut exponent: i32, negative: bool) -> Self {
        if value == 0 {
            return Self([0; 5]);
        }
        while value % 10 == 0 && exponent < 127 {
            value /= 10;
            exponent += 1;
        }
        while exponent > 127 {
            let Some(next) = value.checked_mul(10) else {
                return Self::NAN;
            };
            value = next;
            exponent -= 1;
        }
        if exponent < -128 {
            return Self::NAN;
        }
        let len = 8 - value.leading_zeros() / 16;
        let flags = (exponent as u8 as u32) | len << 8 | (negative as u32) << 12 | 1 << 13;
        Self([
            flags,
            value as u32,
            (value >> 32) as u32,
            (value >> 64) as u32,
            (value >> 96) as u32,
        ])
    }

    fn parts(self) -> Option<(u128, i32, bool)> {
        let [header, a, b, c, d] = self.0;
        let len = (header >> 8) & 15;
        let negative = header & (1 << 12) != 0;
        if len > 8 || (len == 0 && negative) {
            return None;
        }
        let raw = a as u128 | (b as u128) << 32 | (c as u128) << 64 | (d as u128) << 96;
        let value = raw & u128::MAX.checked_shr((8 - len) * 16).unwrap_or(0);
        Some((value, header as i8 as i32, negative))
    }

    pub(super) fn parse(text: &str) -> Self {
        let text = text.trim();
        let negative = text.starts_with('-');
        let text = text.strip_prefix(['+', '-']).unwrap_or(text);
        let (mantissa, exp) = text.split_once(['e', 'E']).unwrap_or((text, "0"));
        let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let (Ok(exp), Ok(value)) = (
            exp.parse::<i16>(),
            format!("{whole}{fraction}").parse::<u128>(),
        ) else {
            return Self::NAN;
        };
        Self::new(value, i32::from(exp) - fraction.len() as i32, negative)
    }

    fn string(self, separator: &str) -> String {
        let Some((value, exp, negative)) = self.parts() else {
            return "NaN".into();
        };
        if value == 0 {
            return "0".into();
        }
        let mut s = value.to_string();
        if exp >= 0 {
            s.push_str(&"0".repeat(exp as usize));
        } else {
            let places = (-exp) as usize;
            if places >= s.len() {
                s = format!("{:0>width$}", s, width = places + 1);
            }
            s.insert_str(s.len() - places, separator);
        }
        if negative {
            s.insert(0, '-');
        }
        s
    }

    // https://github.com/swiftlang/swift-foundation/blob/main/Sources/FoundationEssentials/Decimal/Decimal+Math.swift
    fn rounded(self, scale: i32, mode: NSRoundingMode) -> Self {
        let Some((value, exponent, negative)) = self.parts() else {
            return self;
        };
        let places = -i64::from(scale) - i64::from(exponent);
        if places <= 0 || value == 0 {
            return self;
        }
        let (quotient, remainder, half) = match 10u128.checked_pow(places as u32) {
            Some(divisor) => (value / divisor, value % divisor, divisor / 2),
            None => {
                return Self::new(
                    u128::from(
                        (mode == NSRoundDown && negative) || (mode == NSRoundUp && !negative),
                    ),
                    scale.saturating_neg(),
                    negative,
                )
            }
        };
        let increment = match mode {
            NSRoundDown => negative && remainder != 0,
            NSRoundUp => !negative && remainder != 0,
            NSRoundBankers => remainder > half || (remainder == half && quotient % 2 == 1),
            _ => remainder >= half,
        };
        Self::new(
            quotient + increment as u128,
            scale.saturating_neg(),
            negative,
        )
    }
}

fn NSDecimalRound(
    env: &mut crate::Environment,
    result: crate::mem::MutPtr<NSDecimal>,
    number: crate::mem::ConstPtr<NSDecimal>,
    scale: NSInteger,
    mode: NSRoundingMode,
) {
    let rounded = env.mem.read(number).rounded(scale, mode);
    env.mem.write(result, rounded);
}

fn NSDecimalString(
    env: &mut crate::Environment,
    number: crate::mem::ConstPtr<NSDecimal>,
    locale: id,
) -> id {
    let decimal = env.mem.read(number);
    let key = ns_string::get_static_str(env, "NSLocaleDecimalSeparator");
    let mut separator: id = msg![env; locale objectForKey:key];
    if locale != nil && separator == nil {
        let legacy = ns_string::get_static_str(env, "NSDecimalSeparator");
        separator = msg![env; locale objectForKey:legacy];
    }
    let text = if separator == nil {
        decimal.string(".")
    } else {
        decimal.string(&to_rust_string(env, separator))
    };
    let string = from_rust_string(env, text);
    autorelease(env, string)
}

use crate::dyld::export_c_func;
pub const FUNCTIONS: crate::dyld::FunctionExports = &[
    export_c_func!(NSDecimalRound(_, _, _, _)),
    export_c_func!(NSDecimalString(_, _)),
];

#[test]
fn decimal_layout_and_rounding() {
    assert_eq!(std::mem::size_of::<NSDecimal>(), 20);
    assert_eq!(NSDecimal::parse("-1.25"), NSDecimal([0x31fe, 125, 0, 0, 0]));
    for (input, scale, mode, expected) in [
        ("-1.25", 1, NSRoundPlain, "-1.3"),
        ("-1.25", 1, NSRoundDown, "-1.3"),
        ("-1.25", 1, NSRoundUp, "-1.2"),
        ("-1.25", 1, NSRoundBankers, "-1.2"),
        ("1.35", 1, NSRoundBankers, "1.4"),
        ("999.9", -2, NSRoundPlain, "1000"),
        ("0.0012", 4, NSRoundPlain, "0.0012"),
        (
            "123456789012345678901234567890.555",
            2,
            NSRoundPlain,
            "123456789012345678901234567890.56",
        ),
    ] {
        assert_eq!(
            NSDecimal::parse(input).rounded(scale, mode).string("."),
            expected
        );
    }
}

type NSComparisonResult = NSInteger;

// MARK: - Helpers

fn decimal_from_f64(env: &mut crate::Environment, value: f64) -> crate::objc::id {
    let class = env.objc.get_known_class("NSDecimalNumber", &mut env.mem);

    env.objc.alloc_object(
        class,
        Box::new(NSDecimalNumberHostObject { value, exact: None }),
        &mut env.mem,
    )
}
