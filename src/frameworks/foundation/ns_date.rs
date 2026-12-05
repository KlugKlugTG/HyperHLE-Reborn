/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//!
//! `NSDate`.

use super::ns_string::{from_rust_ordering, from_rust_string, get_static_str};
use super::{NSComparisonResult, NSTimeInterval};
use crate::frameworks::core_foundation::time::{
    apple_epoch, CFAbsoluteTimeGetGregorianDate, SECS_FROM_UNIX_TO_APPLE_EPOCHS,
};
use crate::frameworks::foundation::ns_keyed_unarchiver::decode_current_date;
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};
use std::ops::{Add, Sub};
use std::time::SystemTime;

#[derive(Default, Clone)]
pub(super) struct NSDateHostObject {
    pub(super) time_interval: NSTimeInterval,
}
impl HostObject for NSDateHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation NSDate: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<NSDateHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

// MARK: - Getting Current Date and Time

+ (NSTimeInterval)timeIntervalSinceReferenceDate {
    env.guest_clock.system_time()
        .duration_since(apple_epoch())
        .unwrap()
        .as_secs_f64()
}

+ (id)date {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new init];
    log_dbg!("[NSDate date] => {:?} ({:?}s)", new, env.objc.borrow::<NSDateHostObject>(new).time_interval);
    autorelease(env, new)
}

// MARK: - Creating Dates with Distant Past and Future

+ (id)distantFuture {
    // As of 2024, this approximately corresponds to 20 years into the future.
    // While `distantFuture` docs are talking in terms of centuries,
    // this should be OK to use for our purposes.
    let time_interval = env.guest_clock.system_time()
        .duration_since(apple_epoch())
        .unwrap()
        .as_secs_f64() * 2.0;
    let host_object = Box::new(NSDateHostObject {
        time_interval
    });
    let new = env.objc.alloc_object(this, host_object, &mut env.mem);

    log_dbg!("[(NSDate*){:?} distantFuture]: date {:?} (time_interval: {})", this, new, time_interval);
    autorelease(env, new)
}

+ (id)distantPast {
    // This corresponds to the Unix epoch from Apple's reference date.
    // While `distantPast` docs are talking in terms of centuries,
    // for our purposes it is OK to use the Unix epoch as a distant past.
    let time_interval = -(SECS_FROM_UNIX_TO_APPLE_EPOCHS as f64);
    let host_object = Box::new(NSDateHostObject {
        time_interval
    });
    let new = env.objc.alloc_object(this, host_object, &mut env.mem);

    log_dbg!("[(NSDate*){:?} distantPast]: date {:?} (time_interval: {})", this, new, time_interval);
    autorelease(env, new)
}

// MARK: - Creating Dates Relative to Other Dates

+ (id)dateWithTimeIntervalSinceNow:(NSTimeInterval)secs {
    let now: id = msg_class![env; NSDate date];
    msg![env; now addTimeInterval:secs]
}

+ (id)dateWithTimeIntervalSince1970:(NSTimeInterval)secs {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithTimeIntervalSince1970:secs];
    autorelease(env, new)
}

+ (id)dateWithTimeInterval:(NSTimeInterval)secs
                 sinceDate:(id)date { // NSDate *
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithTimeInterval:secs sinceDate:date];
    autorelease(env, new)
}

+ (id)dateWithTimeIntervalSinceReferenceDate:(NSTimeInterval)secs {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithTimeIntervalSinceReferenceDate:secs];
    autorelease(env, new)
}

// MARK: - Initializers

- (id)init {
    // "Date objects are immutable, representing an invariant time interval
    // relative to an absolute reference date (00:00:00 UTC on 1 January 2001)."
    let time_interval = env.guest_clock.system_time()
        .duration_since(apple_epoch())
        .unwrap()
        .as_secs_f64();
    env.objc.borrow_mut::<NSDateHostObject>(this).time_interval = time_interval;
    this
}

- (id)initWithTimeInterval:(NSTimeInterval)secs
                 sinceDate:(id)date { // NSDate *
    if date.is_null() {
        // If nil date provided, use reference date
        env.objc.borrow_mut::<NSDateHostObject>(this).time_interval = secs;
    } else {
        let time_interval = env.objc.borrow::<NSDateHostObject>(date).time_interval + secs;
        env.objc.borrow_mut::<NSDateHostObject>(this).time_interval = time_interval;
    }
    this
}

- (id)initWithTimeIntervalSinceNow:(NSTimeInterval)secs {
    let time_interval = env.guest_clock.system_time()
        .duration_since(apple_epoch())
        .unwrap()
        .as_secs_f64();
    env.objc.borrow_mut::<NSDateHostObject>(this).time_interval = time_interval + secs;
    this
}

- (id)initWithTimeIntervalSinceReferenceDate:(NSTimeInterval)secs {
    env.objc.borrow_mut::<NSDateHostObject>(this).time_interval = secs;
    this
}

- (id)initWithTimeIntervalSince1970:(NSTimeInterval)secs {
    let time_interval = -(SECS_FROM_UNIX_TO_APPLE_EPOCHS as f64) + secs;
    env.objc.borrow_mut::<NSDateHostObject>(this).time_interval = time_interval;
    this
}

// NSCoding implementation
- (id)initWithCoder:(id)coder {
    release(env, this);
    // Note: Assuming NSKeyedUnarchiver as coder here
    decode_current_date(env, coder)
}

// Per Apple's NSDate, encoding stores the time as a double under the key
// "NS.time" (the value of `timeIntervalSinceReferenceDate`). This mirrors the
// decode path in `decode_current_date` (which reads "NS.time"), keeping
// archive/unarchive round-trips consistent.
- (())encodeWithCoder:(id)coder {
    let time_interval = env.objc.borrow::<NSDateHostObject>(this).time_interval;
    let key = get_static_str(env, "NS.time");
    () = msg![env; coder encodeDouble:time_interval forKey:key];
}

// MARK: - Getting Time Intervals

- (NSTimeInterval)timeIntervalSinceDate:(id)anotherDate {
    if anotherDate.is_null() {
        // If nil, return interval since reference date
        return env.objc.borrow::<NSDateHostObject>(this).time_interval;
    }

    let host_object = env.objc.borrow::<NSDateHostObject>(this);
    let another_date_host_object = env.objc.borrow::<NSDateHostObject>(anotherDate);
    let result = host_object.time_interval - another_date_host_object.time_interval;
    log_dbg!("[(NSDate*){:?} ({:?}s) timeIntervalSinceDate:{:?} ({:?}s)] => {}", this, host_object.time_interval, anotherDate, another_date_host_object.time_interval, result);
    result
}

- (NSTimeInterval)timeIntervalSinceReferenceDate {
    env.objc.borrow::<NSDateHostObject>(this).time_interval
}

- (NSTimeInterval)timeIntervalSinceNow {
    let host_object = env.objc.borrow::<NSDateHostObject>(this);
    let time_interval = env.guest_clock.system_time()
        .duration_since(apple_epoch())
        .unwrap()
        .as_secs_f64();
    host_object.time_interval - time_interval
}

- (NSTimeInterval)timeIntervalSince1970 {
    let time_interval = env.objc.borrow::<NSDateHostObject>(this).time_interval;
    // Real Foundation tolerates ±inf/NaN/extremely large interval values
    // produced by buggy apps without aborting the process. Use the safe
    // helper instead of `Duration::from_secs_f64`, which panics on any
    // negative/NaN/infinite/over-u64 input. See
    // `frameworks::foundation::ns_time_interval_to_duration` for the
    // discussion of which guests triggered this.
    let new_time = if time_interval >= 0.0 {
        apple_epoch().add(super::ns_time_interval_to_duration_or_zero(time_interval))
    } else {
        apple_epoch().sub(super::ns_time_interval_to_duration_or_zero(-time_interval))
    };
    new_time
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

// MARK: - Adding Time Intervals

- (id)addTimeInterval:(NSTimeInterval)seconds {
    let interval = env.objc.borrow::<NSDateHostObject>(this).time_interval + seconds;
    let date = msg_class![env; NSDate date];
    env.objc.borrow_mut::<NSDateHostObject>(date).time_interval = interval;
    date
}

- (id)dateByAddingTimeInterval:(NSTimeInterval)seconds {
    msg![env; this addTimeInterval:seconds]
}

// MARK: - Comparing Dates

- (NSComparisonResult)compare:(id)anotherDate { // NSDate *
    if anotherDate.is_null() {
        return 1;
        // NSOrderedDescending - this is later than nil
    }

    let host_object = env.objc.borrow::<NSDateHostObject>(this);
    let another_date_host_object = env.objc.borrow::<NSDateHostObject>(anotherDate);
    from_rust_ordering(host_object.time_interval.total_cmp(&another_date_host_object.time_interval))
}

- (bool)isEqualToDate:(id)anotherDate { // NSDate *
    if anotherDate.is_null() {
        return false;
    }

    if this == anotherDate {
        return true;
    }

    let host_object = env.objc.borrow::<NSDateHostObject>(this);
    let another_date_host_object = env.objc.borrow::<NSDateHostObject>(anotherDate);
    host_object.time_interval == another_date_host_object.time_interval
}

- (id)earlierDate:(id)anotherDate { // NSDate *
    if anotherDate.is_null() {
        return this;
    }

    let comparison: NSComparisonResult = msg![env; this compare:anotherDate];
    if comparison <= 0 {
        this
    } else {
        anotherDate
    }
}

- (id)laterDate:(id)anotherDate { // NSDate *
    if anotherDate.is_null() {
        return this;
    }

    let comparison: NSComparisonResult = msg![env; this compare:anotherDate];
    if comparison >= 0 {
        this
    } else {
        anotherDate
    }
}

// MARK: - Describing Dates

- (id)description {
    let time_interval = env.objc.borrow::<NSDateHostObject>(this).time_interval;
    let greg_date = CFAbsoluteTimeGetGregorianDate(env, time_interval, nil);
    // Format similar to NSDate description: "YYYY-MM-DD HH:MM:SS +0000"
    let year = greg_date.year;
    let month = greg_date.month;
    let day = greg_date.day;
    let hours = greg_date.hours;
    let minutes = greg_date.minutes;
    let seconds = greg_date.seconds;
    let secs_int = seconds as i32;
    // TODO: Use actual timezone instead of +0000
    let desc = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} +0000",
        year, month, day, hours, minutes, secs_int
    );
    let desc_string = from_rust_string(env, desc);
    autorelease(env, desc_string)
}

- (id)descriptionWithLocale:(id)locale { // NSLocale *
    // For now, ignore locale and use standard description
    let _locale = locale;
    // Suppress unused warning
    msg![env; this description]
}

// MARK: - NSCopying

- (id)copyWithZone:(NSZonePtr)_zone {
    // NSDate is immutable, so we can just retain
    retain(env, this)
}

// MARK: - NSObject overrides

- (bool)isEqual:(id)other {
    if other.is_null() {
        return false;
    }

    if this == other {
        return true;
    }

    // Check if other is an NSDate. Выносим вызов msg_class! в отдельную
    // переменную,
    // чтобы избежать ошибки парсинга макроса msg!.
    let nsdate_class: id = msg_class![env; NSDate class];
    let is_kind_of_class: bool = msg![env; other isKindOfClass:nsdate_class];

    if !is_kind_of_class {
        return false;
    }

    msg![env; this isEqualToDate:other]
}

- (u32)hash {
    // Simple hash based on time interval
    let time_interval = env.objc.borrow::<NSDateHostObject>(this).time_interval;
    let bits = time_interval.to_bits();
    (bits ^ (bits >> 32)) as u32
}

@end

};
