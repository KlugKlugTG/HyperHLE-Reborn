/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSPropertyListSerialization`.

use super::{ns_array, ns_data, ns_dictionary, ns_string, NSInteger, NSUInteger};
use super::ns_value::NSNumberHostObject;
use crate::frameworks::core_foundation::time::apple_epoch;
use crate::fs::GuestPath;
use crate::mem::{ConstPtr, MutPtr, MutVoidPtr};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, Class, ClassExports,
};
use crate::property_list;
use crate::Environment;
use plist::Value;
use std::collections::HashSet;
use std::time::{Duration, SystemTime};

pub type NSPropertyListMutabilityOptions = NSUInteger;
pub const NSPropertyListImmutable: NSPropertyListMutabilityOptions = 0;
pub const NSPropertyListMutableContainers: NSPropertyListMutabilityOptions = 1;
pub const NSPropertyListMutableContainersAndLeaves: NSPropertyListMutabilityOptions = 2;

pub type NSPropertyListFormat = NSUInteger;
const NSPropertyListOpenStepFormat: NSPropertyListFormat = 1;
pub const NSPropertyListXMLFormat_v1_0: NSPropertyListFormat = 100;
pub const NSPropertyListBinaryFormat_v1_0: NSPropertyListFormat = 200;

/// Options for reading a property list. The numeric values are identical to
/// the legacy `NSPropertyListMutabilityOptions`, which is why Apple lets the
/// two be used interchangeably.
pub type NSPropertyListReadOptions = NSUInteger;

fn non_xml_format(bytes: &[u8]) -> NSPropertyListFormat {
    if bytes.starts_with(b"bplist") {
        NSPropertyListBinaryFormat_v1_0
    } else {
        NSPropertyListOpenStepFormat
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSPropertyListSerialization: NSObject

+ (id)dataFromPropertyList:(id)plist
                    format:(NSPropertyListFormat)format
                errorDescription:(MutPtr<id>)error_string { // NSString **
    match write_plist(env, plist, format) {
        Ok(data) => data,
        Err(message) => {
            if !error_string.is_null() {
                let description = ns_string::from_rust_string(env, message.to_owned());
                env.mem.write(error_string, description);
            }
            nil
        }
    }
}

// Apple supports XML and binary writes. No write options are defined.
// https://developer.apple.com/documentation/foundation/propertylistserialization/data(frompropertylist:format:options:)
+ (id)dataWithPropertyList:(id)plist
                    format:(NSPropertyListFormat)format
                   options:(NSUInteger)_options
                     error:(MutPtr<id>)error { // NSError **
    match write_plist(env, plist, format) {
        Ok(data) => data,
        Err(message) => {
            if !error.is_null() {
                let domain = ns_string::get_static_str(env, "NSCocoaErrorDomain");
                let key = ns_string::get_static_str(env, "NSDebugDescription");
                let description = ns_string::from_rust_string(env, message.to_owned());
                let info = ns_dictionary::dict_from_keys_and_objects(env, &[(key, description)]);
                let code: NSInteger = 3852; // NSPropertyListWriteInvalidError
                let err: id = msg_class![env; NSError errorWithDomain:domain code:code userInfo:info];
                release(env, info);
                release(env, description);
                env.mem.write(error, err);
            }
            nil
        }
    }
}

+ (bool)propertyList:(id)plist isValidForFormat:(NSPropertyListFormat)format {
    matches!(format, NSPropertyListOpenStepFormat | NSPropertyListXMLFormat_v1_0 | NSPropertyListBinaryFormat_v1_0) &&
        serialize_plist(env, plist, format, &mut HashSet::new()).is_ok()
}

+ (id)propertyListFromData:(id)data // NSData *
          mutabilityOption:(NSPropertyListMutabilityOptions)opt
                    format:(MutPtr<NSPropertyListFormat>)format
          errorDescription:(MutPtr<id>)error_string { // NSString **
    let slice = ns_data::to_rust_slice(env, data);

    if let Ok(root) = property_list::read_xml(slice) {
        if !format.is_null() {
            env.mem.write(format, NSPropertyListXMLFormat_v1_0);
        }
        let property_list = deserialize_plist(env, &root, opt);
        return autorelease(env, property_list)
    }

    if let Ok(root) = property_list::read(slice) {
        if !format.is_null() {
            let detected = non_xml_format(slice);
            env.mem.write(format, detected);
        }
        let property_list = deserialize_plist(env, &root, opt);
        return autorelease(env, property_list)
    }

    if !error_string.is_null() {
        let error_message = ns_string::from_rust_string(env, String::from("Failed to parse plist"));
        env.mem.write(error_string, error_message);
        autorelease(env, error_message);
    }

    nil
}

// `+ (id)propertyListWithData:(NSData *)data
//             options:(NSPropertyListReadOptions)opt
//              format:(NSPropertyListFormat *)format
//               error:(NSError **)error;`
//
// Modern replacement (available since iOS 4.0 / macOS 10.6) for the
// deprecated `propertyListFromData:mutabilityOption:format:errorDescription:`.
// Per Apple's Foundation documentation
// (<https://developer.apple.com/documentation/foundation/nspropertylistserialization/1409678-propertylist>):
// `opt` selects container/leaf mutability (same numeric values as the legacy
// mutability options), `format` (which may be NULL) receives the detected
// on-disk format, `error` (which may be NULL) receives an `NSError` describing
// any failure, and the method returns the decoded, autoreleased property-list
// object — or `nil` when the data cannot be parsed.
+ (id)propertyListWithData:(id)data // NSData *
                   options:(NSPropertyListReadOptions)opt
                    format:(MutPtr<NSPropertyListFormat>)format
                     error:(MutPtr<id>)error { // NSError **
    if data == nil {
        if !error.is_null() {
            let err = make_plist_read_error(env, "Data parameter is nil");
            env.mem.write(error, err);
        }
        return nil;
    }

    let slice = ns_data::to_rust_slice(env, data);

    // Apple's parser auto-detects the format. Try XML first, then binary,
    // matching the legacy code path above.
    let parsed = property_list::read_xml(slice)
        .map(|root| (root, NSPropertyListXMLFormat_v1_0))
        .or_else(|_| {
            property_list::read(slice)
                .map(|root| (root, non_xml_format(slice)))
        });

    match parsed {
        Ok((root, detected_format)) => {
            if !format.is_null() {
                env.mem.write(format, detected_format);
            }
            let property_list = deserialize_plist(env, &root, opt);
            autorelease(env, property_list)
        }
        Err(_) => {
            if !error.is_null() {
                let err = make_plist_read_error(env, "Failed to parse property list data");
                env.mem.write(error, err);
            }
            nil
        }
    }
}

@end

};

/// Build an autoreleased `NSError` in the Cocoa error domain describing a
/// property-list read failure. The code `3840` is
/// `NSPropertyListReadCorruptError`, the value Foundation reports when the
/// supplied data is not a valid property list. Returned by
/// `+propertyListWithData:options:format:error:` on failure.
fn make_plist_read_error(env: &mut Environment, message: &str) -> id {
    log_dbg!("NSPropertyListSerialization read error: {}", message);
    let domain = ns_string::from_rust_string(env, String::from("NSCocoaErrorDomain"));
    let code: NSInteger = 3840; // NSPropertyListReadCorruptError
    let err: id = msg_class![env; NSError errorWithDomain:domain code:code userInfo:nil];
    release(env, domain);
    err
}

/// Internals of `initWithContentsOfFile:` on `NSArray` and `NSDictionary`.
/// Returns `nil` on failure.
pub(super) fn deserialize_plist_from_file(
    env: &mut Environment,
    path: &GuestPath,
    array_expected: bool,
) -> id {
    log_dbg!("Reading plist from {:?}.", path);
    let Ok(bytes) = env.fs.read(path) else {
        log_dbg!("Couldn't read file, returning nil.");
        return nil;
    };

    let root = match property_list::read(&bytes) {
        Ok(root) => root,
        Err(err) => {
            log_dbg!("Couldn't parse plist, returning nil: {}", err);
            return nil;
        }
    };

    if array_expected && root.as_array().is_none() {
        log_dbg!("Plist root is not array, returning nil.");
        return nil;
    }
    if !array_expected && root.as_dictionary().is_none() {
        log_dbg!("Plist root is not dictionary, returning nil.");
        return nil;
    }

    // Note: The top-most container mutability may change
    // depending on the caller.
    // (see `NSMutableArray` and `NSMutableDictionary` implementations)
    deserialize_plist(env, &root, NSPropertyListImmutable)
}

/// CF-level entry point for `CFPropertyListCreateFromXMLData`.
///
/// Parses XML plist `data` and returns the deserialized object, or `nil` on
/// failure. Used by Chrome's CFURLAccess glue.
pub(crate) fn deserialize_plist_from_xml_data(
    env: &mut Environment,
    data: id,
    options: NSPropertyListMutabilityOptions,
) -> id {
    let slice = ns_data::to_rust_slice(env, data);
    let Ok(root) = property_list::read_xml(slice) else {
        return nil;
    };
    if root.as_array().is_none() && root.as_dictionary().is_none() {
        return nil;
    }
    deserialize_plist(env, &root, options)
}

pub(super) fn deserialize_plist(
    env: &mut Environment,
    value: &Value,
    mut_options: NSPropertyListMutabilityOptions,
) -> id {
    match value {
        Value::Array(array) => {
            let array = array
                .iter()
                .map(|value| deserialize_plist(env, value, mut_options))
                .collect();
            match mut_options {
                NSPropertyListImmutable => ns_array::from_vec(env, array),
                NSPropertyListMutableContainers | NSPropertyListMutableContainersAndLeaves => {
                    ns_array::mutable_from_vec(env, array)
                }
                _ => {
                    log!(
                        "Warning: deserialize_plist(array): unknown mutability option {}; treating as immutable.",
                        mut_options
                    );
                    ns_array::from_vec(env, array)
                }
            }
        }
        Value::Dictionary(dict) => {
            let pairs: Vec<_> = dict
                .iter()
                .map(|(key, value)| {
                    (
                        ns_string::from_rust_string(env, key.clone()),
                        deserialize_plist(env, value, mut_options),
                    )
                })
                .collect();
            // Unlike ns_array::from_vec and ns_string::from_rust_string,
            // this will retain the keys and values!
            let ns_dict = match mut_options {
                NSPropertyListImmutable => ns_dictionary::dict_from_keys_and_objects(env, &pairs),
                NSPropertyListMutableContainers | NSPropertyListMutableContainersAndLeaves => {
                    ns_dictionary::mutable_dict_from_keys_and_objects(env, &pairs)
                }
                _ => {
                    log!(
                        "Warning: deserialize_plist(dict): unknown mutability option {}; treating as immutable.",
                        mut_options
                    );
                    ns_dictionary::dict_from_keys_and_objects(env, &pairs)
                }
            };
            // ...so they need to be released.
            for (key, value) in pairs {
                release(env, key);
                release(env, value);
            }
            ns_dict
        }
        Value::Boolean(b) => {
            let number: id = msg_class![env; NSNumber alloc];
            let b: bool = *b;
            msg![env; number initWithBool:b]
        }
        Value::Data(d) => {
            let length: NSUInteger = d.len().try_into().unwrap();
            let alloc: MutVoidPtr = env.mem.alloc(length);
            env.mem
                .bytes_at_mut(alloc.cast(), length)
                .copy_from_slice(d);
            let ns_data = match mut_options {
                NSPropertyListImmutable | NSPropertyListMutableContainers => {
                    msg_class![env; NSData alloc]
                }
                NSPropertyListMutableContainersAndLeaves => msg_class![env; NSMutableData alloc],
                _ => {
                    log!(
                        "Warning: deserialize_plist(data): unknown mutability option {}; treating as immutable NSData.",
                        mut_options
                    );
                    msg_class![env; NSData alloc]
                }
            };
            msg![env; ns_data initWithBytesNoCopy:alloc length:length]
        }
        Value::Date(date_val) => {
            let time: SystemTime = (*date_val).into();
            let time_interval = match time.duration_since(apple_epoch()) {
                Ok(duration) => duration.as_secs_f64(),
                Err(error) => -error.duration().as_secs_f64(),
            };
            let date: id = msg_class![env; NSDate alloc];
            msg![env; date initWithTimeIntervalSinceReferenceDate:time_interval]
        }
        Value::Integer(int) => {
            let number: id = msg_class![env; NSNumber alloc];
            // TODO: is this the correct order of preference? does it matter?
            if let Some(int64) = int.as_signed() {
                let longlong: i64 = int64;
                msg![env; number initWithLongLong:longlong]
            } else if let Some(uint64) = int.as_unsigned() {
                let ulonglong: u64 = uint64;
                msg![env; number initWithUnsignedLongLong:ulonglong]
            } else {
                // plist crate docs say this is unreachable, but if it ever
                // happens, return a 0-valued NSNumber instead of panicking.
                log!("Warning: deserialize_plist: integer with no signed/unsigned repr; returning 0.");
                msg![env; number initWithLongLong:(0_i64)]
            }
        }
        Value::Real(real) => {
            let number: id = msg_class![env; NSNumber alloc];
            let double: f64 = *real;
            msg![env; number initWithDouble:double]
        }
        Value::String(s) => match mut_options {
            NSPropertyListImmutable | NSPropertyListMutableContainers => {
                ns_string::from_rust_string(env, s.clone())
            }
            NSPropertyListMutableContainersAndLeaves => {
                ns_string::mutable_from_rust_string(env, s.clone())
            }
            _ => {
                log!(
                    "Warning: deserialize_plist: unknown mutability option {}; \
                     treating as immutable.",
                    mut_options
                );
                ns_string::from_rust_string(env, s.clone())
            }
        },
        Value::Uid(_) => {
            // These are produced by NSKeyedUnarchiver. The plist-level
            // deserializer doesn't know how to resolve them on its own;
            // return nil so callers can detect and handle the case rather
            // than crashing the whole emulator.
            log!(
                "Warning: deserialize_plist: encountered NSKeyedArchiver UID outside \
                 of NSKeyedUnarchiver; returning nil."
            );
            nil
        }
        _ => {
            log!(
                "Warning: deserialize_plist: unknown plist value {:?}; returning nil.",
                value
            );
            nil
        }
    }
}

fn write_plist(
    env: &mut Environment,
    plist: id,
    format: NSPropertyListFormat,
) -> Result<id, &'static str> {
    if !matches!(
        format,
        NSPropertyListXMLFormat_v1_0 | NSPropertyListBinaryFormat_v1_0
    ) {
        return Err("Unsupported property list write format");
    }

    let value = serialize_plist(env, plist, format, &mut HashSet::new())?;
    let mut bytes = Vec::new();
    let result = if format == NSPropertyListXMLFormat_v1_0 {
        value.to_writer_xml(&mut bytes)
    } else {
        value.to_writer_binary(&mut bytes)
    };
    result.map_err(|_| "Could not encode property list")?;
    let length = bytes.len().try_into().map_err(|_| "Property list is too large")?;
    let buffer = env.mem.alloc(length);
    env.mem.bytes_at_mut(buffer.cast(), length).copy_from_slice(&bytes);
    Ok(msg_class![env; NSData dataWithBytesNoCopy:buffer length:length])
}

// Validation follows CFPropertyList's recursive container and type rules.
// https://github.com/apple-oss-distributions/CF/blob/main/CFPropertyList.c#L208-L248
fn serialize_plist(
    env: &mut Environment,
    plist: id,
    format: NSPropertyListFormat,
    ancestors: &mut HashSet<id>,
) -> Result<Value, &'static str> {
    if plist == nil {
        return Err("Property lists cannot contain nil");
    }
    let class: Class = msg![env; plist class];
    let is_kind_of = |env: &mut Environment, name: &str| {
        let superclass = env.objc.get_known_class(name, &mut env.mem);
        env.objc.class_is_subclass_of(class, superclass)
    };

    if is_kind_of(env, "NSDictionary") {
        if !ancestors.insert(plist) {
            return Err("Property lists cannot contain circular references");
        }
        let mut dictionary = plist::Dictionary::new();
        let keys: id = msg![env; plist keyEnumerator];
        loop {
            let key: id = msg![env; keys nextObject];
            if key == nil {
                break;
            }
            let string_class = env.objc.get_known_class("NSString", &mut env.mem);
            let key_class: Class = msg![env; key class];
            if !env.objc.class_is_subclass_of(key_class, string_class) {
                return Err("Property list dictionary keys must be strings");
            }
            let key_string = serialize_string(env, key)?;
            let value: id = msg![env; plist objectForKey:key];
            dictionary.insert(key_string, serialize_plist(env, value, format, ancestors)?);
        }
        ancestors.remove(&plist);
        return Ok(Value::Dictionary(dictionary));
    }
    if is_kind_of(env, "NSArray") {
        if !ancestors.insert(plist) {
            return Err("Property lists cannot contain circular references");
        }
        let count: NSUInteger = msg![env; plist count];
        let array = (0..count)
            .map(|index| {
                let value: id = msg![env; plist objectAtIndex:index];
                serialize_plist(env, value, format, ancestors)
            })
            .collect::<Result<_, _>>()?;
        ancestors.remove(&plist);
        return Ok(Value::Array(array));
    }
    if is_kind_of(env, "NSString") {
        return serialize_string(env, plist).map(Value::String);
    }
    if is_kind_of(env, "NSData") {
        let length: NSUInteger = msg![env; plist length];
        let bytes: ConstPtr<u8> = msg![env; plist bytes];
        let data = if length == 0 {
            Vec::new()
        } else if bytes.is_null() {
            return Err("Property list data has no bytes");
        } else {
            env.mem.bytes_at(bytes, length).to_vec()
        };
        return Ok(Value::Data(data));
    }
    if format == NSPropertyListOpenStepFormat {
        return Err("OpenStep property lists only support strings, data and containers");
    }
    if is_kind_of(env, "NSNumber") {
        return Ok(match env.objc.borrow::<NSNumberHostObject>(plist) {
            NSNumberHostObject::Bool(value) => Value::Boolean(*value),
            NSNumberHostObject::Int(value) => Value::from(*value),
            NSNumberHostObject::UnsignedInt(value) => Value::from(*value),
            NSNumberHostObject::Float(value) => Value::from(*value),
            NSNumberHostObject::Double(value) => Value::from(*value),
            NSNumberHostObject::LongLong(value) => Value::from(*value),
            NSNumberHostObject::Short(value) => Value::from(*value),
            NSNumberHostObject::Char(value) => Value::from(*value),
            NSNumberHostObject::UnsignedLongLong(value) => Value::from(*value),
            NSNumberHostObject::UnsignedShort(value) => Value::from(*value),
        });
    }
    if is_kind_of(env, "NSDate") {
        let interval: f64 = msg![env; plist timeIntervalSinceReferenceDate];
        let duration = Duration::try_from_secs_f64(interval.abs())
            .map_err(|_| "Property list date is out of range")?;
        let epoch = apple_epoch();
        let time = if interval < 0.0 {
            epoch.checked_sub(duration)
        } else {
            epoch.checked_add(duration)
        }.ok_or("Property list date is out of range")?;
        return Ok(Value::Date(time.into()));
    }
    Err("Unsupported property list object")
}

fn serialize_string(env: &mut Environment, string: id) -> Result<String, &'static str> {
    let length: NSUInteger = msg![env; string length];
    let characters: Vec<u16> = (0..length)
        .map(|index| msg![env; string characterAtIndex:index])
        .collect();
    String::from_utf16(&characters).map_err(|_| "Invalid UTF-16 in property list string")
}

/// CF-level entry point for `CFPropertyListCreateFromXMLData`.
///
/// Parses `xml_data` (an `NSData` holding XML plist bytes) and returns the
/// deserialized property list as an `id` (an NSArray/NSDictionary/etc.), or
/// `nil` when parsing fails. `options` uses the same numeric values as
/// `NSPropertyListMutabilityOptions` (0 = immutable, 1 = mutable containers,
/// 2 = mutable containers and leaves), per Apple's documentation.
pub(crate) fn cf_property_list_create_from_xml_data(
    env: &mut Environment,
    xml_data: id,
    options: NSPropertyListMutabilityOptions,
) -> id {
    if xml_data.is_null() {
        return nil;
    }
    let slice = ns_data::to_rust_slice(env, xml_data);
    match property_list::read_xml(slice) {
        Ok(root) => deserialize_plist(env, &root, options),
        Err(err) => {
            log_dbg!("CFPropertyListCreateFromXMLData: parse failed: {}", err);
            nil
        }
    }
}

pub(crate) fn copy_property_list(
    env: &mut Environment,
    plist: id,
    options: NSPropertyListMutabilityOptions,
) -> id {
    if !matches!(options, 0..=2) {
        return nil;
    }
    match serialize_plist(env, plist, NSPropertyListBinaryFormat_v1_0, &mut HashSet::new()) {
        Ok(value) => deserialize_plist(env, &value, options),
        Err(_) => nil,
    }
}
