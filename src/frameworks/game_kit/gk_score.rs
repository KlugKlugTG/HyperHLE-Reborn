/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `GKScore`.
//!
//! What games report is stored by [crate::achievements].
//!
//! Reference: <https://developer.apple.com/documentation/gamekit/gkscore>

use super::callbacks::{self, call_later};
use super::{gk_leaderboard, gk_player};
use crate::achievements::{self, players::Place, Provider, Score};
use crate::frameworks::foundation::{ns_string, NSInteger, NSUInteger};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};
use crate::Environment;
use std::borrow::Cow;

#[derive(Default)]
struct GKScoreHostObject {
    category: id,
    leaderboard_identifier: id,
    player_id: id,
    formatted_value: id,
    value: i64,
    has_value: bool,
    rank: NSInteger,
    context: u64,
    date: id,
    should_set_default_leaderboard: bool,
}
impl HostObject for GKScoreHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation GKScore: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(GKScoreHostObject {
        category: nil,
        leaderboard_identifier: nil,
        player_id: nil,
        formatted_value: nil,
        value: 0,
        has_value: false,
        rank: 0,
        context: 0,
        date: nil,
        should_set_default_leaderboard: false,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())reportScores:(id)scores // NSArray<GKScore*>*
withCompletionHandler:(id)handler { // NSError*
    let count: NSUInteger = msg![env; scores count];
    let mut error = callbacks::authentication_error(env);
    for index in 0..count {
        let score: id = msg![env; scores objectAtIndex:index];
        let score_error = report(env, score);
        if score_error != nil {
            error = score_error;
        }
    }
    call_later(env, handler, [error, nil, nil]);
}

- (id)init {
    let date: id = msg_class![env; NSDate date];
    retain(env, date);
    let player: id = msg_class![env; GKLocalPlayer localPlayer];
    let player: id = msg![env; player playerID];
    retain(env, player);
    let host = env.objc.borrow_mut::<GKScoreHostObject>(this);
    let old_date = std::mem::replace(&mut host.date, date);
    let old_player = std::mem::replace(&mut host.player_id, player);
    release(env, old_date);
    release(env, old_player);
    this
}

- (id)initWithCategory:(id)category {
    let this: id = msg![env; this init];
    retain(env, category);
    env.objc.borrow_mut::<GKScoreHostObject>(this).category = category;
    retain(env, category);
    env.objc.borrow_mut::<GKScoreHostObject>(this).leaderboard_identifier = category;

    let fmt = ns_string::from_rust_string(env, "0".to_string());
    env.objc.borrow_mut::<GKScoreHostObject>(this).formatted_value = fmt;
    this
}

- (id)initWithLeaderboardIdentifier:(id)identifier {
    msg![env; this initWithCategory:identifier]
}

- (id)initWithLeaderboardIdentifier:(id)identifier player:(id)player {
    let this: id = msg![env; this initWithLeaderboardIdentifier:identifier];
    let player: id = msg![env; player playerID];
    retain(env, player);
    let host = env.objc.borrow_mut::<GKScoreHostObject>(this);
    let old = std::mem::replace(&mut host.player_id, player);
    release(env, old);
    this
}

- (())dealloc {
    let host = env.objc.borrow::<GKScoreHostObject>(this);

    let (category, leaderboard_identifier, player_id, formatted_value, date) = (
        host.category,
        host.leaderboard_identifier,
        host.player_id,
        host.formatted_value,
        host.date,
    );

    release(env, category);
    release(env, leaderboard_identifier);
    release(env, player_id);
    release(env, formatted_value);
    release(env, date);

    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)category {
    env.objc.borrow::<GKScoreHostObject>(this).category
}

- (())setCategory:(id)category {
    // `leaderboardIdentifier` is the name of `category` since iOS 7.
    retain(env, category);
    retain(env, category);
    let host = env.objc.borrow_mut::<GKScoreHostObject>(this);
    let old_category = std::mem::replace(&mut host.category, category);
    let old_identifier = std::mem::replace(&mut host.leaderboard_identifier, category);
    release(env, old_category);
    release(env, old_identifier);
}

- (id)leaderboardIdentifier {
    env.objc.borrow::<GKScoreHostObject>(this).leaderboard_identifier
}

- (())setLeaderboardIdentifier:(id)identifier {
    msg![env; this setCategory:identifier]
}

- (i64)value {
    env.objc.borrow::<GKScoreHostObject>(this).value
}

- (())setValue:(i64)value {
    let host = env.objc.borrow_mut::<GKScoreHostObject>(this);
    host.value = value;
    host.has_value = true;

    let old_fmt = env.objc.borrow::<GKScoreHostObject>(this).formatted_value;
    release(env, old_fmt);
    let fmt = ns_string::from_rust_string(env, value.to_string());
    env.objc.borrow_mut::<GKScoreHostObject>(this).formatted_value = fmt;
}

- (NSInteger)rank {
    env.objc.borrow::<GKScoreHostObject>(this).rank
}

- (u64)context {
    env.objc.borrow::<GKScoreHostObject>(this).context
}

- (())setContext:(u64)context {
    env.objc.borrow_mut::<GKScoreHostObject>(this).context = context;
}

- (id)formattedValue {
    env.objc.borrow::<GKScoreHostObject>(this).formatted_value
}

- (id)playerID {
    env.objc.borrow::<GKScoreHostObject>(this).player_id
}

- (id)player {
    let player_id = env.objc.borrow::<GKScoreHostObject>(this).player_id;
    gk_player::known(env, player_id)
}

- (id)date {
    env.objc.borrow::<GKScoreHostObject>(this).date
}

- (bool)shouldSetDefaultLeaderboard {
    env.objc.borrow::<GKScoreHostObject>(this).should_set_default_leaderboard
}

- (())setShouldSetDefaultLeaderboard:(bool)value {
    env.objc.borrow_mut::<GKScoreHostObject>(this).should_set_default_leaderboard = value;
}

- (())reportScoreWithCompletionHandler:(id)handler { // NSError*
    let mut error = report(env, this);
    if error == nil {
        error = callbacks::authentication_error(env);
    }
    let host = env.objc.borrow::<GKScoreHostObject>(this);
    if error == nil && host.should_set_default_leaderboard {
        let category = host.category;
        super::gk_leaderboard::set_default_leaderboard(env, category, nil);
    }
    call_later(env, handler, [error, nil, nil]);
}

// NSCoding. Games archive scores that they couldn't report.
- (id)initWithCoder:(id)coder {
    let key = ns_string::get_static_str(env, "category");
    let category: id = msg![env; coder decodeObjectForKey:key];
    let this: id = msg![env; this initWithCategory:category];
    let key = ns_string::get_static_str(env, "value");
    let value: i64 = msg![env; coder decodeInt64ForKey:key];
    () = msg![env; this setValue:value];
    let key = ns_string::get_static_str(env, "context");
    let context: i64 = msg![env; coder decodeInt64ForKey:key];
    () = msg![env; this setContext:(context as u64)];
    this
}

- (())encodeWithCoder:(id)coder {
    let &GKScoreHostObject { category, value, context, .. } = env.objc.borrow(this);
    let key = ns_string::get_static_str(env, "category");
    () = msg![env; coder encodeObject:category forKey:key];
    let key = ns_string::get_static_str(env, "value");
    () = msg![env; coder encodeInt64:value forKey:key];
    let key = ns_string::get_static_str(env, "context");
    () = msg![env; coder encodeInt64:(context as i64) forKey:key];
}

- (id)description {
    let value = env.objc.borrow::<GKScoreHostObject>(this).value;
    let cat   = env.objc.borrow::<GKScoreHostObject>(this).category;

    let cat_str: Cow<str> = if cat != nil {
        ns_string::to_rust_string(env, cat)
    } else {
        Cow::Borrowed("<nil>")
    };

    let desc = format!("<GKScore: category={} value={}>", cat_str, value);
    let ns = ns_string::from_rust_string(env, desc);
    autorelease(env, ns)
}

@end

};

/// Stores a score, also when the player isn't signed in. Returns the error if
/// it isn't valid.
fn report(env: &mut Environment, score: id) -> id {
    // Subclasses may override the getters.
    let category: id = msg![env; score category];
    let value: i64 = msg![env; score value];
    let has_value = env.objc.borrow::<GKScoreHostObject>(score).has_value;
    if !has_value {
        return callbacks::error(
            env,
            callbacks::GKErrorScoreNotSet,
            "The requested operation could not be completed because the score \
             value was not set.",
        );
    }
    if category == nil {
        return callbacks::error(
            env,
            callbacks::GKErrorInvalidParameter,
            "The requested operation could not be completed because one or more \
             parameters are invalid.",
        );
    }
    let context: u64 = msg![env; score context];
    let category = ns_string::to_rust_string(env, category).into_owned();
    achievements::report_score(
        Provider::GameCenter,
        &gk_leaderboard::reported(category),
        Score::Int(value),
        "",
        context as i64,
    );
    nil
}

/// A `GKScore*` for a place on a leaderboard. The caller owns it.
pub fn make(env: &mut Environment, category: &str, place: &Place) -> id {
    let category = ns_string::from_rust_string(env, category.to_string());
    let score: id = msg_class![env; GKScore alloc];
    let score: id = msg![env; score initWithCategory:category];
    release(env, category);
    () = msg![env; score setValue:(place.value)];
    let date: id = msg_class![env; NSDate alloc];
    let date: id = msg![env; date initWithTimeIntervalSince1970:(place.at as f64)];
    let player = gk_player::object(env, &place.player);
    let player_id: id = msg![env; player playerID];
    retain(env, player_id);
    let host = env.objc.borrow_mut::<GKScoreHostObject>(score);
    host.rank = place.rank as NSInteger;
    let old_date = std::mem::replace(&mut host.date, date);
    let old_player = std::mem::replace(&mut host.player_id, player_id);
    release(env, old_date);
    release(env, old_player);
    score
}
