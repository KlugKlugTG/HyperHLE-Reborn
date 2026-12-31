/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `GKLeaderboard`.
//!
//! The scores are those of the local player: nobody else's are known on this
//! device.
//!
//! Reference: <https://developer.apple.com/documentation/gamekit/gkleaderboard>

use super::callbacks::{self, call_later};
use super::gk_score;
use crate::achievements::{self, LeaderboardDefinition, Provider};
use crate::frameworks::foundation::{ns_array, ns_string, NSInteger, NSRange, NSUInteger};
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};
use crate::Environment;

pub type GKLeaderboardTimeScope = NSInteger;
pub const GKLeaderboardTimeScopeToday: GKLeaderboardTimeScope = 0;
pub const GKLeaderboardTimeScopeWeek: GKLeaderboardTimeScope = 1;
pub const GKLeaderboardTimeScopeAllTime: GKLeaderboardTimeScope = 2;
type GKLeaderboardPlayerScope = NSInteger;

struct GKLeaderboardHostObject {
    /// `NSString*`
    category: id,
    /// `NSString*`
    title: id,
    time_scope: GKLeaderboardTimeScope,
    player_scope: GKLeaderboardPlayerScope,
    range: NSRange,
    /// `NSArray*` of `GKScore*`
    scores: id,
    /// `GKScore*`
    local_player_score: id,
}
impl HostObject for GKLeaderboardHostObject {}
impl Default for GKLeaderboardHostObject {
    fn default() -> Self {
        GKLeaderboardHostObject {
            category: nil,
            title: nil,
            time_scope: GKLeaderboardTimeScopeAllTime,
            player_scope: 0, // GKLeaderboardPlayerScopeGlobal
            // "The default range is (1, 25)."
            range: NSRange {
                location: 1,
                length: 25,
            },
            scores: nil,
            local_player_score: nil,
        }
    }
}

fn default_leaderboard_key() -> String {
    format!("default_leaderboard:{}", achievements::current_game())
}

/// The one that the game has chosen, or else the first one.
pub fn default_leaderboard() -> Option<String> {
    let chosen = achievements::with_store(|store| store.meta(&default_leaderboard_key()));
    chosen
        .flatten()
        .or_else(|| definitions().into_iter().next().map(|board| board.id))
}

pub fn set_default_leaderboard(
    env: &mut Environment,
    category: id, // NSString*
    handler: id,  // NSError*
) {
    let mut error = callbacks::authentication_error(env);
    if category == nil {
        error = callbacks::error(
            env,
            callbacks::GKErrorInvalidParameter,
            "There is no leaderboard without a name.",
        );
    }
    if error == nil {
        let category = ns_string::to_rust_string(env, category);
        achievements::with_store(|store| store.set_meta(&default_leaderboard_key(), &category));
    }
    call_later(env, handler, [error, nil, nil]);
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation GKLeaderboard: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKLeaderboardHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())loadCategoriesWithCompletionHandler:(id)handler { // NSArray*, NSArray*, NSError*
    let error = callbacks::authentication_error(env);
    if error != nil {
        call_later(env, handler, [nil, nil, error]);
        return;
    }
    let (mut categories, mut titles) = (Vec::new(), Vec::new());
    for board in definitions() {
        categories.push(ns_string::from_rust_string(env, board.id.clone()));
        titles.push(ns_string::from_rust_string(env, title(&board)));
    }
    let categories = ns_array::from_vec(env, categories);
    autorelease(env, categories);
    let titles = ns_array::from_vec(env, titles);
    autorelease(env, titles);
    call_later(env, handler, [categories, titles, nil]);
}

+ (())loadLeaderboardsWithCompletionHandler:(id)handler { // NSArray*, NSError*
    let error = callbacks::authentication_error(env);
    if error != nil {
        call_later(env, handler, [nil, error, nil]);
        return;
    }
    let mut boards = Vec::new();
    for definition in definitions() {
        let board: id = msg![env; this alloc];
        let board: id = msg![env; board init];
        let category = ns_string::from_rust_string(env, definition.id.clone());
        let title = ns_string::from_rust_string(env, title(&definition));
        let host = env.objc.borrow_mut::<GKLeaderboardHostObject>(board);
        host.category = category;
        host.title = title;
        boards.push(board);
    }
    let boards = ns_array::from_vec(env, boards);
    autorelease(env, boards);
    call_later(env, handler, [boards, nil, nil]);
}

+ (())setDefaultLeaderboard:(id)category // NSString*
      withCompletionHandler:(id)handler { // NSError*
    set_default_leaderboard(env, category, handler);
}

- (id)init {
    this
}

- (id)initWithPlayerIDs:(id)_player_ids { // NSArray*
    msg![env; this init]
}
- (id)initWithPlayers:(id)_players { // NSArray*
    msg![env; this init]
}

- (())dealloc {
    let &GKLeaderboardHostObject {
        category, title, scores, local_player_score, ..
    } = env.objc.borrow(this);
    for object in [category, title, scores, local_player_score] {
        release(env, object);
    }
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)category {
    env.objc.borrow::<GKLeaderboardHostObject>(this).category
}
- (())setCategory:(id)category { // NSString*
    let new: id = msg![env; category copy];
    let host = env.objc.borrow_mut::<GKLeaderboardHostObject>(this);
    let old = std::mem::replace(&mut host.category, new);
    release(env, old);
}
- (id)identifier {
    msg![env; this category]
}
- (())setIdentifier:(id)identifier { // NSString*
    msg![env; this setCategory:identifier]
}

- (id)title {
    env.objc.borrow::<GKLeaderboardHostObject>(this).title
}
- (GKLeaderboardTimeScope)timeScope {
    env.objc.borrow::<GKLeaderboardHostObject>(this).time_scope
}
- (())setTimeScope:(GKLeaderboardTimeScope)scope {
    env.objc.borrow_mut::<GKLeaderboardHostObject>(this).time_scope = scope;
}
- (GKLeaderboardPlayerScope)playerScope {
    env.objc.borrow::<GKLeaderboardHostObject>(this).player_scope
}
- (())setPlayerScope:(GKLeaderboardPlayerScope)scope {
    env.objc.borrow_mut::<GKLeaderboardHostObject>(this).player_scope = scope;
}
- (NSRange)range {
    env.objc.borrow::<GKLeaderboardHostObject>(this).range
}
- (())setRange:(NSRange)range {
    env.objc.borrow_mut::<GKLeaderboardHostObject>(this).range = range;
}

- (id)scores {
    env.objc.borrow::<GKLeaderboardHostObject>(this).scores
}
- (NSUInteger)maxRange {
    let scores = env.objc.borrow::<GKLeaderboardHostObject>(this).local_player_score;
    NSUInteger::from(scores != nil)
}
- (id)localPlayerScore {
    env.objc.borrow::<GKLeaderboardHostObject>(this).local_player_score
}
- (bool)isLoading {
    false
}
- (id)groupIdentifier {
    nil
}

- (())loadScoresWithCompletionHandler:(id)handler { // NSArray*, NSError*
    let error = callbacks::authentication_error(env);
    if error != nil {
        call_later(env, handler, [nil, error, nil]);
        return;
    }
    let &GKLeaderboardHostObject { category, time_scope, range, .. } = env.objc.borrow(this);
    let boards = definitions();
    let board = if category == nil {
        boards.into_iter().next()
    } else {
        let category = ns_string::to_rust_string(env, category);
        boards.into_iter().find(|board| board.id == category)
    };
    // A leaderboard has the best score of each player.
    let best = board.as_ref().and_then(|board| {
        let day = 24 * 60 * 60;
        let since = match time_scope {
            GKLeaderboardTimeScopeToday => achievements::store::now() - day,
            GKLeaderboardTimeScopeWeek => achievements::store::now() - 7 * day,
            _ => 0,
        };
        let game = achievements::current_game();
        let provider = Provider::GameCenter;
        let scores = achievements::with_store(|store| {
            store.scores(&game, provider, &board.id, since, 1)
        });
        scores?.into_iter().next()
    });
    let local_player_score = match (&board, &best) {
        (Some(board), Some(best)) => gk_score::make(env, &board.id, best, 1),
        _ => nil,
    };
    let mut scores = Vec::new();
    if local_player_score != nil && range.location <= 1 {
        retain(env, local_player_score);
        scores.push(local_player_score);
    }
    let scores = ns_array::from_vec(env, scores);
    let new_title = match &board {
        Some(board) => ns_string::from_rust_string(env, title(board)),
        None => nil,
    };
    let host = env.objc.borrow_mut::<GKLeaderboardHostObject>(this);
    let old = [
        std::mem::replace(&mut host.scores, scores),
        std::mem::replace(&mut host.local_player_score, local_player_score),
        std::mem::replace(&mut host.title, new_title),
    ];
    for object in old {
        autorelease(env, object);
    }
    call_later(env, handler, [scores, nil, nil]);
}

@end

@implementation GKNotificationBanner: NSObject

// The original isn't part of the game's screen either.
+ (())showBannerWithTitle:(id)title // NSString*
                  message:(id)message // NSString*
        completionHandler:(id)handler {
    let mut text = |string: id| if string == nil {
        String::new()
    } else {
        ns_string::to_rust_string(env, string).into_owned()
    };
    let (title, message) = (text(title), text(message));
    let page = achievements::dashboard::Page::Home;
    achievements::banner::show(&title, &message, "", 0, page);
    call_later(env, handler, [nil, nil, nil]);
}

+ (())showBannerWithTitle:(id)title // NSString*
                  message:(id)message // NSString*
                 duration:(f64)_duration // NSTimeInterval
        completionHandler:(id)handler {
    msg![env; this showBannerWithTitle:title message:message completionHandler:handler]
}

@end

@implementation GKPlayer: NSObject

// The only known player is the local one, see GKLocalPlayer.

+ (())loadPlayersForIdentifiers:(id)identifiers // NSArray<NSString*>*
          withCompletionHandler:(id)handler { // NSArray*, NSError*
    let error = callbacks::authentication_error(env);
    if error != nil {
        call_later(env, handler, [nil, error, nil]);
        return;
    }
    let player: id = msg_class![env; GKLocalPlayer localPlayer];
    let player_id: id = msg![env; player playerID];
    let mut players = Vec::new();
    if msg![env; identifiers containsObject:player_id] {
        retain(env, player);
        players.push(player);
    }
    let players = ns_array::from_vec(env, players);
    autorelease(env, players);
    call_later(env, handler, [players, nil, nil]);
}

- (bool)isFriend {
    false
}

- (())loadPhotoForSize:(NSInteger)_size
 withCompletionHandler:(id)handler { // UIImage*, NSError*
    // "If the player doesn't have a photo, the image is nil."
    call_later(env, handler, [nil, nil, nil]);
}

@end

};

fn definitions() -> Vec<LeaderboardDefinition> {
    let game = achievements::current_game();
    let boards =
        achievements::with_store(|store| store.leaderboards(&game, Some(Provider::GameCenter)));
    boards
        .unwrap_or_default()
        .into_iter()
        .map(|(_, board)| board)
        .collect()
}

fn title(board: &LeaderboardDefinition) -> String {
    achievements::metadata::title_or_id(&board.title, &board.id)
}

/// See [super::gk_score].
pub fn reported(category: String) -> LeaderboardDefinition {
    LeaderboardDefinition {
        id: category,
        title: String::new(),
        lowest_first: false,
        position: 0,
        source: achievements::Source::Reported,
    }
}
