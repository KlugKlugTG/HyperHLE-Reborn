/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//!
//! `CFString` and `CFMutableString`.
//!
//! This is toll-free bridged to `NSString` and `NSMutableString` in
//! Apple's implementation.
//!
//! Here it is the same type.

use super::cf_allocator::{kCFAllocatorDefault, CFAllocatorRef, OwnedBuffer};
use super::cf_array::CFArrayRef;
use super::cf_dictionary::CFDictionaryRef;
use super::cf_locale::CFLocaleRef;
use super::{
    kCFNotFound, CFComparisonResult, CFIndex, CFOptionFlags, CFRange, CFRelease, CFRetain,
    CFTypeRef,
};
use crate::abi::{DotDotDot, VaList};
use crate::dyld::{export_c_func, ConstantExports, FunctionExports, HostConstant};
use crate::frameworks::foundation::{ns_string, unichar, NSNotFound, NSRange, NSUInteger};
use crate::mem::{ConstPtr, GuestUSize, MutPtr, MutVoidPtr};
use crate::objc::{id, msg, msg_class, nil, retain};
use crate::Environment;

pub type CFStringRef = super::CFTypeRef;
pub type CFMutableStringRef = CFStringRef;

// String encodings
pub type CFStringEncoding = u32;
pub const kCFStringEncodingMacRoman: CFStringEncoding = 0;
pub const kCFStringEncodingMacKorean: CFStringEncoding = 3;
pub const kCFStringEncodingEUC_KR: CFStringEncoding = 0x0940;
pub const kCFStringEncodingNextStepLatin: CFStringEncoding = 0x0b01;
pub const kCFStringEncodingASCII: CFStringEncoding = 0x600;
pub const kCFStringEncodingUTF8: CFStringEncoding = 0x8000100;
pub const kCFStringEncodingUnicode: CFStringEncoding = 0x100;
pub const kCFStringEncodingUTF16: CFStringEncoding = kCFStringEncodingUnicode;
pub const kCFStringEncodingUTF16BE: CFStringEncoding = 0x10000100;
pub const kCFStringEncodingUTF16LE: CFStringEncoding = 0x14000100;
pub const kCFStringEncodingISOLatin1: CFStringEncoding = 0x0201;
pub const kCFStringEncodingWindowsLatin1: CFStringEncoding = 0x0500;
pub const kCFStringEncodingUTF32: CFStringEncoding = 0x0c000100;
pub const kCFStringEncodingUTF32BE: CFStringEncoding = 0x18000100;
pub const kCFStringEncodingUTF32LE: CFStringEncoding = 0x1c000100;

// String normalization forms
pub type CFStringNormalizationForm = CFIndex;
pub const kCFStringNormalizationFormD: CFStringNormalizationForm = 0;
pub const kCFStringNormalizationFormKD: CFStringNormalizationForm = 1;
pub const kCFStringNormalizationFormC: CFStringNormalizationForm = 2;
pub const kCFStringNormalizationFormKC: CFStringNormalizationForm = 3;

// String comparison options (subset of NSStringCompareOptions)
pub const kCFCompareCaseInsensitive: CFOptionFlags = 1;
pub const kCFCompareBackwards: CFOptionFlags = 4;
pub const kCFCompareAnchored: CFOptionFlags = 8;
pub const kCFCompareNonliteral: CFOptionFlags = 16;
pub const kCFCompareLocalized: CFOptionFlags = 32;
pub const kCFCompareNumerically: CFOptionFlags = 64;

// Built-in string constants
pub const kCFStringTransformStripCombiningMarks: &str = "StringTransformStripCombiningMarks";
pub const kCFStringTransformToLatin: &str = "StringTransformToLatin";
pub const kCFStringTransformFullwidthHalfwidth: &str = "StringTransformFullwidthHalfwidth";
pub const kCFStringTransformLatinKatakana: &str = "StringTransformLatinKatakana";
pub const kCFStringTransformLatinHiragana: &str = "StringTransformLatinHiragana";
pub const kCFStringTransformHiraganaKatakana: &str = "StringTransformHiraganaKatakana";
pub const kCFStringTransformMandarinLatin: &str = "StringTransformMandarinLatin";
pub const kCFStringTransformLatinHangul: &str = "StringTransformLatinHangul";
pub const kCFStringTransformLatinArabic: &str = "StringTransformLatinArabic";
pub const kCFStringTransformLatinHebrew: &str = "StringTransformLatinHebrew";
pub const kCFStringTransformLatinThai: &str = "StringTransformLatinThai";
pub const kCFStringTransformLatinCyrillic: &str = "StringTransformLatinCyrillic";
pub const kCFStringTransformLatinGreek: &str = "StringTransformLatinGreek";
pub const kCFStringTransformToXMLHex: &str = "StringTransformToXMLHex";
pub const kCFStringTransformToUnicodeName: &str = "StringTransformToUnicodeName";
pub const kCFStringTransformStripDiacritics: &str = "StringTransformStripDiacritics";

type ConstStr255Param = ConstPtr<u8>;
type StringPtr = MutPtr<u8>;

// MARK: - Helper functions

fn validate_allocator(env: &mut Environment, allocator: CFAllocatorRef) -> bool {
    allocator == kCFAllocatorDefault
        || allocator.is_null()
        || env.mem.read(allocator).is_system_default()
}

fn safe_cf_range_to_ns_range(range: CFRange) -> Option<NSRange> {
    if range.location < 0 || range.length < 0 {
        return None;
    }
    Some(NSRange {
        location: range.location.try_into().ok()?,
        length: range.length.try_into().ok()?,
    })
}

// MARK: - Retain / Release

fn CFStringRetain(env: &mut Environment, str: CFStringRef) -> CFStringRef {
    if !str.is_null() {
        CFRetain(env, str)
    } else {
        str
    }
}

fn CFStringRelease(env: &mut Environment, str: CFStringRef) {
    if !str.is_null() {
        CFRelease(env, str);
    }
}

// MARK: - Encoding conversion

pub fn CFStringConvertEncodingToNSStringEncoding(
    _env: &mut Environment,
    encoding: CFStringEncoding,
) -> ns_string::NSStringEncoding {
    ns_encoding_for_cf(encoding)
}

fn legacy_encoding(encoding: CFStringEncoding) -> Option<&'static ns_string::LegacyEncoding> {
    ns_string::LEGACY_ENCODINGS.iter().find(|entry| entry.cf == encoding)
}

fn ns_encoding_for_cf(encoding: CFStringEncoding) -> ns_string::NSStringEncoding {
    match encoding {
        kCFStringEncodingEUC_KR => ns_string::NSKoreanEUCStringEncoding,
        kCFStringEncodingMacRoman => ns_string::NSMacOSRomanStringEncoding,
        kCFStringEncodingASCII => ns_string::NSASCIIStringEncoding,
        kCFStringEncodingUTF8 => ns_string::NSUTF8StringEncoding,
        // (kCFStringEncodingUnicode == kCFStringEncodingUTF16)
        kCFStringEncodingUTF16 => ns_string::NSUTF16StringEncoding,
        kCFStringEncodingUTF16BE => ns_string::NSUTF16BigEndianStringEncoding,
        kCFStringEncodingUTF16LE => ns_string::NSUTF16LittleEndianStringEncoding,
        kCFStringEncodingISOLatin1 => ns_string::NSISOLatin1StringEncoding,
        kCFStringEncodingNextStepLatin => ns_string::NSNextStepLatinStringEncoding,
        kCFStringEncodingWindowsLatin1 => ns_string::NSWindowsCP1252StringEncoding,
        kCFStringEncodingUTF32 => ns_string::NSUTF32StringEncoding,
        kCFStringEncodingUTF32BE => ns_string::NSUTF32BigEndianStringEncoding,
        kCFStringEncodingUTF32LE => ns_string::NSUTF32LittleEndianStringEncoding,
        _ if legacy_encoding(encoding).is_some() => legacy_encoding(encoding).unwrap().ns,
        _ => {
            log!(
                "Warning: Unhandled CFStringEncoding {:#x}, defaulting to UTF-8",
                encoding
            );
            ns_string::NSUTF8StringEncoding
        }
    }
}

fn CFStringConvertNSStringEncodingToEncoding(
    _env: &mut Environment,
    encoding: ns_string::NSStringEncoding,
) -> CFStringEncoding {
    cf_encoding_for_ns(encoding)
}

fn cf_encoding_for_ns(encoding: ns_string::NSStringEncoding) -> CFStringEncoding {
    match encoding {
        ns_string::NSKoreanEUCStringEncoding => kCFStringEncodingEUC_KR,
        ns_string::NSMacOSRomanStringEncoding => kCFStringEncodingMacRoman,
        ns_string::NSASCIIStringEncoding => kCFStringEncodingASCII,
        ns_string::NSUTF8StringEncoding => kCFStringEncodingUTF8,
        ns_string::NSUTF16StringEncoding => kCFStringEncodingUTF16,
        ns_string::NSUTF16BigEndianStringEncoding => kCFStringEncodingUTF16BE,
        ns_string::NSUTF16LittleEndianStringEncoding => kCFStringEncodingUTF16LE,
        ns_string::NSISOLatin1StringEncoding => kCFStringEncodingISOLatin1,
        ns_string::NSNextStepLatinStringEncoding => kCFStringEncodingNextStepLatin,
        ns_string::NSWindowsCP1252StringEncoding => kCFStringEncodingWindowsLatin1,
        ns_string::NSUTF32StringEncoding => kCFStringEncodingUTF32,
        ns_string::NSUTF32BigEndianStringEncoding => kCFStringEncodingUTF32BE,
        ns_string::NSUTF32LittleEndianStringEncoding => kCFStringEncodingUTF32LE,
        _ if ns_string::LEGACY_ENCODINGS.iter().any(|entry| entry.ns == encoding) => {
            ns_string::LEGACY_ENCODINGS
                .iter()
                .find(|entry| entry.ns == encoding)
                .map_or(kCFStringEncodingUTF8, |entry| entry.cf)
        }
        _ => {
            log!(
                "Warning: Unhandled NSStringEncoding {:#x}, defaulting to UTF-8",
                encoding
            );
            kCFStringEncodingUTF8
        }
    }
}

// https://github.com/apple-oss-distributions/CF/blob/main/CFStringUtilities.c#L195-L257
// https://github.com/apple-oss-distributions/CF/blob/main/CFStringEncodingExt.h
#[test]
fn korean_euc_bridges_with_the_ns_encoding_mask() {
    assert_eq!(ns_encoding_for_cf(0x0940), 0x8000_0940);
    assert_eq!(cf_encoding_for_ns(0x8000_0940), 0x0940);
    // Windows-949, and one that has an NSString constant.
    assert_eq!(ns_encoding_for_cf(0x0422), 0x8000_0422);
    assert_eq!(cf_encoding_for_ns(0x8000_0422), 0x0422);
    assert_eq!(ns_encoding_for_cf(0x0a01), ns_string::NSShiftJISStringEncoding);
}

fn CFStringIsEncodingAvailable(_env: &mut Environment, encoding: CFStringEncoding) -> bool {
    // Most common encodings are available
    matches!(
        encoding,
        kCFStringEncodingMacRoman
            | kCFStringEncodingEUC_KR
            | kCFStringEncodingASCII
            | kCFStringEncodingUTF8
            | kCFStringEncodingUTF16
            | kCFStringEncodingUTF16BE
            | kCFStringEncodingUTF16LE
            | kCFStringEncodingISOLatin1
            | kCFStringEncodingWindowsLatin1
            | kCFStringEncodingUTF32
            | kCFStringEncodingUTF32BE
            | kCFStringEncodingUTF32LE
            | kCFStringEncodingNextStepLatin
    ) || legacy_encoding(encoding).is_some()
}

fn CFStringGetSystemEncoding(_env: &mut Environment) -> CFStringEncoding {
    // Default system encoding
    kCFStringEncodingUTF8
}

/// Returns the encoding in which the string is most efficiently stored.
///
/// CoreFoundation's `CFString` may hold its bytes as ASCII, UTF-16, or a
/// platform encoding; this getter lets callers grab those bytes without a
/// conversion. We bridge into `NSString`'s host object via
/// [`ns_string::fastest_encoding`] and translate the result back to a
/// `CFStringEncoding`.
fn CFStringGetFastestEncoding(env: &mut Environment, the_string: CFStringRef) -> CFStringEncoding {
    if the_string.is_null() {
        // Apple's real implementation also tolerates NULL by returning
        // `kCFStringEncodingASCII` rather than crashing.
        return kCFStringEncodingASCII;
    }
    let ns_enc = ns_string::fastest_encoding(env, the_string);
    CFStringConvertNSStringEncodingToEncoding(env, ns_enc)
}

/// Returns the smallest encoding that can losslessly represent the string.
///
/// Mirrors `CFStringGetSmallestEncoding`. ASCII-only content reports
/// `kCFStringEncodingASCII`; anything with non-ASCII code points reports
/// `kCFStringEncodingUTF8` (UTF-8 covers the full Unicode range).
fn CFStringGetSmallestEncoding(env: &mut Environment, the_string: CFStringRef) -> CFStringEncoding {
    if the_string.is_null() {
        return kCFStringEncodingASCII;
    }
    let ns_enc = ns_string::smallest_encoding(env, the_string);
    CFStringConvertNSStringEncodingToEncoding(env, ns_enc)
}

/// `CFStringRef CFStringConvertEncodingToIANACharSetName(CFStringEncoding encoding)`
///
/// Apple docs: returns the IANA character-set name registered for `encoding`,
/// or NULL if the encoding has no IANA equivalent. Games use this when building
/// HTTP headers (e.g. `Content-Type: text/html; charset=...`). We return the
/// canonical IANA names for the encodings touchHLE supports and NULL for the
/// rest, matching real CFString behavior.
fn CFStringConvertEncodingToIANACharSetName(
    env: &mut Environment,
    encoding: CFStringEncoding,
) -> CFStringRef {
    let name: &'static str = match encoding {
        kCFStringEncodingMacRoman => "macintosh",
        kCFStringEncodingASCII => "us-ascii",
        kCFStringEncodingUTF8 => "utf-8",
        kCFStringEncodingUTF16 => "utf-16",
        kCFStringEncodingEUC_KR => "euc-kr",
        kCFStringEncodingUTF16BE => "utf-16be",
        kCFStringEncodingUTF16LE => "utf-16le",
        kCFStringEncodingUTF32 => "utf-32",
        kCFStringEncodingUTF32BE => "utf-32be",
        kCFStringEncodingUTF32LE => "utf-32le",
        kCFStringEncodingISOLatin1 => "iso-8859-1",
        kCFStringEncodingWindowsLatin1 => "windows-1252",
        kCFStringEncodingNextStepLatin => "x-nextstep",
        _ => match legacy_encoding(encoding) {
            Some(entry) => entry.iana_name,
            None => return nil,
        },
    };
    ns_string::get_static_str(env, name)
}

// IANA charset names are ASCII case-insensitive. Unsupported names return
// kCFStringEncodingInvalidId, rather than silently becoming UTF-8.
// https://developer.apple.com/documentation/corefoundation/cfstringconvertianacharsetnametoencoding(_:)
fn CFStringConvertIANACharSetNameToEncoding(env: &mut Environment, name: CFStringRef) -> CFStringEncoding {
    let name = ns_string::to_rust_string(env, name).to_ascii_lowercase();
    match name.as_str() {
        "macintosh" | "mac" | "macroman" | "x-mac-roman" => kCFStringEncodingMacRoman,
        "us-ascii" | "ascii" | "ansi_x3.4-1968" | "iso-ir-6" => kCFStringEncodingASCII,
        "utf-8" | "utf8" => kCFStringEncodingUTF8,
        "euc-kr" | "cseuckr" => kCFStringEncodingEUC_KR,
        "utf-16" | "utf16" => kCFStringEncodingUTF16,
        "utf-16be" => kCFStringEncodingUTF16BE,
        "utf-16le" => kCFStringEncodingUTF16LE,
        "utf-32" => kCFStringEncodingUTF32,
        "utf-32be" => kCFStringEncodingUTF32BE,
        "utf-32le" => kCFStringEncodingUTF32LE,
        "iso-8859-1" | "iso_8859-1" | "latin1" | "iso-ir-100" | "l1" => kCFStringEncodingISOLatin1,
        "windows-1252" | "cp1252" => kCFStringEncodingWindowsLatin1,
        "x-nextstep" => kCFStringEncodingNextStepLatin,
        "sjis" | "x-sjis" => 0x0a01,
        name => ns_string::LEGACY_ENCODINGS
            .iter()
            .find(|entry| entry.iana_name == name)
            .map_or(u32::MAX, |entry| entry.cf),
    }
}

fn CFStringGetMostCompatibleMacStringEncoding(
    _env: &mut Environment,
    encoding: CFStringEncoding,
) -> CFStringEncoding {
    // Return closest Mac encoding
    match encoding {
        kCFStringEncodingUTF8
        | kCFStringEncodingUTF16
        | kCFStringEncodingUTF16BE
        | kCFStringEncodingUTF16LE => kCFStringEncodingUTF8,
        kCFStringEncodingASCII => kCFStringEncodingASCII,
        kCFStringEncodingEUC_KR => kCFStringEncodingMacKorean,
        _ => kCFStringEncodingMacRoman,
    }
}

// MARK: - Immutable constructors

fn CFStringCreateCopy(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    the_string: CFStringRef,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if the_string.is_null() {
        return nil;
    }

    msg![env; the_string copy]
}

fn CFStringCreateWithBytes(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    bytes: ConstPtr<u8>,
    num_bytes: CFIndex,
    encoding: CFStringEncoding,
    is_external: bool,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if bytes.is_null() || num_bytes < 0 {
        return nil;
    }

    if num_bytes == 0 {
        return msg_class![env; NSString new];
    }

    // When is_external is true, the byte stream is in "external representation"
    // format. For Unicode encodings this means the data may start with a BOM
    // (Byte Order Mark) that indicates byte order. We detect the BOM, determine
    // the correct encoding, and strip the BOM before passing data to NSString.
    let (actual_bytes, actual_len, actual_encoding) = if is_external {
        let len = num_bytes as GuestUSize;
        let raw = env.mem.bytes_at(bytes, len);

        match encoding {
            // (kCFStringEncodingUnicode == kCFStringEncodingUTF16)
            kCFStringEncodingUTF16 => {
                // Check for UTF-16 BOM
                if len >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
                    // Little-endian BOM — skip 2 bytes
                    let new_ptr = ConstPtr::<u8>::from_bits(bytes.to_bits() + 2);
                    (new_ptr, (len - 2) as CFIndex, kCFStringEncodingUTF16LE)
                } else if len >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
                    // Big-endian BOM — skip 2 bytes
                    let new_ptr = ConstPtr::<u8>::from_bits(bytes.to_bits() + 2);
                    (new_ptr, (len - 2) as CFIndex, kCFStringEncodingUTF16BE)
                } else {
                    // No BOM — assume big-endian (per Apple convention)
                    (bytes, num_bytes, kCFStringEncodingUTF16BE)
                }
            }
            kCFStringEncodingUTF32 => {
                // Check for UTF-32 BOM
                if len >= 4 && raw[0] == 0xFF && raw[1] == 0xFE && raw[2] == 0x00 && raw[3] == 0x00
                {
                    // Little-endian BOM — skip 4 bytes
                    let new_ptr = ConstPtr::<u8>::from_bits(bytes.to_bits() + 4);
                    (new_ptr, (len - 4) as CFIndex, kCFStringEncodingUTF32LE)
                } else if len >= 4
                    && raw[0] == 0x00
                    && raw[1] == 0x00
                    && raw[2] == 0xFE
                    && raw[3] == 0xFF
                {
                    // Big-endian BOM — skip 4 bytes
                    let new_ptr = ConstPtr::<u8>::from_bits(bytes.to_bits() + 4);
                    (new_ptr, (len - 4) as CFIndex, kCFStringEncodingUTF32BE)
                } else {
                    // No BOM — assume big-endian
                    (bytes, num_bytes, kCFStringEncodingUTF32BE)
                }
            }
            kCFStringEncodingUTF8 => {
                // Check for UTF-8 BOM (EF BB BF)
                if len >= 3 && raw[0] == 0xEF && raw[1] == 0xBB && raw[2] == 0xBF {
                    let new_ptr = ConstPtr::<u8>::from_bits(bytes.to_bits() + 3);
                    (new_ptr, (len - 3) as CFIndex, kCFStringEncodingUTF8)
                } else {
                    (bytes, num_bytes, kCFStringEncodingUTF8)
                }
            }
            _ => {
                // For other encodings, is_external has no special effect
                (bytes, num_bytes, encoding)
            }
        }
    } else {
        (bytes, num_bytes, encoding)
    };

    let ns_encoding = CFStringConvertEncodingToNSStringEncoding(env, actual_encoding);
    let length: NSUInteger = actual_len.try_into().unwrap_or(0);
    let ns_string: id = msg_class![env; NSString alloc];
    msg![env; ns_string initWithBytes:actual_bytes length:length encoding:ns_encoding]
}

fn CFStringCreateWithBytesNoCopy(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    bytes: ConstPtr<u8>,
    num_bytes: CFIndex,
    encoding: CFStringEncoding,
    is_external: bool,
    contents_deallocator: CFAllocatorRef,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    let string = CFStringCreateWithBytes(env, allocator, bytes, num_bytes, encoding, is_external);
    let kept = string != nil
        && !bytes.is_null()
        && (encoding == kCFStringEncodingUTF16
            || env.mem.bytes_at(bytes, num_bytes as GuestUSize).is_ascii());
    let buffer = OwnedBuffer::new(env, bytes.cast(), contents_deallocator);
    ns_string::keep_buffer(env, string, buffer, kept)
}

fn CFStringCreateWithCString(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    c_string: ConstPtr<u8>,
    encoding: CFStringEncoding,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if c_string.is_null() {
        return nil;
    }

    let encoding = CFStringConvertEncodingToNSStringEncoding(env, encoding);
    let ns_string: id = msg_class![env; NSString alloc];
    msg![env; ns_string initWithCString:c_string encoding:encoding]
}

fn CFStringCreateWithCStringNoCopy(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    c_string: ConstPtr<u8>,
    encoding: CFStringEncoding,
    contents_deallocator: CFAllocatorRef,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    let string = CFStringCreateWithCString(env, allocator, c_string, encoding);
    let kept = !c_string.is_null() && env.mem.cstr_at(c_string).is_ascii();
    let buffer = OwnedBuffer::new(env, c_string.cast(), contents_deallocator);
    ns_string::keep_buffer(env, string, buffer, kept)
}

fn CFStringCreateWithCharacters(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    chars: ConstPtr<unichar>,
    num_chars: CFIndex,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if chars.is_null() || num_chars < 0 {
        return nil;
    }

    if num_chars == 0 {
        return msg_class![env; NSString new];
    }

    let length: NSUInteger = num_chars.try_into().unwrap_or(0);
    let ns_string: id = msg_class![env;
    NSString alloc];
    msg![env; ns_string initWithCharacters:chars length:length]
}

fn CFStringCreateWithCharactersNoCopy(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    chars: ConstPtr<unichar>,
    num_chars: CFIndex,
    contents_deallocator: CFAllocatorRef,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    let string = CFStringCreateWithCharacters(env, allocator, chars, num_chars);
    let buffer = OwnedBuffer::new(env, chars.cast(), contents_deallocator);
    ns_string::keep_buffer(env, string, buffer, true)
}

fn CFStringCreateWithFormat(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    format_options: CFDictionaryRef,
    format: CFStringRef,
    args: DotDotDot,
) -> CFStringRef {
    CFStringCreateWithFormatAndArguments(env, allocator, format_options, format, args.start())
}

fn CFStringCreateWithFormatAndArguments(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    // Apple's own docs say format_options are unimplemented!
    _format_options: CFDictionaryRef,
    format: CFStringRef,
    args: VaList,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if format.is_null() {
        return nil;
    }

    let res = ns_string::with_format(env, format, args);
    ns_string::from_rust_string(env, res)
}

fn CFStringCreateWithPascalString(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    p_str: ConstStr255Param,
    encoding: CFStringEncoding,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if p_str.is_null() {
        return nil;
    }

    let len: CFIndex = env.mem.read(p_str).into();
    if !(0..=255).contains(&len) {
        return nil;
    }

    let res = CFStringCreateWithBytes(env, allocator, p_str + 1, len, encoding, false);
    log_dbg!(
        "CFStringCreateWithPascalString(len={}, '{}')",
        len,
        if !res.is_null() {
            ns_string::to_rust_string(env, res)
        } else {
            std::borrow::Cow::Borrowed("<null>")
        }
    );
    res
}

fn CFStringCreateWithSubstring(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    string: CFStringRef,
    range: CFRange,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if string.is_null() {
        return nil;
    }

    let ns_range = match safe_cf_range_to_ns_range(range) {
        Some(r) => r,
        None => return nil,
    };
    // "Create" functions return an owned (+1) object. The same goes for the
    // other constructors below. See "The Create Rule":
    // https://developer.apple.com/library/archive/documentation/CoreFoundation/Conceptual/CFMemoryMgmt/Concepts/Ownership.html
    let substring: id = msg![env; string substringWithRange:ns_range];
    retain(env, substring)
}

fn CFStringCreateArrayBySeparatingStrings(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    string: CFStringRef,
    separator: CFStringRef,
) -> CFArrayRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if string.is_null() || separator.is_null() {
        return nil;
    }

    let components: id = msg![env; string componentsSeparatedByString:separator];
    retain(env, components)
}

fn CFStringCreateByCombiningStrings(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    array: CFArrayRef,
    separator: CFStringRef,
) -> CFStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if array.is_null() || separator.is_null() {
        return nil;
    }

    let joined: id = msg![env; array componentsJoinedByString:separator];
    retain(env, joined)
}

// MARK: - Mutable constructors

fn CFStringCreateMutable(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    max_length: CFIndex,
) -> CFMutableStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    // max_length is typically ignored (0 means unlimited)
    let _ = max_length;
    msg_class![env; NSMutableString new]
}

fn CFStringCreateMutableCopy(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    max_length: CFIndex,
    the_string: CFStringRef,
) -> CFMutableStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    if the_string.is_null() {
        return CFStringCreateMutable(env, allocator, max_length);
    }

    // max_length typically ignored
    let _ = max_length;
    msg![env;
    the_string mutableCopy]
}

fn CFStringCreateMutableWithExternalCharactersNoCopy(
    env: &mut Environment,
    allocator: CFAllocatorRef,
    chars: MutPtr<unichar>,
    num_chars: CFIndex,
    capacity: CFIndex,
    external_characters_allocator: CFAllocatorRef,
) -> CFMutableStringRef {
    if !validate_allocator(env, allocator) {
        return nil;
    }

    // Not fully supported - create a regular mutable copy
    let _ = (chars, external_characters_allocator);
    let string = CFStringCreateMutable(env, allocator, capacity);

    if !string.is_null() && !chars.is_null() && num_chars > 0 {
        let temp = CFStringCreateWithCharacters(env, allocator, chars.cast_const(), num_chars);
        if !temp.is_null() {
            () = msg![env; string appendString:temp];
            CFRelease(env, temp);
        }
    }

    string
}

// MARK: - Queries

fn CFStringGetLength(env: &mut Environment, the_string: CFStringRef) -> CFIndex {
    if the_string.is_null() {
        return 0;
    }

    let length: NSUInteger = msg![env; the_string length];
    length.try_into().unwrap_or(0)
}

/// `CFIndex CFStringGetMaximumSizeForEncoding(CFIndex length,
///                                            CFStringEncoding encoding)`
///
/// Per Apple's Core Foundation reference, returns "the maximum number of
/// bytes a string of a specified length (in UTF-16 code units) could occupy
/// after conversion to the specified encoding". This is an upper bound used
/// by callers to size buffers; it never inspects the actual string.
///
/// Worst-case bytes per UTF-16 code unit: 3 for UTF-8 (a code unit maps to
/// at most 3 bytes on its own; surrogate pairs map to 4 bytes but consume
/// two code units), 4 for UTF-32, 2 for UTF-16, 1 for 8-bit encodings that
/// cannot represent everything (the caller must handle truncation).
/// Chrome calls this before converting URLs and header strings to UTF-8.
fn CFStringGetMaximumSizeForEncoding(_env: &mut Environment, length: CFIndex, encoding: CFStringEncoding) -> CFIndex {
    if length < 0 {
        return 0;
    }
    // Mirror CoreFoundation's own constants for the encodings that matter;
    // anything else gets a conservative 4-bytes-per-unit bound.
    let multiplier = match encoding {
        kCFStringEncodingUTF8 => 3,
        kCFStringEncodingUTF16 | kCFStringEncodingUTF16BE | kCFStringEncodingUTF16LE
        | kCFStringEncodingEUC_KR => 2,
        _ => 4,
    };
    length.checked_mul(multiplier).unwrap_or(kCFNotFound)
}

fn CFStringGetCharacterAtIndex(
    env: &mut Environment,
    the_string: CFStringRef,
    idx: CFIndex,
) -> unichar {
    if the_string.is_null() || idx < 0 {
        return 0;
    }

    let length = CFStringGetLength(env, the_string);
    if idx >= length {
        return 0;
    }

    let idx_u: NSUInteger = idx.try_into().unwrap();
    msg![env;
    the_string characterAtIndex:idx_u]
}

fn CFStringGetCharacters(
    env: &mut Environment,
    string: CFStringRef,
    range: CFRange,
    buffer: MutPtr<unichar>,
) {
    if string.is_null() || buffer.is_null() {
        return;
    }

    let ns_range = match safe_cf_range_to_ns_range(range) {
        Some(r) => r,
        None => return,
    };
    let length = CFStringGetLength(env, string);
    // Use checked arithmetic so a hostile range cannot overflow CFIndex
    // (which panics in debug builds).
    let Some(range_end) = range.location.checked_add(range.length) else {
        return;
    };
    if range_end > length {
        return;
    }

    msg![env; string getCharacters:buffer range:ns_range]
}

fn CFStringGetCharacterFromInlineBuffer(
    env: &mut Environment,
    buf: MutVoidPtr,
    idx: CFIndex,
) -> unichar {
    if buf.is_null() || idx < 0 {
        return 0;
    }

    // Apple's 32-bit layout of CFStringInlineBuffer (from CFString.h):
    //     UniChar buffer[32];
    //     CFStringRef theString;
    //     const UniChar *chars;
    //     CFRange rangeToBuffer; // two CFIndex fields
    //     CFIndex bufferIndex;
    //     CFIndex stringIndex;
    // The caller (usually inlined guest code) fills the cache itself, so we
    // just fetch the character from the referenced string, which is always
    // correct regardless of what is currently cached.
    const INLINE_BUFFER_STRING_OFFSET: GuestUSize = 32 * 2;

    let the_string_ptr: MutPtr<CFStringRef> =
        (buf.cast::<u8>() + INLINE_BUFFER_STRING_OFFSET).cast();
    let the_string: CFStringRef = env.mem.read(the_string_ptr);
    if the_string.is_null() {
        return 0;
    }

    let length = CFStringGetLength(env, the_string);
    if idx >= length {
        return 0;
    }

    let idx_u: NSUInteger = idx.try_into().unwrap();
    msg![env;
    the_string characterAtIndex:idx_u]
}

fn CFStringGetCString(
    env: &mut Environment,
    the_string: CFStringRef,
    buffer: MutPtr<u8>,
    buffer_size: CFIndex,
    encoding: CFStringEncoding,
) -> bool {
    if the_string.is_null() || buffer.is_null() || buffer_size <= 0 {
        return false;
    }

    let encoding = CFStringConvertEncodingToNSStringEncoding(env, encoding);
    let buffer_size_u = buffer_size as NSUInteger;
    msg![env;
    the_string getCString:buffer maxLength:buffer_size_u encoding:encoding]
}

fn CFStringGetCStringPtr(
    env: &mut Environment,
    the_string: CFStringRef,
    encoding: CFStringEncoding,
) -> ConstPtr<u8> {
    if the_string.is_null() {
        return ConstPtr::null();
    }

    let encoding = CFStringConvertEncodingToNSStringEncoding(env, encoding);
    msg![env;
    the_string cStringUsingEncoding:encoding]
}

fn CFStringGetPascalString(
    env: &mut Environment,
    the_string: CFStringRef,
    buffer: StringPtr,
    buffer_size: CFIndex,
    encoding: CFStringEncoding,
) -> bool {
    if the_string.is_null() || buffer.is_null() || buffer_size < 1 {
        return false;
    }

    log_dbg!(
        "CFStringGetPascalString('{}')",
        ns_string::to_rust_string(env, the_string)
    );
    // The Pascal length counts encoded bytes, even for multibyte text.
    let encoding = CFStringConvertEncodingToNSStringEncoding(env, encoding);
    let text = ns_string::to_rust_string(env, the_string);
    let Some(bytes) = ns_string::encode_string(&text, encoding, false) else {
        return false;
    };
    if bytes.len() >= buffer_size as usize || bytes.len() > u8::MAX as usize {
        return false;
    }
    env.mem.write(buffer, bytes.len() as u8);
    env.mem
        .bytes_at_mut(buffer + 1, bytes.len() as GuestUSize)
        .copy_from_slice(&bytes);
    true
}

fn CFStringGetBytes(
    env: &mut Environment,
    the_string: CFStringRef,
    range: CFRange,
    encoding: CFStringEncoding,
    loss_byte: u8,
    is_external_representation: bool,
    buffer: MutPtr<u8>,
    max_buf_len: CFIndex,
    used_buf_len: MutPtr<CFIndex>,
) -> CFIndex {
    if the_string.is_null() || max_buf_len < 0 {
        return 0;
    }

    if safe_cf_range_to_ns_range(range).is_none() {
        return 0;
    }
    let length = CFStringGetLength(env, the_string);
    // Use checked arithmetic so a hostile range cannot overflow CFIndex
    // (which panics in debug builds).
    let Some(range_end) = range.location.checked_add(range.length) else {
        return 0;
    };
    if range.location > length {
        return 0;
    }
    // The real function doesn't check this: see `-[NSString getBytes:...]`.
    let past_end = range_end > length;
    let range = CFRange {
        location: range.location,
        length: range.length.min(length - range.location),
    };
    let Some(ns_range) = safe_cf_range_to_ns_range(range) else {
        return 0;
    };

    // EUC-KR has no byte order mark, including for external data.
    if encoding == kCFStringEncodingEUC_KR {
        let (count, used) = ns_string::get_euc_kr_bytes(
            env,
            the_string,
            ns_range,
            buffer,
            max_buf_len as NSUInteger,
            loss_byte,
        );
        if !used_buf_len.is_null() {
            env.mem.write(used_buf_len, used as CFIndex);
        }
        return count as CFIndex;
    }
    let encoding_ns = CFStringConvertEncodingToNSStringEncoding(env, encoding);
    let range_length = ns_range.length;
    let substring: id = msg![env; the_string substringWithRange:ns_range];
    let lossy = loss_byte != 0;
    let mut bytes = cf_string_bytes_for_encoding(env, substring, encoding_ns, lossy, loss_byte);
    if bytes.is_none() && !lossy {
        return 0;
    }
    let bytes = bytes.take().unwrap_or_else(|| {
        cf_string_bytes_for_encoding(env, substring, encoding_ns, true, b'?').unwrap()
    });
    let total_bytes: NSUInteger = bytes.len().try_into().unwrap_or(0);

    if !used_buf_len.is_null() {
        env.mem.write(used_buf_len, 0);
    }

    if is_external_representation {
        log!("CFStringGetBytes: external representation requested but not implemented");
        return 0;
    }

    if buffer.is_null() {
        if !used_buf_len.is_null() {
            env.mem
                .write(used_buf_len, total_bytes.try_into().unwrap_or(0));
        }
        return range.length;
    }

    let max_len_u: NSUInteger = max_buf_len.try_into().unwrap_or(0);
    if total_bytes <= max_len_u {
        let dest = env
            .mem
            .bytes_at_mut(buffer, total_bytes.try_into().unwrap_or(0));
        dest.copy_from_slice(&bytes);
        if past_end && total_bytes < max_len_u {
            env.mem.write(buffer + total_bytes, 0);
        }
        if !used_buf_len.is_null() {
            env.mem
                .write(used_buf_len, total_bytes.try_into().unwrap_or(0));
        }
        return range.length;
    }

    let mut converted_chars: NSUInteger = 0;
    let mut converted_bytes: NSUInteger = 0;
    for chars_to_convert in 1..=range_length {
        let prefix_range = NSRange {
            location: 0,
            length: chars_to_convert,
        };
        let prefix: id = msg![env; substring substringWithRange:prefix_range];
        let Some(prefix_bytes_vec) =
            cf_string_bytes_for_encoding(env, prefix, encoding_ns, lossy, loss_byte)
        else {
            break;
        };
        let prefix_bytes = prefix_bytes_vec.len().try_into().unwrap_or(NSUInteger::MAX);
        if prefix_bytes > max_len_u {
            break;
        }
        converted_chars = chars_to_convert;
        converted_bytes = prefix_bytes;
    }

    if converted_chars == 0 {
        return 0;
    }

    let prefix: id = msg![env; substring substringWithRange:(NSRange {
        location: 0,
        length: converted_chars,
    })];
    let Some(prefix_bytes) =
        cf_string_bytes_for_encoding(env, prefix, encoding_ns, lossy, loss_byte)
    else {
        return 0;
    };
    let dest = env
        .mem
        .bytes_at_mut(buffer, converted_bytes.try_into().unwrap_or(0));
    dest.copy_from_slice(&prefix_bytes);

    if !used_buf_len.is_null() {
        env.mem
            .write(used_buf_len, converted_bytes.try_into().unwrap_or(0));
    }
    converted_chars.try_into().unwrap_or(0)
}

fn cf_string_bytes_for_encoding(
    env: &mut Environment,
    string: id,
    encoding: ns_string::NSStringEncoding,
    lossy: bool,
    loss_byte: u8,
) -> Option<Vec<u8>> {
    let rust_string = ns_string::to_rust_string(env, string);
    let loss_byte = if lossy { loss_byte } else { 0 };
    ns_string::encode_string_with_loss_byte(&rust_string, encoding, loss_byte)
}

fn CFStringGetIntValue(env: &mut Environment, string: CFStringRef) -> i32 {
    if string.is_null() {
        return 0;
    }

    msg![env; string intValue]
}

fn CFStringGetDoubleValue(env: &mut Environment, string: CFStringRef) -> f64 {
    if string.is_null() {
        return 0.0;
    }

    msg![env; string doubleValue]
}

// MARK: - Searching

fn CFStringFind(
    env: &mut Environment,
    string: CFStringRef,
    to_find: CFStringRef,
    options: CFStringCompareFlags,
) -> CFRange {
    if string.is_null() || to_find.is_null() {
        return CFRange {
            location: kCFNotFound,
            length: 0,
        };
    }

    let range: NSRange = msg![env; string rangeOfString:to_find options:options];
    let location: CFIndex = if range.location == NSNotFound as NSUInteger {
        kCFNotFound
    } else {
        range.location.try_into().unwrap_or(kCFNotFound)
    };
    CFRange {
        location,
        length: range.length.try_into().unwrap_or(0),
    }
}

fn CFStringFindWithOptions(
    env: &mut Environment,
    string: CFStringRef,
    to_find: CFStringRef,
    range_to_search: CFRange,
    options: CFStringCompareFlags,
    result: MutPtr<CFRange>,
) -> bool {
    if string.is_null() || to_find.is_null() {
        return false;
    }

    let search_range = match safe_cf_range_to_ns_range(range_to_search) {
        Some(r) => r,
        None => return false,
    };
    let found_range: NSRange =
        msg![env; string rangeOfString:to_find options:options range:search_range];

    if found_range.location == NSNotFound as NSUInteger {
        return false;
    }

    if !result.is_null() {
        let cf_range = CFRange {
            location: found_range.location.try_into().unwrap_or(kCFNotFound),
            length: found_range.length.try_into().unwrap_or(0),
        };
        env.mem.write(result, cf_range);
    }

    true
}

fn CFStringFindCharacterFromSet(
    env: &mut Environment,
    string: CFStringRef,
    set: CFTypeRef, // CFCharacterSetRef
    range_to_search: CFRange,
    options: CFStringCompareFlags,
    result: MutPtr<CFRange>,
) -> bool {
    if string.is_null() || set.is_null() {
        return false;
    }

    let search_range = match safe_cf_range_to_ns_range(range_to_search) {
        Some(r) => r,
        None => return false,
    };
    let found_range: NSRange =
        msg![env; string rangeOfCharacterFromSet:set options:options range:search_range];

    if found_range.location == NSNotFound as NSUInteger {
        return false;
    }

    if !result.is_null() {
        let cf_range = CFRange {
            location: found_range.location.try_into().unwrap_or(kCFNotFound),
            length: found_range.length.try_into().unwrap_or(0),
        };
        env.mem.write(result, cf_range);
    }

    true
}

// MARK: - Comparison

pub type CFStringCompareFlags = CFOptionFlags;
pub fn CFStringCompare(
    env: &mut Environment,
    a: CFStringRef,
    b: CFStringRef,
    flags: CFStringCompareFlags,
) -> CFComparisonResult {
    if a.is_null() && b.is_null() {
        return 0;
        // kCFCompareEqualTo
    }
    if a.is_null() {
        return -1;
        // kCFCompareLessThan
    }
    if b.is_null() {
        return 1;
        // kCFCompareGreaterThan
    }

    msg![env;
    a compare:b options:flags]
}

fn CFStringCompareWithOptions(
    env: &mut Environment,
    a: CFStringRef,
    b: CFStringRef,
    range: CFRange,
    flags: CFStringCompareFlags,
) -> CFComparisonResult {
    if a.is_null() || b.is_null() {
        return if a.is_null() && b.is_null() {
            0
        } else if a.is_null() {
            -1
        } else {
            1
        };
    }

    let ns_range = match safe_cf_range_to_ns_range(range) {
        Some(r) => r,
        None => return 0,
    };
    // Create substring and compare
    let a_sub: id = msg![env; a substringWithRange:ns_range];
    msg![env;
    a_sub compare:b options:flags]
}

fn CFStringCompareWithOptionsAndLocale(
    env: &mut Environment,
    a: CFStringRef,
    b: CFStringRef,
    range: CFRange,
    flags: CFStringCompareFlags,
    locale: CFLocaleRef,
) -> CFComparisonResult {
    if a.is_null() || b.is_null() {
        return if a.is_null() && b.is_null() {
            0
        } else if a.is_null() {
            -1
        } else {
            1
        };
    }

    let ns_range = match safe_cf_range_to_ns_range(range) {
        Some(r) => r,
        None => return 0,
    };
    let a_sub: id = msg![env; a substringWithRange:ns_range];

    if locale.is_null() {
        msg![env;
        a_sub compare:b options:flags]
    } else {
        msg![env;
        a_sub compare:b options:flags range:(NSRange { location: 0, length: msg![env; b length] }) locale:locale]
    }
}

fn CFStringHasPrefix(env: &mut Environment, the_string: CFStringRef, prefix: CFStringRef) -> bool {
    if the_string.is_null() || prefix.is_null() {
        return false;
    }

    msg![env;
    the_string hasPrefix:prefix]
}

fn CFStringHasSuffix(env: &mut Environment, the_string: CFStringRef, suffix: CFStringRef) -> bool {
    if the_string.is_null() || suffix.is_null() {
        return false;
    }

    msg![env;
    the_string hasSuffix:suffix]
}

// MARK: - Mutation

fn CFStringAppend(
    env: &mut Environment,
    the_string: CFMutableStringRef,
    appended_string: CFStringRef,
) {
    if the_string.is_null() || appended_string.is_null() {
        return;
    }

    () = msg![env;
    the_string appendString:appended_string]
}

fn CFStringAppendCString(
    env: &mut Environment,
    string: CFMutableStringRef,
    c_string: ConstPtr<u8>,
    encoding: CFStringEncoding,
) {
    if string.is_null() || c_string.is_null() {
        return;
    }

    let encoding = CFStringConvertEncodingToNSStringEncoding(env, encoding);
    let to_append: id = msg_class![env;
    NSString stringWithCString:c_string encoding:encoding];

    if !to_append.is_null() {
        () = msg![env; string appendString:to_append];
    }
}

fn CFStringAppendCharacters(
    env: &mut Environment,
    the_string: CFMutableStringRef,
    chars: ConstPtr<unichar>,
    num_chars: CFIndex,
) {
    if the_string.is_null() || chars.is_null() || num_chars <= 0 {
        return;
    }

    let temp = CFStringCreateWithCharacters(env, kCFAllocatorDefault, chars, num_chars);
    if !temp.is_null() {
        () = msg![env; the_string appendString:temp];
        CFRelease(env, temp);
    }
}

fn CFStringAppendFormat(
    env: &mut Environment,
    string: CFMutableStringRef,
    _format_options: CFDictionaryRef,
    format: CFStringRef,
    dots: DotDotDot,
) {
    if string.is_null() || format.is_null() {
        return;
    }

    let res = ns_string::with_format(env, format, dots.start());
    let to_append: id = ns_string::from_rust_string(env, res);
    if !to_append.is_null() {
        () = msg![env; string appendString:to_append];
    }
}

fn CFStringInsert(
    env: &mut Environment,
    string: CFMutableStringRef,
    idx: CFIndex,
    inserted_str: CFStringRef,
) {
    if string.is_null() || inserted_str.is_null() || idx < 0 {
        return;
    }

    let length = CFStringGetLength(env, string);
    if idx > length {
        return;
    }

    let idx_u: NSUInteger = idx.try_into().unwrap();
    () = msg![env; string insertString:inserted_str atIndex:idx_u];
}

fn CFStringDelete(env: &mut Environment, string: CFMutableStringRef, range: CFRange) {
    if string.is_null() {
        return;
    }

    let ns_range = match safe_cf_range_to_ns_range(range) {
        Some(r) => r,
        None => return,
    };
    let length = CFStringGetLength(env, string);
    // Use checked arithmetic so a hostile range cannot overflow CFIndex
    // (which panics in debug builds).
    let Some(range_end) = range.location.checked_add(range.length) else {
        return;
    };
    if range_end > length {
        return;
    }

    () = msg![env; string deleteCharactersInRange:ns_range];
}

fn CFStringReplace(
    env: &mut Environment,
    string: CFMutableStringRef,
    range: CFRange,
    replacement: CFStringRef,
) {
    if string.is_null() || replacement.is_null() {
        return;
    }

    let ns_range = match safe_cf_range_to_ns_range(range) {
        Some(r) => r,
        None => return,
    };
    let length = CFStringGetLength(env, string);
    // Use checked arithmetic so a hostile range cannot overflow CFIndex
    // (which panics in debug builds).
    let Some(range_end) = range.location.checked_add(range.length) else {
        return;
    };
    if range_end > length {
        return;
    }

    () = msg![env; string replaceCharactersInRange:ns_range withString:replacement];
}

fn CFStringReplaceAll(env: &mut Environment, string: CFMutableStringRef, replacement: CFStringRef) {
    if string.is_null() || replacement.is_null() {
        return;
    }

    () = msg![env; string setString:replacement];
}

fn CFStringFindAndReplace(
    env: &mut Environment,
    string: CFMutableStringRef,
    string_to_find: CFStringRef,
    replacement_string: CFStringRef,
    range_to_search: CFRange,
    compare_options: CFStringCompareFlags,
) -> CFIndex {
    if string.is_null() || string_to_find.is_null() || replacement_string.is_null() {
        return 0;
    }

    let ns_range = match safe_cf_range_to_ns_range(range_to_search) {
        Some(r) => r,
        None => return 0,
    };
    let length = CFStringGetLength(env, string);
    // Use checked arithmetic so a hostile range cannot overflow CFIndex
    // (which panics in debug builds).
    let Some(range_end) = range_to_search.location.checked_add(range_to_search.length) else {
        return 0;
    };
    if range_end > length {
        return 0;
    }

    let count: NSUInteger = msg![env;
    string
        replaceOccurrencesOfString:string_to_find
        withString:replacement_string
        options:compare_options
        range:ns_range];
    count.try_into().unwrap_or(0)
}

fn CFStringPad(
    env: &mut Environment,
    string: CFMutableStringRef,
    pad_string: CFStringRef,
    length: CFIndex,
    index_into_pad: CFIndex,
) {
    if string.is_null() || pad_string.is_null() || length < 0 || index_into_pad < 0 {
        return;
    }

    let current_len = CFStringGetLength(env, string);
    if current_len >= length {
        return;
        // Already long enough
    }

    let pad_len = CFStringGetLength(env, pad_string);
    if pad_len == 0 {
        return;
    }

    let needed = length - current_len;
    let mut padded = 0;
    while padded < needed {
        let start_idx = index_into_pad % pad_len;
        let chars_to_add = (needed - padded).min(pad_len - start_idx);

        let range = CFRange {
            location: start_idx,
            length: chars_to_add,
        };
        let substring: id =
            msg![env; pad_string substringWithRange:(safe_cf_range_to_ns_range(range).unwrap())];
        () = msg![env; string appendString:substring];

        padded += chars_to_add;
    }
}

fn CFStringTrim(env: &mut Environment, string: CFMutableStringRef, trim_string: CFStringRef) {
    if string.is_null() || trim_string.is_null() {
        return;
    }

    // Create character set first, then use it
    let char_set: id = msg_class![env;
    NSCharacterSet characterSetWithCharactersInString:trim_string];
    let trimmed: id = msg![env; string stringByTrimmingCharactersInSet:char_set];
    () = msg![env; string setString:trimmed];
}

fn CFStringTrimWhitespace(env: &mut Environment, string: CFMutableStringRef) {
    if string.is_null() {
        return;
    }

    let whitespace_set: id = msg_class![env; NSCharacterSet whitespaceAndNewlineCharacterSet];
    let trimmed: id = msg![env;
    string stringByTrimmingCharactersInSet:whitespace_set];
    () = msg![env; string setString:trimmed];
}

// MARK: - Case transformations

fn CFStringLowercase(env: &mut Environment, string: CFMutableStringRef, _locale: CFLocaleRef) {
    if string.is_null() {
        return;
    }

    // Locale-specific rules (e.g. Turkish dotless i) are not emulated; the
    // default Unicode mapping matches the vast majority of app usage.
    let lowercase: id = msg![env;
    string lowercaseString];
    () = msg![env; string setString:lowercase];
}

fn CFStringUppercase(env: &mut Environment, string: CFMutableStringRef, _locale: CFLocaleRef) {
    if string.is_null() {
        return;
    }

    // See CFStringLowercase: locale-specific rules are not emulated.
    let uppercase: id = msg![env;
    string uppercaseString];
    () = msg![env; string setString:uppercase];
}

fn CFStringCapitalize(env: &mut Environment, string: CFMutableStringRef, _locale: CFLocaleRef) {
    if string.is_null() {
        return;
    }

    // See CFStringLowercase: locale-specific rules are not emulated.
    let capitalized: id = msg![env;
    string capitalizedString];
    () = msg![env; string setString:capitalized];
}

// MARK: - Normalization and transformation

fn CFStringNormalize(
    env: &mut Environment,
    the_string: CFMutableStringRef,
    the_form: CFStringNormalizationForm,
) {
    if the_string.is_null() {
        return;
    }

    let str_content = ns_string::to_rust_string(env, the_string);

    // Apple docs: CFStringNormalize performs in-place Unicode normalization
    // on a mutable string. The four normalization forms are:
    // - FormD (NFD): Canonical Decomposition
    // - FormKD (NFKD): Compatibility Decomposition
    // - FormC (NFC): Canonical Decomposition followed by Canonical Composition
    // - FormKC (NFKC): Compatibility Decomposition followed by Canonical Composition
    //
    // For ASCII-only strings (the common case in iOS game paths), all forms
    // are identity operations. We detect ASCII-only content and skip
    // processing. For non-ASCII content we perform the normalization using
    // Rust's built-in Unicode character decomposition/composition tables.

    // Fast path: if the string is entirely ASCII, normalization is a no-op
    // for all four forms.
    if str_content.bytes().all(|b| b < 0x80) {
        return;
    }

    // For non-ASCII strings, perform real Unicode normalization.
    // We implement this using Rust's char::decompose_canonical /
    // char::decompose_compatible and manual canonical composition.
    let normalized = match the_form {
        kCFStringNormalizationFormD => {
            // NFD: Canonical Decomposition
            unicode_nfd(&str_content)
        }
        kCFStringNormalizationFormKD => {
            // NFKD: Compatibility Decomposition
            unicode_nfkd(&str_content)
        }
        kCFStringNormalizationFormC => {
            // NFC: Canonical Decomposition + Canonical Composition
            unicode_nfc(&str_content)
        }
        kCFStringNormalizationFormKC => {
            // NFKC: Compatibility Decomposition + Canonical Composition
            unicode_nfkc(&str_content)
        }
        _ => {
            log!("Unknown normalization form: {}", the_form);
            return;
        }
    };

    // Write the normalized string back if it changed
    if normalized != str_content.as_ref() {
        let new_str = ns_string::from_rust_string(env, normalized);
        () = msg![env; the_string setString:new_str];
    }
}

fn CFStringTransform(
    env: &mut Environment,
    string: CFMutableStringRef,
    _range: MutPtr<CFRange>,
    transform: CFStringRef,
    reverse: bool,
) -> bool {
    if string.is_null() || transform.is_null() {
        return false;
    }

    let transform_name = ns_string::to_rust_string(env, transform);
    log_dbg!(
        "CFStringTransform('{}', reverse={})",
        transform_name,
        reverse
    );

    // Apple's public constants (e.g. kCFStringTransformStripDiacritics) hold
    // names without a "StringTransform" prefix, but guest code may also pass
    // the prefixed or ICU-style spelling; accept all of them.
    let name = transform_name
        .strip_prefix("StringTransform")
        .unwrap_or(&transform_name);

    // Approximate but adequate for the transforms real apps actually use.
    // Transliterations we cannot perform (e.g. CJK -> Latin) are reported as
    // success with the string unchanged, so callers do not take error paths.
    match name {
        "StripDiacritics" | "StripCombiningMarks" | "Latin-ASCII" => {
            // NSDiacriticInsensitiveSearch strips accents/diacritics.
            let folded: id = msg![env;
            string
                stringByFoldingWithOptions:128 // NSCaseInsensitiveSearch + NSDiacriticInsensitiveSearch
                locale:nil];
            () = msg![env; string setString:folded];
            true
        }
        "ToLatin" | "Any-Latin" => {
            let content = ns_string::to_rust_string(env, string);
            if !content.bytes().all(|b| b < 0x80) {
                // Best-effort: fold away diacritics; leave other scripts
                // untouched.
                let folded: id = msg![env;
                string
                    stringByFoldingWithOptions:128 // NSCaseInsensitiveSearch + NSDiacriticInsensitiveSearch
                    locale:nil];
                () = msg![env; string setString:folded];
            }
            true
        }
        "Lower" => {
            let lowered: id = msg![env; string lowercaseString];
            () = msg![env; string setString:lowered];
            true
        }
        "Upper" => {
            let uppered: id = msg![env; string uppercaseString];
            () = msg![env; string setString:uppered];
            true
        }
        _ => {
            log_dbg!(
                "CFStringTransform: unsupported transform '{}'; returning false",
                name
            );
            false
        }
    }
}

// MARK: - Type info

fn CFStringGetTypeID(_env: &mut Environment) -> u32 {
    // Return a fake CFTypeID for CFString
    0x43465374 // 'CFSt' in hex
}

// MARK: - Exports

/// `Boolean CFStringGetFileSystemRepresentation(CFStringRef string,
///                                              char *buffer,
///                                              CFIndex maxBufLen)`
///
/// Per Apple docs: "Extracts the contents of a string object and stores
/// them in a C-string buffer in a form suitable for use with POSIX file
/// system calls. Returns true if the operation was successful."
/// The file system representation on iOS is UTF-8.
/// Reference: https://developer.apple.com/documentation/corefoundation/1542721-cfstringgetfilesystemrepresentat
fn CFStringGetFileSystemRepresentation(
    env: &mut Environment,
    the_string: CFStringRef,
    buffer: MutPtr<u8>,
    max_buf_len: CFIndex,
) -> bool {
    if the_string.is_null() || buffer.is_null() || max_buf_len <= 0 {
        return false;
    }
    // File system representation is always UTF-8 on iOS/macOS
    CFStringGetCString(env, the_string, buffer, max_buf_len, kCFStringEncodingUTF8)
}

fn CFStringCreateExternalRepresentation(
    env: &mut Environment,
    _alloc: CFAllocatorRef,
    the_string: CFStringRef,
    encoding: CFStringEncoding,
    loss_byte: u8,
) -> CFTypeRef {
    if the_string == nil {
        return nil;
    }

    let ns_encoding = CFStringConvertEncodingToNSStringEncoding(env, encoding);
    let single_byte = !matches!(
        ns_encoding,
        ns_string::NSUTF16StringEncoding | ns_string::NSUTF32StringEncoding
    );
    let data: id = if single_byte && loss_byte != 0 {
        let text = ns_string::to_rust_string(env, the_string);
        let bytes = ns_string::encode_string_with_loss_byte(&text, ns_encoding, loss_byte);
        ns_string::data_from_encoded_bytes(env, &bytes.unwrap_or_default())
    } else {
        // This adds the byte order mark.
        let lossy = loss_byte != 0;
        msg![env; the_string dataUsingEncoding:ns_encoding allowLossyConversion:lossy]
    };

    // Create returns a retained reference.
    if data != nil {
        let _: () = msg![env; data retain];
    }

    data
}

// =============================================================================
// MARK: - Unicode Normalization Helpers
// =============================================================================

/// Canonical Ordering Algorithm: sort combining marks by their Canonical
/// Combining Class (ccc). We use a simplified lookup that covers the most
/// common combining characters (accents, diacritics used in Latin/Cyrillic).
fn canonical_combining_class(ch: char) -> u8 {
    let cp = ch as u32;
    // Most characters have ccc=0 (starter). We handle the common ranges:
    match cp {
        // Combining Diacritical Marks (U+0300..U+036F)
        0x0300..=0x0314 => 230, // Above
        0x0315 => 232,          // Above Right
        0x0316..=0x0319 => 220, // Below
        0x031A => 232,
        0x031B => 216, // Attached Below Left (horn)
        0x031C..=0x0320 => 220,
        0x0321..=0x0322 => 202, // Attached Below
        0x0323..=0x0326 => 220,
        0x0327..=0x0328 => 202, // Attached Below (cedilla, ogonek)
        0x0329..=0x0333 => 220,
        0x0334..=0x0338 => 1, // Overlay
        0x0339..=0x033C => 220,
        0x033D..=0x0344 => 230,
        0x0345 => 240, // Iota subscript
        0x0346..=0x034E => 230,
        0x0350..=0x0352 => 230,
        0x0353..=0x0356 => 220,
        0x0357 => 230,
        0x0358 => 232,
        0x0359..=0x035A => 220,
        0x035B => 230,
        0x035C => 233,
        0x035D..=0x035E => 234,
        0x035F => 233,
        0x0360..=0x0361 => 234,
        0x0362 => 233,
        0x0363..=0x036F => 230,
        // Hebrew accents (simplified)
        0x0591..=0x05BD => 220,
        0x05BF => 23,
        0x05C1 => 24,
        0x05C2 => 25,
        0x05C4 => 230,
        0x05C5 => 220,
        0x05C7 => 18,
        // Arabic (simplified: most combining marks are 230 or 220)
        0x064B..=0x065F => 230,
        0x0670 => 35,
        // Devanagari nukta / virama
        0x093C => 7,
        0x094D => 9,
        // Bengali, Gurmukhi, etc. nukta / virama
        0x09BC => 7,
        0x09CD => 9,
        0x0A3C => 7,
        0x0A4D => 9,
        0x0ABC => 7,
        0x0ACD => 9,
        0x0B3C => 7,
        0x0B4D => 9,
        0x0BCD => 9,
        0x0C4D => 9,
        0x0CCD => 9,
        0x0D4D => 9,
        // Thai / Lao
        0x0E38..=0x0E3A => 103,
        0x0E48..=0x0E4B => 107,
        0x0EB8..=0x0EB9 => 118,
        0x0EC8..=0x0ECB => 122,
        // Combining Diacritical Marks Extended / Supplement (common ones)
        0x1DC0..=0x1DFF => 230,
        0x20D0..=0x20DC => 230,
        0x20DD..=0x20E0 => 0, // Enclosing marks
        0x20E1 => 230,
        0x20E2..=0x20E4 => 0,
        0x20E5..=0x20F0 => 230,
        // Combining Half Marks
        0xFE20..=0xFE2F => 230,
        _ => 0,
    }
}

/// Sort combining mark sequence by canonical combining class (stable sort).
fn canonical_sort(buffer: &mut Vec<char>) {
    // Find runs of non-starters and sort them by ccc.
    let len = buffer.len();
    let mut i = 0;
    while i < len {
        if canonical_combining_class(buffer[i]) == 0 {
            i += 1;
            continue;
        }
        // Found start of combining sequence
        let start = i;
        while i < len && canonical_combining_class(buffer[i]) != 0 {
            i += 1;
        }
        // Stable sort by ccc
        buffer[start..i].sort_by_key(|&ch| canonical_combining_class(ch));
    }
}

/// NFD: Canonical Decomposition.
/// Decomposes each character to its canonical decomposition, then applies
/// canonical ordering.
fn unicode_nfd(input: &str) -> String {
    let mut buffer: Vec<char> = Vec::with_capacity(input.len());
    for ch in input.chars() {
        decompose_canonical(ch, &mut buffer);
    }
    canonical_sort(&mut buffer);
    buffer.into_iter().collect()
}

/// The text without accents and other marks above or below its letters.
pub(crate) fn strip_diacritics(input: &str) -> String {
    let marks = |c: &char| !matches!(*c, '\u{300}'..='\u{36f}' | '\u{1dc0}'..='\u{1dff}');
    unicode_nfc(&unicode_nfd(input).chars().filter(marks).collect::<String>())
}

/// NFKD: Compatibility Decomposition.
fn unicode_nfkd(input: &str) -> String {
    let mut buffer: Vec<char> = Vec::with_capacity(input.len());
    for ch in input.chars() {
        decompose_compatible(ch, &mut buffer);
    }
    canonical_sort(&mut buffer);
    buffer.into_iter().collect()
}

/// NFC: Canonical Decomposition + Canonical Composition.
fn unicode_nfc(input: &str) -> String {
    let decomposed = unicode_nfd(input);
    canonical_compose(&decomposed)
}

/// NFKC: Compatibility Decomposition + Canonical Composition.
fn unicode_nfkc(input: &str) -> String {
    let decomposed = unicode_nfkd(input);
    canonical_compose(&decomposed)
}

/// Canonical Decomposition for a single character.
/// Uses Rust's built-in char methods where possible. For characters that
/// don't have simple decompositions, outputs the character as-is.
fn decompose_canonical(ch: char, output: &mut Vec<char>) {
    // Common precomposed Latin characters (NFC -> NFD mappings)
    // This covers the vast majority of characters apps will encounter.
    match ch {
        '\u{00C0}' => {
            output.push('A');
            output.push('\u{0300}');
        } // À
        '\u{00C1}' => {
            output.push('A');
            output.push('\u{0301}');
        } // Á
        '\u{00C2}' => {
            output.push('A');
            output.push('\u{0302}');
        } // Â
        '\u{00C3}' => {
            output.push('A');
            output.push('\u{0303}');
        } // Ã
        '\u{00C4}' => {
            output.push('A');
            output.push('\u{0308}');
        } // Ä
        '\u{00C5}' => {
            output.push('A');
            output.push('\u{030A}');
        } // Å
        '\u{00C7}' => {
            output.push('C');
            output.push('\u{0327}');
        } // Ç
        '\u{00C8}' => {
            output.push('E');
            output.push('\u{0300}');
        } // È
        '\u{00C9}' => {
            output.push('E');
            output.push('\u{0301}');
        } // É
        '\u{00CA}' => {
            output.push('E');
            output.push('\u{0302}');
        } // Ê
        '\u{00CB}' => {
            output.push('E');
            output.push('\u{0308}');
        } // Ë
        '\u{00CC}' => {
            output.push('I');
            output.push('\u{0300}');
        } // Ì
        '\u{00CD}' => {
            output.push('I');
            output.push('\u{0301}');
        } // Í
        '\u{00CE}' => {
            output.push('I');
            output.push('\u{0302}');
        } // Î
        '\u{00CF}' => {
            output.push('I');
            output.push('\u{0308}');
        } // Ï
        '\u{00D1}' => {
            output.push('N');
            output.push('\u{0303}');
        } // Ñ
        '\u{00D2}' => {
            output.push('O');
            output.push('\u{0300}');
        } // Ò
        '\u{00D3}' => {
            output.push('O');
            output.push('\u{0301}');
        } // Ó
        '\u{00D4}' => {
            output.push('O');
            output.push('\u{0302}');
        } // Ô
        '\u{00D5}' => {
            output.push('O');
            output.push('\u{0303}');
        } // Õ
        '\u{00D6}' => {
            output.push('O');
            output.push('\u{0308}');
        } // Ö
        '\u{00D9}' => {
            output.push('U');
            output.push('\u{0300}');
        } // Ù
        '\u{00DA}' => {
            output.push('U');
            output.push('\u{0301}');
        } // Ú
        '\u{00DB}' => {
            output.push('U');
            output.push('\u{0302}');
        } // Û
        '\u{00DC}' => {
            output.push('U');
            output.push('\u{0308}');
        } // Ü
        '\u{00DD}' => {
            output.push('Y');
            output.push('\u{0301}');
        } // Ý
        '\u{00E0}' => {
            output.push('a');
            output.push('\u{0300}');
        } // à
        '\u{00E1}' => {
            output.push('a');
            output.push('\u{0301}');
        } // á
        '\u{00E2}' => {
            output.push('a');
            output.push('\u{0302}');
        } // â
        '\u{00E3}' => {
            output.push('a');
            output.push('\u{0303}');
        } // ã
        '\u{00E4}' => {
            output.push('a');
            output.push('\u{0308}');
        } // ä
        '\u{00E5}' => {
            output.push('a');
            output.push('\u{030A}');
        } // å
        '\u{00E7}' => {
            output.push('c');
            output.push('\u{0327}');
        } // ç
        '\u{00E8}' => {
            output.push('e');
            output.push('\u{0300}');
        } // è
        '\u{00E9}' => {
            output.push('e');
            output.push('\u{0301}');
        } // é
        '\u{00EA}' => {
            output.push('e');
            output.push('\u{0302}');
        } // ê
        '\u{00EB}' => {
            output.push('e');
            output.push('\u{0308}');
        } // ë
        '\u{00EC}' => {
            output.push('i');
            output.push('\u{0300}');
        } // ì
        '\u{00ED}' => {
            output.push('i');
            output.push('\u{0301}');
        } // í
        '\u{00EE}' => {
            output.push('i');
            output.push('\u{0302}');
        } // î
        '\u{00EF}' => {
            output.push('i');
            output.push('\u{0308}');
        } // ï
        '\u{00F1}' => {
            output.push('n');
            output.push('\u{0303}');
        } // ñ
        '\u{00F2}' => {
            output.push('o');
            output.push('\u{0300}');
        } // ò
        '\u{00F3}' => {
            output.push('o');
            output.push('\u{0301}');
        } // ó
        '\u{00F4}' => {
            output.push('o');
            output.push('\u{0302}');
        } // ô
        '\u{00F5}' => {
            output.push('o');
            output.push('\u{0303}');
        } // õ
        '\u{00F6}' => {
            output.push('o');
            output.push('\u{0308}');
        } // ö
        '\u{00F9}' => {
            output.push('u');
            output.push('\u{0300}');
        } // ù
        '\u{00FA}' => {
            output.push('u');
            output.push('\u{0301}');
        } // ú
        '\u{00FB}' => {
            output.push('u');
            output.push('\u{0302}');
        } // û
        '\u{00FC}' => {
            output.push('u');
            output.push('\u{0308}');
        } // ü
        '\u{00FD}' => {
            output.push('y');
            output.push('\u{0301}');
        } // ý
        '\u{00FF}' => {
            output.push('y');
            output.push('\u{0308}');
        } // ÿ
        // Hangul decomposition (LV and LVT syllables)
        ch if ('\u{AC00}'..='\u{D7A3}').contains(&ch) => {
            let s_index = ch as u32 - 0xAC00;
            let l = 0x1100 + s_index / (21 * 28);
            let v = 0x1161 + (s_index % (21 * 28)) / 28;
            let t = s_index % 28;
            output.push(char::from_u32(l).unwrap());
            output.push(char::from_u32(v).unwrap());
            if t != 0 {
                output.push(char::from_u32(0x11A7 + t).unwrap());
            }
        }
        // Default: character has no decomposition, output as-is
        _ => output.push(ch),
    }
}

/// Compatibility Decomposition — includes canonical decompositions plus
/// compatibility mappings (e.g. ﬁ -> fi, ² -> 2, etc.)
fn decompose_compatible(ch: char, output: &mut Vec<char>) {
    match ch {
        // Compatibility mappings for common characters
        '\u{FB01}' => {
            output.push('f');
            output.push('i');
        } // ﬁ
        '\u{FB02}' => {
            output.push('f');
            output.push('l');
        } // ﬂ
        '\u{00B2}' => output.push('2'), // ²
        '\u{00B3}' => output.push('3'), // ³
        '\u{00B9}' => output.push('1'), // ¹
        '\u{00BC}' => {
            output.push('1');
            output.push('/');
            output.push('4');
        }
        '\u{00BD}' => {
            output.push('1');
            output.push('/');
            output.push('2');
        }
        '\u{00BE}' => {
            output.push('3');
            output.push('/');
            output.push('4');
        }
        '\u{2002}' => output.push(' '),              // En space
        '\u{2003}' => output.push(' '),              // Em space
        '\u{2004}'..='\u{200A}' => output.push(' '), // Various spaces
        '\u{2024}' => output.push('.'),              // One dot leader
        '\u{2025}' => {
            output.push('.');
            output.push('.');
        } // Two dot leader
        '\u{2026}' => {
            output.push('.');
            output.push('.');
            output.push('.');
        } // Ellipsis
        // For everything else, fall through to canonical decomposition
        _ => decompose_canonical(ch, output),
    }
}

/// Canonical Composition: takes a decomposed string and composes characters
/// where possible (the inverse of NFD for precomposed forms).
fn canonical_compose(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    if chars.is_empty() {
        return String::new();
    }

    let mut result: Vec<char> = Vec::with_capacity(chars.len());
    result.push(chars[0]);

    for i in 1..chars.len() {
        let ch = chars[i];
        let ccc = canonical_combining_class(ch);

        // Try to compose with the last starter in result
        let last_starter_idx = if ccc == 0 {
            // ch is a starter; try to compose with previous starter
            result.len() - 1
        } else {
            // ch is a combining mark; find the last starter
            let mut idx = result.len();
            while idx > 0 {
                idx -= 1;
                if canonical_combining_class(result[idx]) == 0 {
                    break;
                }
            }
            idx
        };

        // Check if there's a blocked combining character between starter and ch
        let blocked = if ccc == 0 {
            false
        } else {
            // A combining character C is blocked from the starter if there's
            // a character B between them with ccc(B) >= ccc(C)
            let mut is_blocked = false;
            for j in (last_starter_idx + 1)..result.len() {
                if canonical_combining_class(result[j]) >= ccc {
                    is_blocked = true;
                    break;
                }
            }
            is_blocked
        };

        if !blocked {
            if let Some(composed) = compose_pair(result[last_starter_idx], ch) {
                result[last_starter_idx] = composed;
                continue;
            }
        }

        result.push(ch);
    }

    result.into_iter().collect()
}

/// Try to compose two characters into a single precomposed character.
/// Returns Some(composed) if the pair has a canonical composition.
fn compose_pair(a: char, b: char) -> Option<char> {
    // Hangul composition (Jamo -> Syllable)
    let l = a as u32;
    let v = b as u32;
    if (0x1100..=0x1112).contains(&l) && (0x1161..=0x1175).contains(&v) {
        // LV composition
        let l_index = l - 0x1100;
        let v_index = v - 0x1161;
        let s = 0xAC00 + (l_index * 21 + v_index) * 28;
        return char::from_u32(s);
    }
    // LVT composition (LV syllable + trailing jamo)
    if (0xAC00..=0xD7A3).contains(&l)
        && (l - 0xAC00).is_multiple_of(28)
        && (0x11A8..=0x11C2).contains(&v)
    {
        let t_index = v - 0x11A7;
        return char::from_u32(l + t_index);
    }

    // Common Latin precomposed character compositions
    match (a, b) {
        ('A', '\u{0300}') => Some('\u{00C0}'),
        ('A', '\u{0301}') => Some('\u{00C1}'),
        ('A', '\u{0302}') => Some('\u{00C2}'),
        ('A', '\u{0303}') => Some('\u{00C3}'),
        ('A', '\u{0308}') => Some('\u{00C4}'),
        ('A', '\u{030A}') => Some('\u{00C5}'),
        ('C', '\u{0327}') => Some('\u{00C7}'),
        ('E', '\u{0300}') => Some('\u{00C8}'),
        ('E', '\u{0301}') => Some('\u{00C9}'),
        ('E', '\u{0302}') => Some('\u{00CA}'),
        ('E', '\u{0308}') => Some('\u{00CB}'),
        ('I', '\u{0300}') => Some('\u{00CC}'),
        ('I', '\u{0301}') => Some('\u{00CD}'),
        ('I', '\u{0302}') => Some('\u{00CE}'),
        ('I', '\u{0308}') => Some('\u{00CF}'),
        ('N', '\u{0303}') => Some('\u{00D1}'),
        ('O', '\u{0300}') => Some('\u{00D2}'),
        ('O', '\u{0301}') => Some('\u{00D3}'),
        ('O', '\u{0302}') => Some('\u{00D4}'),
        ('O', '\u{0303}') => Some('\u{00D5}'),
        ('O', '\u{0308}') => Some('\u{00D6}'),
        ('U', '\u{0300}') => Some('\u{00D9}'),
        ('U', '\u{0301}') => Some('\u{00DA}'),
        ('U', '\u{0302}') => Some('\u{00DB}'),
        ('U', '\u{0308}') => Some('\u{00DC}'),
        ('Y', '\u{0301}') => Some('\u{00DD}'),
        ('a', '\u{0300}') => Some('\u{00E0}'),
        ('a', '\u{0301}') => Some('\u{00E1}'),
        ('a', '\u{0302}') => Some('\u{00E2}'),
        ('a', '\u{0303}') => Some('\u{00E3}'),
        ('a', '\u{0308}') => Some('\u{00E4}'),
        ('a', '\u{030A}') => Some('\u{00E5}'),
        ('c', '\u{0327}') => Some('\u{00E7}'),
        ('e', '\u{0300}') => Some('\u{00E8}'),
        ('e', '\u{0301}') => Some('\u{00E9}'),
        ('e', '\u{0302}') => Some('\u{00EA}'),
        ('e', '\u{0308}') => Some('\u{00EB}'),
        ('i', '\u{0300}') => Some('\u{00EC}'),
        ('i', '\u{0301}') => Some('\u{00ED}'),
        ('i', '\u{0302}') => Some('\u{00EE}'),
        ('i', '\u{0308}') => Some('\u{00EF}'),
        ('n', '\u{0303}') => Some('\u{00F1}'),
        ('o', '\u{0300}') => Some('\u{00F2}'),
        ('o', '\u{0301}') => Some('\u{00F3}'),
        ('o', '\u{0302}') => Some('\u{00F4}'),
        ('o', '\u{0303}') => Some('\u{00F5}'),
        ('o', '\u{0308}') => Some('\u{00F6}'),
        ('u', '\u{0300}') => Some('\u{00F9}'),
        ('u', '\u{0301}') => Some('\u{00FA}'),
        ('u', '\u{0302}') => Some('\u{00FB}'),
        ('u', '\u{0308}') => Some('\u{00FC}'),
        ('y', '\u{0301}') => Some('\u{00FD}'),
        ('y', '\u{0308}') => Some('\u{00FF}'),
        _ => None,
    }
}

/// CFStringTransform built-in transform identifier constants. Apple
/// publishes these as `CFStringRef` globals (`kCFStringTransform…`) in
/// `<CoreFoundation/CFString.h>`; see
/// <https://developer.apple.com/documentation/corefoundation/kcfstringtransformtolatin>.
pub const CONSTANTS: ConstantExports = &[
    (
        "_kCFStringTransformStripCombiningMarks",
        HostConstant::NSString(kCFStringTransformStripCombiningMarks),
    ),
    (
        "_kCFStringTransformToLatin",
        HostConstant::NSString(kCFStringTransformToLatin),
    ),
    (
        "_kCFStringTransformFullwidthHalfwidth",
        HostConstant::NSString(kCFStringTransformFullwidthHalfwidth),
    ),
    (
        "_kCFStringTransformLatinKatakana",
        HostConstant::NSString(kCFStringTransformLatinKatakana),
    ),
    (
        "_kCFStringTransformLatinHiragana",
        HostConstant::NSString(kCFStringTransformLatinHiragana),
    ),
    (
        "_kCFStringTransformHiraganaKatakana",
        HostConstant::NSString(kCFStringTransformHiraganaKatakana),
    ),
    (
        "_kCFStringTransformMandarinLatin",
        HostConstant::NSString(kCFStringTransformMandarinLatin),
    ),
    (
        "_kCFStringTransformLatinHangul",
        HostConstant::NSString(kCFStringTransformLatinHangul),
    ),
    (
        "_kCFStringTransformLatinArabic",
        HostConstant::NSString(kCFStringTransformLatinArabic),
    ),
    (
        "_kCFStringTransformLatinHebrew",
        HostConstant::NSString(kCFStringTransformLatinHebrew),
    ),
    (
        "_kCFStringTransformLatinThai",
        HostConstant::NSString(kCFStringTransformLatinThai),
    ),
    (
        "_kCFStringTransformLatinCyrillic",
        HostConstant::NSString(kCFStringTransformLatinCyrillic),
    ),
    (
        "_kCFStringTransformLatinGreek",
        HostConstant::NSString(kCFStringTransformLatinGreek),
    ),
    (
        "_kCFStringTransformToXMLHex",
        HostConstant::NSString(kCFStringTransformToXMLHex),
    ),
    (
        "_kCFStringTransformToUnicodeName",
        HostConstant::NSString(kCFStringTransformToUnicodeName),
    ),
    (
        "_kCFStringTransformStripDiacritics",
        HostConstant::NSString(kCFStringTransformStripDiacritics),
    ),
];

fn _CFURLComponentsGetURLFragmentAllowedCharacterSet(env: &mut Environment) -> id {
    msg_class![env; NSCharacterSet URLFragmentAllowedCharacterSet]
}

fn _CFURLComponentsGetURLHostAllowedCharacterSet(env: &mut Environment) -> id {
    msg_class![env; NSCharacterSet URLHostAllowedCharacterSet]
}

fn _CFURLComponentsGetURLPasswordAllowedCharacterSet(env: &mut Environment) -> id {
    msg_class![env; NSCharacterSet URLPasswordAllowedCharacterSet]
}

fn _CFURLComponentsGetURLPathAllowedCharacterSet(env: &mut Environment) -> id {
    msg_class![env; NSCharacterSet URLPathAllowedCharacterSet]
}

fn _CFURLComponentsGetURLUserAllowedCharacterSet(env: &mut Environment) -> id {
    msg_class![env; NSCharacterSet URLUserAllowedCharacterSet]
}

fn CFHashBytes(env: &mut Environment, bytes: ConstPtr<u8>, length: super::CFIndex) -> u32 {
    if bytes.is_null() || length <= 0 { return 0; }
    env.mem.bytes_at(bytes, length as u32).iter().fold(0u32, |acc, &byte| {
        let hash = (acc << 4) + u32::from(byte);
        let high = hash & 0xf000_0000;
        (hash ^ (high >> 24)) & !high
    })
}

fn CFStringHashNSString(env: &mut Environment, string: id) -> u32 {
    msg![env; string hash]
}

fn CFStringHashCString(env: &mut Environment, bytes: ConstPtr<u8>, length: super::CFIndex) -> u32 {
    if bytes.is_null() || length < 0 { return 0; }
    let text = env.mem.bytes_at(bytes, length as u32).iter().map(|&byte| char::from(byte)).collect();
    let string = ns_string::from_rust_string(env, text);
    let hash = CFStringHashNSString(env, string);
    crate::objc::release(env, string);
    hash
}

fn __CFStringMakeConstantString(env: &mut Environment, bytes: ConstPtr<u8>) -> id {
    if bytes.is_null() { return crate::objc::nil; }
    let s = String::from_utf8_lossy(env.mem.cstr_at(bytes)).into_owned();
    ns_string::from_rust_string(env, s)
}
fn _CFURLComponentsGetURLQueryAllowedCharacterSet(env: &mut Environment) -> id {
    msg_class![env; NSCharacterSet URLQueryAllowedCharacterSet]
}

// CFStringTokenizer.h permits NULL when there is insufficient evidence.
// Restrict guesses to distinctive scripts. In particular, Latin text alone
// does not identify English, and Han alone does not distinguish CJK languages.
// https://developer.apple.com/documentation/corefoundation/cfstringtokenizercopybeststringlanguage(_:_:)
fn language_from_script(text: &str) -> Option<&'static str> {
    static SCRIPTS: std::sync::OnceLock<regex::RegexSet> = std::sync::OnceLock::new();
    let scripts = SCRIPTS.get_or_init(|| {
        regex::RegexSet::new([
            r"[\p{Hiragana}\p{Katakana}]",
            r"\p{Hangul}",
            r"\p{Thai}",
            r"\p{Greek}",
            r"\p{Armenian}",
            r"\p{Georgian}",
            r"\p{Hebrew}",
            r"\p{Tamil}",
            r"\p{Telugu}",
            r"\p{Kannada}",
            r"\p{Malayalam}",
        ])
        .unwrap()
    });
    let matches = scripts.matches(text);
    if matches.iter().count() != 1 {
        return None;
    }
    let tags = ["ja", "ko", "th", "el", "hy", "ka", "he", "ta", "te", "kn", "ml"];
    matches.iter().next().map(|i| tags[i])
}

fn CFStringTokenizerCopyBestStringLanguage(
    env: &mut Environment,
    string: CFStringRef,
    range: CFRange,
) -> CFStringRef {
    let Some(range) = safe_cf_range_to_ns_range(range) else {
        return nil;
    };
    let length = CFStringGetLength(env, string) as u32;
    if length == 0 || range.location > length || range.length > length - range.location {
        return nil;
    }
    let range = if range.length == 0 {
        NSRange { location: 0, length: length.min(400) }
    } else {
        range
    };
    let part: id = msg![env; string substringWithRange:range];
    let text = ns_string::to_rust_string(env, part);
    if let Some(tag) = language_from_script(&text) {
        let name = ns_string::get_static_str(env, tag);
        CFRetain(env, name)
    } else {
        nil
    }
}

#[test]
fn language_guesses_require_an_unambiguous_script() {
    assert_eq!(language_from_script("日本語です"), Some("ja"));
    assert_eq!(language_from_script("한국어"), Some("ko"));
    assert_eq!(language_from_script("한글 かな"), None);
    assert_eq!(language_from_script("123"), None);
}

pub const FUNCTIONS: FunctionExports = &[
    export_c_func!(CFStringTokenizerCopyBestStringLanguage(_, _)),
    export_c_func!(__CFStringMakeConstantString(_)),
    export_c_func!(_CFURLComponentsGetURLQueryAllowedCharacterSet()),
    export_c_func!(CFHashBytes(_, _)),
    export_c_func!(CFStringHashNSString(_)),
    export_c_func!(CFStringHashCString(_, _)),
    export_c_func!(_CFURLComponentsGetURLFragmentAllowedCharacterSet()),
    export_c_func!(_CFURLComponentsGetURLHostAllowedCharacterSet()),
    export_c_func!(_CFURLComponentsGetURLPasswordAllowedCharacterSet()),
    export_c_func!(_CFURLComponentsGetURLPathAllowedCharacterSet()),
    export_c_func!(_CFURLComponentsGetURLUserAllowedCharacterSet()),

    // Lifecycle
    export_c_func!(CFStringRetain(_)),
    export_c_func!(CFStringRelease(_)),
    // Encoding
    export_c_func!(CFStringConvertEncodingToNSStringEncoding(_)),
    export_c_func!(CFStringConvertNSStringEncodingToEncoding(_)),
    export_c_func!(CFStringIsEncodingAvailable(_)),
    export_c_func!(CFStringGetSystemEncoding()),
    export_c_func!(CFStringGetFastestEncoding(_)),
    export_c_func!(CFStringConvertEncodingToIANACharSetName(_)),
    export_c_func!(CFStringConvertIANACharSetNameToEncoding(_)),
    export_c_func!(CFStringGetSmallestEncoding(_)),
    export_c_func!(CFStringGetMostCompatibleMacStringEncoding(_)),
    // Immutable constructors
    export_c_func!(CFStringCreateCopy(_, _)),
    export_c_func!(CFStringCreateWithBytes(_, _, _, _, _)),
    export_c_func!(CFStringCreateWithBytesNoCopy(_, _, _, _, _, _)),
    export_c_func!(CFStringCreateWithCString(_, _, _)),
    export_c_func!(CFStringCreateWithCStringNoCopy(_, _, _, _)),
    export_c_func!(CFStringCreateWithCharacters(_, _, _)),
    export_c_func!(CFStringCreateWithCharactersNoCopy(_, _, _, _)),
    export_c_func!(CFStringCreateWithFormat(_, _, _, _)),
    export_c_func!(CFStringCreateWithFormatAndArguments(_, _, _, _)),
    export_c_func!(CFStringCreateWithPascalString(_, _, _)),
    export_c_func!(CFStringCreateWithSubstring(_, _, _)),
    export_c_func!(CFStringCreateArrayBySeparatingStrings(_, _, _)),
    export_c_func!(CFStringCreateByCombiningStrings(_, _, _)),
    // Mutable constructors
    export_c_func!(CFStringCreateMutable(_, _)),
    export_c_func!(CFStringCreateMutableCopy(_, _, _)),
    export_c_func!(CFStringCreateMutableWithExternalCharactersNoCopy(
        _,
        _,
        _,
        _,
        _
    )),
    // Queries
    export_c_func!(CFStringGetLength(_)),
    export_c_func!(CFStringGetMaximumSizeForEncoding(_, _)),
    export_c_func!(CFStringGetCharacterAtIndex(_, _)),
    export_c_func!(CFStringGetCharacters(_, _, _)),
    export_c_func!(CFStringGetCharacterFromInlineBuffer(_, _)),
    export_c_func!(CFStringGetCString(_, _, _, _)),
    export_c_func!(CFStringGetCStringPtr(_, _)),
    export_c_func!(CFStringGetPascalString(_, _, _, _)),
    export_c_func!(CFStringGetBytes(_, _, _, _, _, _, _, _)),
    export_c_func!(CFStringGetIntValue(_)),
    export_c_func!(CFStringGetDoubleValue(_)),
    // Searching
    export_c_func!(CFStringFind(_, _, _)),
    export_c_func!(CFStringFindWithOptions(_, _, _, _, _)),
    export_c_func!(CFStringFindCharacterFromSet(_, _, _, _, _)),
    // Comparison
    export_c_func!(CFStringCompare(_, _, _)),
    export_c_func!(CFStringCompareWithOptions(_, _, _, _)),
    export_c_func!(CFStringCompareWithOptionsAndLocale(_, _, _, _, _)),
    export_c_func!(CFStringHasPrefix(_, _)),
    export_c_func!(CFStringHasSuffix(_, _)),
    // Mutation
    export_c_func!(CFStringAppend(_, _)),
    export_c_func!(CFStringAppendCString(_, _, _)),
    export_c_func!(CFStringAppendCharacters(_, _, _)),
    export_c_func!(CFStringAppendFormat(_, _, _, _)),
    export_c_func!(CFStringInsert(_, _, _)),
    export_c_func!(CFStringDelete(_, _)),
    export_c_func!(CFStringReplace(_, _, _)),
    export_c_func!(CFStringReplaceAll(_, _)),
    export_c_func!(CFStringFindAndReplace(_, _, _, _, _)),
    export_c_func!(CFStringPad(_, _, _, _)),
    export_c_func!(CFStringTrim(_, _)),
    export_c_func!(CFStringTrimWhitespace(_)),
    // Case transformations
    export_c_func!(CFStringLowercase(_, _)),
    export_c_func!(CFStringUppercase(_, _)),
    export_c_func!(CFStringCapitalize(_, _)),
    // Normalization and transformation
    export_c_func!(CFStringNormalize(_, _)),
    export_c_func!(CFStringTransform(_, _, _, _)),
    // File system representation
    export_c_func!(CFStringGetFileSystemRepresentation(_, _, _)),
    // Type info — CFStringGetTypeID is exported from cf_type; not duplicated.
    export_c_func!(CFStringCreateExternalRepresentation(_, _, _, _)),
];
