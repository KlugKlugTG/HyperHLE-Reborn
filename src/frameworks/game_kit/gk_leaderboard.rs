/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `GKLeaderboard`.
//!
//! The scores are those of all players on the achievement server. Without an
//! account or a connection, there is only the local player.
//!
//! Reference: <https://developer.apple.com/documentation/gamekit/gkleaderboard>

use super::callbacks::{self, call_later};
use super::{gk_local_player, gk_player, gk_score};
use crate::achievements::players::{self, Board, Place};
use crate::achievements::{self, LeaderboardDefinition, Provider};
use crate::frameworks::foundation::{ns_array, ns_string, NSInteger, NSRange, NSUInteger};
use crate::objc::{
    autorelease, id, msg, nil, objc_classes, release, retain, ClassExports, HostObject, NSZonePtr,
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
    /// How many players have a score.
    max_range: NSUInteger,
    /// How many requests haven't finished.
    loading: u32,
    /// The identifiers of the only players that the game asks about.
    only: Option<Vec<String>>,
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
            max_range: 0,
            loading: 0,
            only: None,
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

- (id)initWithPlayerIDs:(id)player_ids { // NSArray<NSString*>*
    let only = ns_array::to_vec(env, player_ids);
    let only = only.into_iter().map(|id| ns_string::to_rust_string(env, id).into_owned());
    let only = only.collect();
    env.objc.borrow_mut::<GKLeaderboardHostObject>(this).only = Some(only);
    msg![env; this init]
}
- (id)initWithPlayers:(id)players { // NSArray<GKPlayer*>*
    let mut only = Vec::new();
    for player in ns_array::to_vec(env, players) {
        let player_id: id = msg![env; player playerID];
        only.push(ns_string::to_rust_string(env, player_id).into_owned());
    }
    env.objc.borrow_mut::<GKLeaderboardHostObject>(this).only = Some(only);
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
    env.objc.borrow::<GKLeaderboardHostObject>(this).max_range
}
- (id)localPlayerScore {
    env.objc.borrow::<GKLeaderboardHostObject>(this).local_player_score
}
- (bool)isLoading {
    env.objc.borrow::<GKLeaderboardHostObject>(this).loading > 0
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
    let &GKLeaderboardHostObject { category, time_scope, .. } = env.objc.borrow(this);
    let boards = definitions();
    let board = if category == nil {
        boards.into_iter().next()
    } else {
        let category = ns_string::to_rust_string(env, category).into_owned();
        let known = boards.into_iter().find(|board| board.id == category);
        // Others may have a score where the local player has none.
        Some(known.unwrap_or_else(|| reported(category)))
    };
    let Some(board) = board else {
        show(env, this, None, Board::default(), handler);
        return;
    };
    if !achievements::sync::is_signed_in() {
        let scores = with_local_score(Board::default(), &board, time_scope);
        show(env, this, Some(board), scores, handler);
        return;
    }
    // Everyone who plays the game is a friend, see GKLocalPlayer. So the
    // player scope makes no difference.
    let period = match time_scope {
        GKLeaderboardTimeScopeToday => "day",
        GKLeaderboardTimeScopeWeek => "week",
        _ => "all",
    };
    let id = board.id.clone();
    let handler = gk_local_player::copy_block(env, handler);
    retain(env, this);
    env.objc.borrow_mut::<GKLeaderboardHostObject>(this).loading += 1;
    callbacks::in_background(
        env,
        move || players::board(Provider::GameCenter, &id, period),
        move |env, result| {
            let scores = match result {
                Some(Ok(scores)) => scores,
                Some(Err(error)) => {
                    log!("Game Center: only the local score is known: {error}");
                    Board::default()
                }
                None => Board::default(),
            };
            env.objc.borrow_mut::<GKLeaderboardHostObject>(this).loading -= 1;
            let scores = with_local_score(scores, &board, time_scope);
            show(env, this, Some(board), scores, handler);
            gk_local_player::release_block(env, handler);
            release(env, this);
        },
    );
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

};

/// A leaderboard has the best score of each player. The one on this device may
/// be newer than what the server has.
fn with_local_score(
    mut scores: Board,
    board: &LeaderboardDefinition,
    time_scope: GKLeaderboardTimeScope,
) -> Board {
    let day = 24 * 60 * 60;
    let since = match time_scope {
        GKLeaderboardTimeScopeToday => achievements::store::now() - day,
        GKLeaderboardTimeScopeWeek => achievements::store::now() - 7 * day,
        _ => 0,
    };
    let game = achievements::current_game();
    let best = achievements::with_store(|store| {
        store.scores(&game, Provider::GameCenter, &board.id, since, 1)
    });
    if let Some(best) = best.into_iter().flatten().next() {
        scores.add_mine(best.value.as_i64(), best.at);
    }
    scores
}

/// Sets what was loaded, and tells the game.
fn show(
    env: &mut Environment,
    this: id, // GKLeaderboard*
    board: Option<LeaderboardDefinition>,
    scores: Board,
    handler: id, // NSArray<GKScore*>*, NSError*
) {
    let host = env.objc.borrow::<GKLeaderboardHostObject>(this);
    let (range, only) = (host.range, host.only.clone());
    let category = board.as_ref().map_or("", |board| &board.id);
    let places = match &only {
        // "If [the query is for certain players], the range is ignored."
        Some(only) => {
            let is_asked = |place: &&Place| only.contains(&gk_player::identifier(&place.player));
            scores.places.iter().filter(is_asked).collect()
        }
        None => in_range(&scores.places, range),
    };
    let (mut loaded, mut local_player_score) = (Vec::new(), nil);
    for place in places {
        let score = gk_score::make(env, category, place);
        if place.player.is_none() {
            local_player_score = retain(env, score);
        }
        loaded.push(score);
    }
    let loaded = ns_array::from_vec(env, loaded);
    // It's there even if it isn't in the range.
    if local_player_score == nil {
        if let Some(mine) = scores.mine() {
            local_player_score = gk_score::make(env, category, mine);
        }
    }
    let new_title = match &board {
        Some(board) => ns_string::from_rust_string(env, title(board)),
        None => nil,
    };
    let host = env.objc.borrow_mut::<GKLeaderboardHostObject>(this);
    host.max_range = scores.total as NSUInteger;
    let old = [
        std::mem::replace(&mut host.scores, loaded),
        std::mem::replace(&mut host.local_player_score, local_player_score),
        std::mem::replace(&mut host.title, new_title),
    ];
    for object in old {
        autorelease(env, object);
    }
    call_later(env, handler, [loaded, nil, nil]);
}

/// The first place has the number 1.
fn in_range(places: &[Place], range: NSRange) -> Vec<&Place> {
    let from = range.location.max(1) as usize - 1;
    let skipped = 1 - range.location.min(1) as usize;
    let count = (range.length as usize).saturating_sub(skipped);
    places.iter().skip(from).take(count).collect()
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_begin_at_one() {
        let mut scores = Board::default();
        for value in 1..=5 {
            scores.places.push(Place {
                player: None,
                value,
                at: 0,
                rank: value,
            });
        }
        for (location, length, expected) in [
            (1, 25, &[1, 2, 3, 4, 5][..]),
            (1, 2, &[1, 2]),
            (4, 10, &[4, 5]),
            (6, 10, &[]),
            (0, 3, &[1, 2]),
            (0, 0, &[]),
            (u32::MAX, u32::MAX, &[]),
        ] {
            let found = in_range(&scores.places, NSRange { location, length });
            let ranks: Vec<i64> = found.iter().map(|place| place.rank).collect();
            assert_eq!(ranks, expected, "{location}, {length}");
        }
    }
}
