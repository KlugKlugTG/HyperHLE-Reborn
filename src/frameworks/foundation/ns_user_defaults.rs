/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `NSUserDefaults`.
//!
//! References:
//! - Apple's [Preferences and Settings Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/UserDefaults/AboutPreferenceDomains/AboutPreferenceDomains.html).

use super::{ns_array, ns_string, NSInteger, NSUInteger};
use crate::frameworks::foundation::ns_string::to_rust_string;
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, Class, ClassExports, HostObject,
    NSZonePtr,
};
use crate::Environment;
use std::collections::{BTreeSet, HashMap};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    /// `NSUserDefaults*`
    standard_defaults: Option<id>,
    // Owned for the lifetime of this guest process, independent of any
    // NSUserDefaults instance and of when the plist is synchronized.
    persistent: HashMap<String, id>,
    /// Persistent domains with changes that aren't on disk yet, and when the
    /// oldest of them was made.
    dirty: BTreeSet<String>,
    dirty_since: Option<Instant>,
    global: id,
    registration: id,
}
impl State {
    fn get(env: &mut Environment) -> &mut State {
        &mut env.framework_state.foundation.ns_user_defaults
    }
}

#[derive(Default)]
struct NSUserDefaultsHostObject {
    domain_name: String,
    // Borrowed from State. Keep the same dictionary when replacing a domain.
    app_domain_dict: id,
    suites: Vec<id>,
    // Owned immutable snapshots. Only the registration domain is shared.
    volatile: HashMap<String, id>,
}
impl HostObject for NSUserDefaultsHostObject {}

fn volatile_domain(env: &mut Environment, defaults: id, name: &str) -> id {
    if name == "NSRegistrationDomain" {
        return State::get(env).registration;
    }
    env.objc
        .borrow::<NSUserDefaultsHostObject>(defaults)
        .volatile
        .get(name)
        .copied()
        .unwrap_or(nil)
}

// A domain snapshot excludes values from other search domains.
fn domain_snapshot(env: &mut Environment, dict: id) -> id {
    let count: NSUInteger = msg![env; dict count];
    if count == 0 {
        return nil;
    }
    let snapshot: id = msg![env; dict copy];
    autorelease(env, snapshot)
}

// Only read and write preference files inside the app sandbox.
fn valid_domain(name: &str) -> bool {
    !name.contains(['/', '\0'])
        && !matches!(name, "" | "." | ".." | "NSRegistrationDomain" | "NSArgumentDomain")
}

// CFPreferences caches a domain by application ID, so a write is visible
// through every defaults object for that ID before it reaches disk.
// https://github.com/apple-oss-distributions/CF/blob/main/CFApplicationPreferences.c
fn persistent_domain(env: &mut Environment, name: &str) -> id {
    if !valid_domain(name) {
        return nil;
    }
    if let Some(&dict) = State::get(env).persistent.get(name) {
        return dict;
    }
    let path = env.fs.home_directory().join("Library").join("Preferences")
        .join(format!("{name}.plist"));
    let path = ns_string::from_rust_string(env, path.as_str().to_owned());
    let saved: id = msg_class![env; NSDictionary dictionaryWithContentsOfFile:path];
    release(env, path);
    let dict: id = if saved == nil {
        msg_class![env; NSMutableDictionary new]
    } else {
        msg![env; saved mutableCopy]
    };
    State::get(env).persistent.insert(name.to_owned(), dict);
    dict
}

fn write_domain(env: &mut Environment, name: &str, dict: id) -> bool {
    if dict == nil || !valid_domain(name) {
        return false;
    }
    let directory = env.fs.home_directory().join("Library").join("Preferences");
    _ = env.fs.create_dir_all(directory.clone());
    let path = directory.join(format!("{name}.plist"));
    let path = ns_string::from_rust_string(env, path.as_str().to_owned());
    let saved = msg![env; dict writeToFile:path atomically:true];
    release(env, path);
    saved
}

/// How long a change can wait for the automatic write.
const AUTOMATIC_SYNC_DELAY: Duration = Duration::from_secs(10);

fn mark_dirty(env: &mut Environment, defaults: id) {
    let name = env.objc.borrow::<NSUserDefaultsHostObject>(defaults).domain_name.clone();
    let state = State::get(env);
    state.dirty.insert(name);
    state.dirty_since.get_or_insert_with(Instant::now);
}

fn mark_clean(env: &mut Environment, name: &str) {
    let state = State::get(env);
    state.dirty.remove(name);
    if state.dirty.is_empty() {
        state.dirty_since = None;
    }
}

/// Write every changed domain. Apps don't have to call `-synchronize`: iOS
/// writes changes by itself, also those made while the app terminates.
///
/// <https://developer.apple.com/documentation/foundation/userdefaults/synchronize()>
pub(crate) fn synchronize_all(env: &mut Environment) {
    let state = State::get(env);
    state.dirty_since = None;
    for name in std::mem::take(&mut state.dirty) {
        let dict = persistent_domain(env, &name);
        if !write_domain(env, &name, dict) {
            log!("Warning: could not save the user defaults of {name:?}");
        }
    }
}

#[cfg(test)]
pub(crate) fn has_unsaved_changes(env: &mut Environment) -> bool {
    !State::get(env).dirty.is_empty()
}

/// The periodic write that `-synchronize` is documented to supplement. Called
/// from the main run loop.
pub(crate) fn synchronize_periodically(env: &mut Environment) {
    let since = State::get(env).dirty_since;
    if since.is_some_and(|since| since.elapsed() >= AUTOMATIC_SYNC_DELAY) {
        synchronize_all(env);
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSUserDefaults: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::<NSUserDefaultsHostObject>::default();
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (())resetStandardUserDefaults {
    if let Some(previous) = State::get(env).standard_defaults.take() {
        release(env, previous);
    }
}

// MARK: - NSUserDefaults init variants

+ (id)standardUserDefaults {
    if let Some(existing) = State::get(env).standard_defaults {
        existing
    } else {
        let defaults: id = msg![env; this alloc];
        let defaults: id = msg![env; defaults init];
        State::get(env).standard_defaults = Some(defaults);
        defaults
    }
}

- (id)init {
    msg![env; this initWithSuiteName:nil]
}

// https://developer.apple.com/documentation/foundation/userdefaults/init(suitename:)
- (id)initWithSuiteName:(id)suite_name {
    let name = if suite_name == nil {
        env.bundle.bundle_identifier().to_owned()
    } else {
        to_rust_string(env, suite_name).into_owned()
    };
    let domain = persistent_domain(env, &name);
    if domain == nil {
        release(env, this);
        return nil;
    }
    if State::get(env).global == nil {
        let languages: id = msg_class![env; NSLocale preferredLanguages];
        let key = ns_string::get_static_str(env, "AppleLanguages");
        let global: id = msg_class![env; NSMutableDictionary new];
        () = msg![env; global setObject:languages forKey:key];
        let registration: id = msg_class![env; NSMutableDictionary new];
        State::get(env).global = global;
        State::get(env).registration = registration;
    }
    let host = env.objc.borrow_mut::<NSUserDefaultsHostObject>(this);
    host.domain_name = name;
    host.app_domain_dict = domain;
    this
}

- (())dealloc {
    let host = env.objc.borrow_mut::<NSUserDefaultsHostObject>(this);
    for dict in std::mem::take(&mut host.volatile).into_values() {
        release(env, dict);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)persistentDomainForName:(id)domain_name {
    let name = to_rust_string(env, domain_name);
    let dict = persistent_domain(env, &name);
    domain_snapshot(env, dict)
}

- (id)dictionaryRepresentation { // NSDictionary *
    let dict = msg_class![env; NSMutableDictionary new];
    let registration_domain_dict = State::get(env).registration;
    if registration_domain_dict != nil {
        () = msg![env; dict addEntriesFromDictionary:registration_domain_dict];
    }
    let global_domain_dict = State::get(env).global;
    () = msg![env; dict addEntriesFromDictionary:global_domain_dict];
    let host = env.objc.borrow::<NSUserDefaultsHostObject>(this);
    let app_domain_dict = host.app_domain_dict;
    for suite in host.suites.clone().into_iter().rev() {
        () = msg![env; dict addEntriesFromDictionary:suite];
    }
    () = msg![env; dict addEntriesFromDictionary:app_domain_dict];
    let arguments = volatile_domain(env, this, "NSArgumentDomain");
    if arguments != nil {
        () = msg![env; dict addEntriesFromDictionary:arguments];
    }
    autorelease(env, dict)
}

- (id)valueForKey:(id)key { // NSString*
    msg![env; this objectForKey:key]
}

- (())setValue:(id)val forKey:(id)key { // NSString*
    let dict = env.objc.borrow::<NSUserDefaultsHostObject>(this).app_domain_dict;
    () = msg![env; dict setValue:val forKey:key];
    mark_dirty(env, this);
}

// MARK: - Additional typed getters

- (id)dictionaryForKey:(id)key {
    let val: id = msg![env; this objectForKey:key];
    if val == nil { return nil; }
    let val_class: Class = msg![env; val class];
    let ns_dict_class = env.objc.get_known_class("NSDictionary", &mut env.mem);
    if env.objc.class_is_subclass_of(val_class, ns_dict_class) {
        return val;
    }
    nil
}

- (id)stringArrayForKey:(id)key {
    let val: id = msg![env; this arrayForKey:key];
    if val == nil { return nil; }
    let count: u32 = msg![env; val count];
    let ns_string_class = env.objc.get_known_class("NSString", &mut env.mem);
    for i in 0..count {
        let obj: id = msg![env; val objectAtIndex:i];
        let cls: Class = msg![env; obj class];
        if !env.objc.class_is_subclass_of(cls, ns_string_class) {
            return nil;
        }
    }
    val
}

- (id)URLForKey:(id)key {
    let val: id = msg![env; this objectForKey:key];
    if val == nil { return nil; }
    let val_class: Class = msg![env; val class];
    let nsurl_class = env.objc.get_known_class("NSURL", &mut env.mem);
    if env.objc.class_is_subclass_of(val_class, nsurl_class) {
        return val;
    }
    let ns_string_class = env.objc.get_known_class("NSString", &mut env.mem);
    if env.objc.class_is_subclass_of(val_class, ns_string_class) {
        return msg_class![env; NSURL fileURLWithPath:val];
    }
    nil
}

// MARK: - Additional typed setters

- (())setURL:(id)url forKey:(id)key { // NSURL*, NSString*
    if url == nil {
        () = msg![env; this removeObjectForKey:key];
        return;
    }
    let is_file: bool = msg![env; url isFileURL];
    let stored: id = if is_file {
        msg![env; url path]
    } else {
        msg![env; url absoluteString]
    };
    () = msg![env; this setObject:stored forKey:key];
}

- (())setData:(id)data forKey:(id)key { // NSData*, NSString*
    () = msg![env; this setObject:data forKey:key];
}

// MARK: - Removing / checking

- (bool)objectIsForcedForKey:(id)_key {
    false
}

- (bool)objectIsForcedForKey:(id)_key inDomain:(id)_domain {
    false
}

// MARK: - Domain management

- (())setPersistentDomain:(id)domain forName:(id)domain_name { // NSDictionary*, NSString*
    let name = to_rust_string(env, domain_name);
    let dict = persistent_domain(env, &name);
    if dict != nil {
        () = msg![env; dict setDictionary:domain];
        write_domain(env, &name, dict);
        mark_clean(env, &name);
    }
}

- (())removePersistentDomainForName:(id)domain_name {
    let name = to_rust_string(env, domain_name);
    let dict = persistent_domain(env, &name);
    if dict != nil {
        () = msg![env; dict removeAllObjects];
        let path = env.fs.home_directory().join("Library").join("Preferences")
            .join(format!("{name}.plist"));
        _ = env.fs.remove(path);
        mark_clean(env, &name);
    }
}

// https://developer.apple.com/documentation/foundation/userdefaults/setvolatiledomain(_:forname:)
- (())setVolatileDomain:(id)domain forName:(id)domain_name {
    let name = to_rust_string(env, domain_name).into_owned();
    if name == "NSRegistrationDomain" {
        let registration = State::get(env).registration;
        () = msg![env; registration setDictionary:domain];
        return;
    }
    let copy: id = msg![env; domain copy];
    let host = env.objc.borrow_mut::<NSUserDefaultsHostObject>(this);
    if let Some(previous) = host.volatile.insert(name, copy) {
        release(env, previous);
    }
}

// https://developer.apple.com/documentation/foundation/userdefaults/volatiledomain(forname:)
- (id)volatileDomainForName:(id)domain_name {
    let name = to_rust_string(env, domain_name);
    let dict = volatile_domain(env, this, &name);
    domain_snapshot(env, dict)
}

- (())removeVolatileDomainForName:(id)domain_name {
    let name = to_rust_string(env, domain_name);
    if name == "NSRegistrationDomain" {
        let registration = State::get(env).registration;
        () = msg![env; registration removeAllObjects];
        return;
    }
    let host = env.objc.borrow_mut::<NSUserDefaultsHostObject>(this);
    if let Some(previous) = host.volatile.remove(name.as_ref()) {
        release(env, previous);
    }
}

- (id)persistentDomainNames {
    let name = ns_string::from_rust_string(
        env,
        env.bundle.bundle_identifier().to_string(),
    );
    let arr: id = msg_class![env; NSArray arrayWithObject:name];
    release(env, name);
    arr
}

- (id)volatileDomainNames {
    let host = env.objc.borrow::<NSUserDefaultsHostObject>(this);
    let mut names: Vec<_> = host.volatile.keys().cloned().collect();
    let registration = State::get(env).registration;
    let count: NSUInteger = msg![env; registration count];
    if count != 0 { names.push("NSRegistrationDomain".to_owned()); }
    let names = names.into_iter().map(|name| ns_string::from_rust_string(env, name)).collect();
    let array = ns_array::from_vec(env, names);
    autorelease(env, array)
}

// MARK: - Notifications

// Suites follow the receiver's domain in the order they were added.
// Writes still target the domain selected at initialization.
// https://developer.apple.com/documentation/foundation/userdefaults/addsuite(named:)
- (())addSuiteNamed:(id)suite_name {
    let name = to_rust_string(env, suite_name);
    let suite = persistent_domain(env, &name);
    let host = env.objc.borrow_mut::<NSUserDefaultsHostObject>(this);
    if suite != nil && suite != host.app_domain_dict && !host.suites.contains(&suite) {
        host.suites.push(suite);
    }
}

- (())removeSuiteNamed:(id)suite_name {
    let name = to_rust_string(env, suite_name);
    if let Some(&suite) = State::get(env).persistent.get(name.as_ref()) {
        let host = env.objc.borrow_mut::<NSUserDefaultsHostObject>(this);
        host.suites.retain(|&value| value != suite);
    }
}

// MARK: - stringForKey improved

- (id)stringForKey:(id)key {
    log_dbg!("NSUserDefaults stringForKey:{}", to_rust_string(env, key));
    let val: id = msg![env; this objectForKey:key];
    if val == nil { return nil; }
    let val_class: Class = msg![env; val class];
    let ns_string_class = env.objc.get_known_class("NSString", &mut env.mem);
    if env.objc.class_is_subclass_of(val_class, ns_string_class) {
        return val;
    }
    let ns_number_class = env.objc.get_known_class("NSNumber", &mut env.mem);
    if env.objc.class_is_subclass_of(val_class, ns_number_class) {
        return msg![env; val stringValue];
    }
    nil
}

// MARK: - Description

- (id)description {
    let dict: id = msg![env; this dictionaryRepresentation];
    let desc: id = msg![env; dict description];
    desc
}

- (id)objectForKey:(id)key { // NSString*
    let arguments = volatile_domain(env, this, "NSArgumentDomain");
    if arguments != nil {
        let value: id = msg![env; arguments objectForKey:key];
        if value != nil { return value; }
    }
    let app_domain_dict = env.objc.borrow::<NSUserDefaultsHostObject>(this).app_domain_dict;
    let res: id = msg![env; app_domain_dict objectForKey:key];
    if res != nil {
        return res;
    }
    let suites = env.objc.borrow::<NSUserDefaultsHostObject>(this).suites.clone();
    for suite in suites {
        let value: id = msg![env; suite objectForKey:key];
        if value != nil { return value; }
    }
    let global_domain_dict = State::get(env).global;
    let res = msg![env; global_domain_dict objectForKey:key];
    if res != nil {
        return res;
    }
    let registration_domain_dict = State::get(env).registration;
    msg![env; registration_domain_dict objectForKey:key]
}

- (())registerDefaults:(id)registration_dictionary {
    let dict = State::get(env).registration;
    () = msg![env; dict addEntriesFromDictionary:registration_dictionary];
}

- (())setObject:(id)object forKey:(id)key { // NSString*
    let dict = env.objc.borrow::<NSUserDefaultsHostObject>(this).app_domain_dict;
    if object == nil {
        () = msg![env; dict removeObjectForKey:key];
    } else {
        () = msg![env; dict setObject:object forKey:key];
    }
    mark_dirty(env, this);
}

- (())removeObjectForKey:(id)key {
    let dict = env.objc.borrow::<NSUserDefaultsHostObject>(this).app_domain_dict;
    () = msg![env; dict removeObjectForKey:key];
    mark_dirty(env, this);
}

- (id)dataForKey:(id)key {
    let val: id = msg![env; this objectForKey:key];
    if val == nil {
        return nil;
    }
    let data_class: Class = msg_class![env; NSData class];
    if msg![env; val isKindOfClass:data_class] { val } else { nil }
}

- (bool)boolForKey:(id)key { // NSString *
    let val: id = msg![env; this objectForKey:key];
    if val == nil {
        return false;
    }
    let ns_number_class: Class = msg_class![env; NSNumber class];
    let ns_string_class: Class = msg_class![env; NSString class];
    let is_number: bool = msg![env; val isKindOfClass:ns_number_class];
    let is_string: bool = msg![env; val isKindOfClass:ns_string_class];
    if is_number || is_string {
        msg![env; val boolValue]
    } else {
        false
    }
}

- (())setBool:(bool)value forKey:(id)key { // NSString *
    let num: id = msg_class![env; NSNumber numberWithBool:value];
    () = msg![env; this setObject:num forKey:key];
}

- (NSInteger)integerForKey:(id)key {
    // Per Apple docs: returns the integer value associated with the
    // specified key, or 0 if the key was not found or the value is not
    // an NSNumber/NSString convertible to an integer. We must avoid
    // sending integerValue to incompatible types (e.g. NSArray).
    let val: id = msg![env; this objectForKey:key];
    if val == nil {
        return 0;
    }
    let ns_number_class: Class = msg_class![env; NSNumber class];
    let ns_string_class: Class = msg_class![env; NSString class];
    let is_number: bool = msg![env; val isKindOfClass:ns_number_class];
    let is_string: bool = msg![env; val isKindOfClass:ns_string_class];
    if is_number || is_string {
        msg![env; val integerValue]
    } else {
        0
    }
}

- (())setInteger:(NSInteger)value forKey:(id)key {
    let num: id = msg_class![env; NSNumber numberWithInteger:value];
    () = msg![env; this setObject:num forKey:key];
}

- (f32)floatForKey:(id)key {
    let val: id = msg![env; this objectForKey:key];
    if val == nil {
        return 0.0;
    }
    let ns_number_class: Class = msg_class![env; NSNumber class];
    let ns_string_class: Class = msg_class![env; NSString class];
    let is_number: bool = msg![env; val isKindOfClass:ns_number_class];
    let is_string: bool = msg![env; val isKindOfClass:ns_string_class];
    if is_number || is_string {
        msg![env; val floatValue]
    } else {
        0.0
    }
}

- (())setFloat:(f32)value forKey:(id)key {
    let num: id = msg_class![env; NSNumber numberWithFloat:value];
    () = msg![env; this setObject:num forKey:key];
}

- (f64)doubleForKey:(id)key {
    let val: id = msg![env; this objectForKey:key];
    if val == nil {
        return 0.0;
    }
    let ns_number_class: Class = msg_class![env; NSNumber class];
    let ns_string_class: Class = msg_class![env; NSString class];
    let is_number: bool = msg![env; val isKindOfClass:ns_number_class];
    let is_string: bool = msg![env; val isKindOfClass:ns_string_class];
    if is_number || is_string {
        msg![env; val doubleValue]
    } else {
        0.0
    }
}

- (())setDouble:(f64)value forKey:(id)key {
    let num: id = msg_class![env; NSNumber numberWithDouble:value];
    () = msg![env; this setObject:num forKey:key];
}

- (id)arrayForKey:(id)key {
    log_dbg!("NSUserDefaults arrayForKey:{}", to_rust_string(env, key));
    let val: id = msg![env; this objectForKey:key];
    if val == nil {
        return nil;
    }
    let val_class: Class = msg![env; val class];
    let ns_array_class = env.objc.get_known_class("NSArray", &mut env.mem);
    if env.objc.class_is_subclass_of(val_class, ns_array_class) {
        return val;
    }
    nil
}

- (bool)synchronize {
    let host = env.objc.borrow::<NSUserDefaultsHostObject>(this);
    let name = host.domain_name.clone();
    let dict = host.app_domain_dict;
    mark_clean(env, &name);
    write_domain(env, &name, dict)
}

@end

};
