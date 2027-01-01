/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! GameKit framework.
//!
//! Game Center's achievements and leaderboards are stored on this device, by
//! [crate::achievements]. Apple's servers aren't used. The other players are
//! those of the achievement server, if the player has an account there.
//!
//! Some features of this framework are only in iOS 4.1+, but some games (like
//! "Cut the Rope") may use it to check for game center availability with
//! a `respondsToSelector:` call to some objects of this framework.

pub mod ad_banner_view;
pub mod callbacks;
pub mod fb_session;
pub mod gk_achievement;
pub mod gk_challenge_event_handler;
pub mod gk_leaderboard;
pub mod gk_leaderboard_view_controller;
pub mod gk_local_player;
pub mod gk_matchmaker;
pub mod gk_player;
mod gk_score;
mod gk_session;
mod gk_turn_based_event_handler;

use crate::achievements::dashboard::{self, Page};
use crate::dyld::{ConstantExports, HostConstant};
use crate::Environment;

/// Apple GameKit framework — `GKError.h`. `GKErrorDomain` is the
/// `NSError.domain` value used for every error reported by GameKit
/// APIs (Game Center authentication, leaderboards, achievements,
/// matchmaking). Apps compare against it with
/// `[error.domain isEqualToString:GKErrorDomain]` to filter
/// GameKit-specific failures, so the literal must match Apple's.
pub const CONSTANTS: ConstantExports = &[
    ("_GKErrorDomain", HostConstant::NSString("GKErrorDomain")),
    // GKTurnTimeoutNone is a documented sentinel NSTimeInterval meaning
    // "this turn never times out"; the SDK exports it as -1.
    (
        "_GKTurnTimeoutNone",
        HostConstant::Custom(|env| env.mem.alloc_and_write(-1.0f64).cast().cast_const()),
    ),
];

/// Per-process state for the GameKit framework.
#[derive(Default)]
pub struct State {
    callbacks: std::collections::VecDeque<callbacks::Pending>,
    online: callbacks::Requests,
    players: gk_player::State,
    pub local_player: gk_local_player::State,
    pub matchmaker: gk_matchmaker::State,
    pub challenge_event_handler: gk_challenge_event_handler::State,
    pub turn_based_event_handler: gk_turn_based_event_handler::State,
}

pub const DYLIB: crate::dyld::HostDylib = crate::dyld::HostDylib {
    path: "/System/Library/Frameworks/GameKit.framework/GameKit",
    aliases: &[],
    class_exports: &[
        ad_banner_view::CLASSES,
        callbacks::CLASSES,
        fb_session::CLASSES,
        gk_achievement::CLASSES,
        gk_challenge_event_handler::CLASSES,
        gk_turn_based_event_handler::CLASSES,
        gk_leaderboard::CLASSES,
        gk_leaderboard_view_controller::CLASSES,
        gk_local_player::CLASSES,
        gk_matchmaker::CLASSES,
        gk_player::CLASSES,
        gk_score::CLASSES,
        gk_session::CLASSES,
    ],
    constant_exports: &[
        gk_local_player::CONSTANTS,
        ad_banner_view::CONSTANTS,
        CONSTANTS,
    ],
    function_exports: &[],
};

/// Opens HyperHLE's own screens in place of the Game Center app, which has the
/// `gamecenter:` scheme. Returns `false` for all other addresses.
///
/// Apple doesn't document the paths. These are the ones that apps use, such as
/// <https://github.com/cranberrygame/cordova-plugin-game/blob/master/src/ios/Game.m>
/// and <https://github.com/PlenipotentSS/HoleInTheWall>.
pub fn open_url(env: &mut Environment, url: &str) -> bool {
    let Some(page) = page_of_url(url) else {
        return false;
    };
    log!("The app opened the Game Center app: {:?}", url);
    // Nobody could close it.
    if !env.options.headless {
        dashboard::open(page, None);
    }
    true
}
fn page_of_url(url: &str) -> Option<Page> {
    let (scheme, path) = url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("gamecenter") {
        return None;
    }
    let mut parts = path.split(['/', '?']).filter(|part| !part.is_empty());
    Some(match parts.next() {
        Some("me") => Page::Account,
        Some("games") => Page::Games,
        _ => Page::Home,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_the_game_center_app() {
        for (url, page) in [
            ("gamecenter:", Some(Page::Home)),
            ("GameCenter://", Some(Page::Home)),
            ("gamecenter:/me/account", Some(Page::Account)),
            ("gamecenter:/games/recommendations", Some(Page::Games)),
            ("https://gamecenter:80/me", None),
            ("gamecenter", None),
        ] {
            assert!(page_of_url(url) == page, "{url}");
        }
    }
}
