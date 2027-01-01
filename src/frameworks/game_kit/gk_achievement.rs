/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `GKAchievement` and `GKAchievementDescription`.
//!
//! What games report is stored by [crate::achievements].
//!
//! References:
//! - <https://developer.apple.com/documentation/gamekit/gkachievement>
//! - <https://developer.apple.com/documentation/gamekit/gkachievementdescription>
//! - The headers of iOS 6.1: <https://github.com/MP0w/iOS-Headers>

use super::callbacks::{self, call_later};
use crate::achievements::{self, Achievement, Provider};
use crate::frameworks::foundation::{ns_array, ns_string, NSInteger, NSUInteger};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release,
    retain, ClassExports, HostObject, NSZonePtr,
};
use crate::Environment;

#[derive(Default)]
struct GKAchievementHostObject {
    /// `NSString*`
    identifier: id,
    percent_complete: f64,
    shows_completion_banner: bool,
    hidden: bool,
    /// `NSDate*`
    last_reported_date: id,
}
impl HostObject for GKAchievementHostObject {}

#[derive(Default)]
struct GKAchievementDescriptionHostObject {
    /// `NSString*`
    identifier: id,
    /// `NSString*`
    title: id,
    /// `NSString*`
    achieved_description: id,
    /// `NSString*`
    unachieved_description: id,
    maximum_points: NSInteger,
    hidden: bool,
    /// `UIImage*`
    image: id,
}
impl HostObject for GKAchievementDescriptionHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation GKAchievement: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKAchievementHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())loadAchievementsWithCompletionHandler:(id)handler { // NSArray*, NSError*
    let error = callbacks::authentication_error(env);
    let achievements = if error == nil {
        let started = stored(|achievement| achievement.updated_at.is_some());
        let objects = started.iter().map(|achievement| make(env, achievement)).collect();
        let array = ns_array::from_vec(env, objects);
        autorelease(env, array)
    } else {
        nil
    };
    call_later(env, handler, [achievements, error, nil]);
}

+ (())resetAchievementsWithCompletionHandler:(id)handler { // NSError*
    let error = callbacks::authentication_error(env);
    if error == nil {
        achievements::reset(Provider::GameCenter);
    }
    call_later(env, handler, [error, nil, nil]);
}

+ (())reportAchievements:(id)list // NSArray<GKAchievement*>*
   withCompletionHandler:(id)handler { // NSError*
    let count: NSUInteger = msg![env; list count];
    for index in 0..count {
        let achievement: id = msg![env; list objectAtIndex:index];
        report(env, achievement);
    }
    let error = callbacks::authentication_error(env);
    call_later(env, handler, [error, nil, nil]);
}

- (id)init {
    let date: id = msg_class![env; NSDate date];
    retain(env, date);
    let host = env.objc.borrow_mut::<GKAchievementHostObject>(this);
    let old = std::mem::replace(&mut host.last_reported_date, date);
    release(env, old);
    this
}

- (id)initWithIdentifier:(id)identifier { // NSString*
    let this: id = msg![env; this init];
    () = msg![env; this setIdentifier:identifier];
    this
}

- (id)initWithIdentifier:(id)identifier // NSString*
                  player:(id)_player { // GKPlayer*
    msg![env; this initWithIdentifier:identifier]
}

- (id)initWithIdentifier:(id)identifier // NSString*
             forPlayer:(id)_player_id { // NSString*
    msg![env; this initWithIdentifier:identifier]
}

- (())dealloc {
    let host = env.objc.borrow::<GKAchievementHostObject>(this);
    let (identifier, date) = (host.identifier, host.last_reported_date);
    release(env, identifier);
    release(env, date);
    env.objc.dealloc_object(this, &mut env.mem)
}

// NSCopying
- (id)copyWithZone:(NSZonePtr)_zone {
    let &GKAchievementHostObject {
        identifier, percent_complete, shows_completion_banner, hidden, last_reported_date,
    } = env.objc.borrow(this);
    let class: id = msg![env; this class];
    let new: id = msg![env; class alloc];
    let identifier: id = msg![env; identifier copy];
    retain(env, last_reported_date);
    *env.objc.borrow_mut(new) = GKAchievementHostObject {
        identifier, percent_complete, shows_completion_banner, hidden, last_reported_date,
    };
    new
}

// NSCoding. Games archive achievements that they couldn't report.
- (id)initWithCoder:(id)coder {
    let this: id = msg![env; this init];
    let key = ns_string::get_static_str(env, "identifier");
    let identifier: id = msg![env; coder decodeObjectForKey:key];
    () = msg![env; this setIdentifier:identifier];
    let key = ns_string::get_static_str(env, "percentComplete");
    let percent: f64 = msg![env; coder decodeDoubleForKey:key];
    () = msg![env; this setPercentComplete:percent];
    let key = ns_string::get_static_str(env, "showsCompletionBanner");
    let shows: bool = msg![env; coder decodeBoolForKey:key];
    () = msg![env; this setShowsCompletionBanner:shows];
    this
}

- (())encodeWithCoder:(id)coder {
    let &GKAchievementHostObject {
        identifier, percent_complete, shows_completion_banner, ..
    } = env.objc.borrow(this);
    let key = ns_string::get_static_str(env, "identifier");
    () = msg![env; coder encodeObject:identifier forKey:key];
    let key = ns_string::get_static_str(env, "percentComplete");
    () = msg![env; coder encodeDouble:percent_complete forKey:key];
    let key = ns_string::get_static_str(env, "showsCompletionBanner");
    () = msg![env; coder encodeBool:shows_completion_banner forKey:key];
}

- (id)identifier {
    env.objc.borrow::<GKAchievementHostObject>(this).identifier
}
- (())setIdentifier:(id)identifier { // NSString*
    let new: id = msg![env; identifier copy];
    let host = env.objc.borrow_mut::<GKAchievementHostObject>(this);
    let old = std::mem::replace(&mut host.identifier, new);
    release(env, old);
}

- (f64)percentComplete {
    env.objc.borrow::<GKAchievementHostObject>(this).percent_complete
}
- (())setPercentComplete:(f64)value {
    env.objc.borrow_mut::<GKAchievementHostObject>(this).percent_complete = value;
}

- (bool)showsCompletionBanner {
    env.objc.borrow::<GKAchievementHostObject>(this).shows_completion_banner
}
- (())setShowsCompletionBanner:(bool)value {
    env.objc.borrow_mut::<GKAchievementHostObject>(this).shows_completion_banner = value;
}

- (bool)isCompleted {
    env.objc.borrow::<GKAchievementHostObject>(this).percent_complete >= 100.0
}
- (bool)isHidden {
    env.objc.borrow::<GKAchievementHostObject>(this).hidden
}
- (id)lastReportedDate {
    env.objc.borrow::<GKAchievementHostObject>(this).last_reported_date
}
- (id)playerID {
    let player: id = msg_class![env; GKLocalPlayer localPlayer];
    msg![env; player playerID]
}

- (())reportAchievementWithCompletionHandler:(id)handler { // NSError*
    report(env, this);
    let error = callbacks::authentication_error(env);
    call_later(env, handler, [error, nil, nil]);
}

- (id)description {
    let &GKAchievementHostObject { identifier, percent_complete, .. } = env.objc.borrow(this);
    let identifier = if identifier == nil {
        "(null)".to_string()
    } else {
        ns_string::to_rust_string(env, identifier).into_owned()
    };
    let description =
        format!("<GKAchievement: id={identifier} percentComplete={percent_complete}>");
    let description = ns_string::from_rust_string(env, description);
    autorelease(env, description)
}

@end

@implementation GKAchievementDescription: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKAchievementDescriptionHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())loadAchievementDescriptionsWithCompletionHandler:(id)handler { // NSArray*, NSError*
    let error = callbacks::authentication_error(env);
    let descriptions = if error == nil {
        // Without a title, there is only what the game knows already.
        let known = stored(|achievement| !achievement.definition.title.is_empty());
        let objects = known.iter().map(|achievement| describe(env, achievement)).collect();
        let array = ns_array::from_vec(env, objects);
        autorelease(env, array)
    } else {
        nil
    };
    call_later(env, handler, [descriptions, error, nil]);
}

+ (id)incompleteAchievementImage {
    medal(env, false)
}
+ (id)placeholderCompletedAchievementImage {
    medal(env, true)
}

- (())dealloc {
    let &GKAchievementDescriptionHostObject {
        identifier, title, achieved_description, unachieved_description, image, ..
    } = env.objc.borrow(this);
    for object in [identifier, title, achieved_description, unachieved_description, image] {
        release(env, object);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)identifier {
    env.objc.borrow::<GKAchievementDescriptionHostObject>(this).identifier
}
- (id)title {
    env.objc.borrow::<GKAchievementDescriptionHostObject>(this).title
}
- (id)achievedDescription {
    env.objc.borrow::<GKAchievementDescriptionHostObject>(this).achieved_description
}
- (id)unachievedDescription {
    env.objc.borrow::<GKAchievementDescriptionHostObject>(this).unachieved_description
}
- (NSInteger)maximumPoints {
    env.objc.borrow::<GKAchievementDescriptionHostObject>(this).maximum_points
}
- (bool)isHidden {
    env.objc.borrow::<GKAchievementDescriptionHostObject>(this).hidden
}
- (bool)isReplayable {
    false
}
- (id)groupIdentifier {
    nil
}
- (id)image {
    // "The value of this property is nil until the image is loaded."
    env.objc.borrow::<GKAchievementDescriptionHostObject>(this).image
}

- (())loadImageWithCompletionHandler:(id)handler { // UIImage*, NSError*
    // The original pictures were on Apple's servers only.
    let mut image = env.objc.borrow::<GKAchievementDescriptionHostObject>(this).image;
    if image == nil {
        image = medal(env, true);
        retain(env, image);
        env.objc.borrow_mut::<GKAchievementDescriptionHostObject>(this).image = image;
    }
    call_later(env, handler, [image, nil, nil]);
}

- (id)description {
    let &GKAchievementDescriptionHostObject { identifier, title, .. } = env.objc.borrow(this);
    let identifier = ns_string::to_rust_string(env, identifier).into_owned();
    let title = ns_string::to_rust_string(env, title);
    let description = format!("<GKAchievementDescription: id={identifier} title={title}>");
    let description = ns_string::from_rust_string(env, description);
    autorelease(env, description)
}

@end

};

/// The achievements of this game that are known and match.
fn stored(matches: impl Fn(&Achievement) -> bool) -> Vec<Achievement> {
    let game = achievements::current_game();
    let all = achievements::with_store(|store| {
        store.achievements(&game, Some(Provider::GameCenter))
    });
    all.unwrap_or_default().into_iter().filter(matches).collect()
}

fn make(env: &mut Environment, achievement: &Achievement) -> id {
    let object: id = msg_class![env; GKAchievement alloc];
    let identifier = ns_string::from_rust_string(env, achievement.definition.id.clone());
    let date: id = msg_class![env; NSDate alloc];
    let seconds = achievement.updated_at.unwrap_or(0) as f64;
    let date: id = msg![env; date initWithTimeIntervalSince1970:seconds];
    *env.objc.borrow_mut(object) = GKAchievementHostObject {
        identifier,
        percent_complete: achievement.percent,
        shows_completion_banner: false,
        // "Set to NO when a report for that achievement is made."
        hidden: false,
        last_reported_date: date,
    };
    object
}

fn describe(env: &mut Environment, achievement: &Achievement) -> id {
    let object: id = msg_class![env; GKAchievementDescription alloc];
    let definition = &achievement.definition;
    let mut string = |text: &str| ns_string::from_rust_string(env, text.to_string());
    let host_object = GKAchievementDescriptionHostObject {
        identifier: string(&definition.id),
        title: string(&definition.title),
        achieved_description: string(&definition.unlocked_text),
        unachieved_description: string(&definition.locked_text),
        maximum_points: definition.points as NSInteger,
        hidden: definition.hidden,
        image: nil,
    };
    *env.objc.borrow_mut(object) = host_object;
    object
}

/// Stores the progress also when the player isn't signed in. On a device, a
/// game would report it again later; not all games do.
fn report(env: &mut Environment, achievement: id) {
    // Subclasses may override the getters.
    let identifier: id = msg![env; achievement identifier];
    let percent: f64 = msg![env; achievement percentComplete];
    if identifier == nil {
        log!("Warning: an achievement without identifier was reported.");
        return;
    }
    let identifier = ns_string::to_rust_string(env, identifier).into_owned();
    achievements::report_progress(Provider::GameCenter, &identifier, percent, None);
}

/// The picture for achievements, as an autoreleased `UIImage*`.
fn medal(env: &mut Environment, completed: bool) -> id {
    let image = achievements::banner::medal_image(completed, 64);
    let image = crate::frameworks::core_graphics::cg_image::from_image(env, image);
    let result: id = msg_class![env; UIImage imageWithCGImage:image];
    release(env, image);
    result
}
