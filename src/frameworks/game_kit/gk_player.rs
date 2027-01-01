/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `GKPlayer`: the other players, from the achievement server.
//!
//! Reference: <https://developer.apple.com/documentation/gamekit/gkplayer>

use super::callbacks::{self, call_later};
use super::gk_local_player::{self, copy_block, release_block};
use crate::achievements::players::{self, Player};
use crate::achievements::sync;
use crate::frameworks::core_graphics::cg_image;
use crate::frameworks::foundation::{ns_array, ns_string, NSInteger};
use crate::image::Image;
use crate::objc::{
    autorelease, id, msg, msg_class, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};
use crate::Environment;
use std::collections::HashMap;

/// Those that the game has heard of, by their identifiers. They stay, so that
/// a `GKScore` doesn't need more than the identifier.
#[derive(Default)]
pub struct State {
    players: HashMap<String, id>,
}

/// Like those of Game Center at the time.
const PREFIX: &str = "G:";
/// More than any screen shows at once.
const MOST_UNKNOWN: usize = 20;

#[derive(Default)]
struct GKPlayerHostObject {
    /// `NSString*`
    player_id: id,
    /// `NSString*`
    alias: id,
    player: Player,
}
impl HostObject for GKPlayerHostObject {}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// GKLocalPlayer is a subclass with a host object of its own.
@implementation GKPlayer: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKPlayerHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

+ (())loadPlayersForIdentifiers:(id)identifiers // NSArray<NSString*>*
          withCompletionHandler:(id)handler { // NSArray<GKPlayer*>*, NSError*
    let error = callbacks::authentication_error(env);
    if error != nil {
        call_later(env, handler, [nil, error, nil]);
        return;
    }
    let mut wanted = Vec::new();
    for identifier in ns_array::to_vec(env, identifiers) {
        wanted.push(ns_string::to_rust_string(env, identifier).into_owned());
    }
    // A game may have saved those of an earlier time.
    let known = &env.framework_state.game_kit.players.players;
    let unknown: Vec<String> = wanted
        .iter()
        .filter(|identifier| !known.contains_key(*identifier))
        .filter_map(|identifier| identifier.strip_prefix(PREFIX))
        .take(MOST_UNKNOWN)
        .map(ToString::to_string)
        .collect();
    if unknown.is_empty() || !sync::is_signed_in() {
        give_players(env, &wanted, handler);
        return;
    }
    let handler = copy_block(env, handler);
    callbacks::in_background(
        env,
        move || -> Vec<Player> {
            unknown.iter().filter_map(|id| players::find(id).ok()).collect()
        },
        move |env, found| {
            for player in found.into_iter().flatten() {
                object(env, &Some(player));
            }
            give_players(env, &wanted, handler);
            release_block(env, handler);
        },
    );
}

- (())dealloc {
    let &GKPlayerHostObject { player_id, alias, .. } = env.objc.borrow(this);
    release(env, player_id);
    release(env, alias);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)playerID {
    env.objc.borrow::<GKPlayerHostObject>(this).player_id
}
- (id)alias {
    env.objc.borrow::<GKPlayerHostObject>(this).alias
}
- (id)displayName {
    msg![env; this alias]
}
- (bool)isFriend {
    // See -[GKLocalPlayer loadFriendsWithCompletionHandler:].
    let local: id = msg_class![env; GKLocalPlayer localPlayer];
    this != local
}

- (())loadPhotoForSize:(NSInteger)_size // GKPhotoSize
 withCompletionHandler:(id)handler { // UIImage*, NSError*
    let local: id = msg_class![env; GKLocalPlayer localPlayer];
    let player = if this == local {
        let alias: id = msg![env; this alias];
        let name = ns_string::to_rust_string(env, alias).into_owned();
        Player { name, ..Default::default() }
    } else {
        env.objc.borrow::<GKPlayerHostObject>(this).player.clone()
    };
    let is_me = this == local && sync::is_signed_in();
    let handler = copy_block(env, handler);
    callbacks::in_background(
        env,
        move || {
            // Only the server knows which picture the own one is.
            let me = if is_me { players::me() } else { None };
            players::portrait(&me.unwrap_or(player))
        },
        move |env, photo| {
            let mut image = nil;
            if let Some((side, pixels)) = photo {
                let photo = Image::from_pixels(side, side, pixels);
                let photo = cg_image::from_image(env, photo);
                image = msg_class![env; UIImage imageWithCGImage:photo];
                cg_image::CGImageRelease(env, photo);
            }
            call_later(env, handler, [image, nil, nil]);
            release_block(env, handler);
        },
    );
}

- (id)description {
    let player_id: id = msg![env; this playerID];
    let player_id = ns_string::to_rust_string(env, player_id);
    let text = format!("<GKPlayer: playerID={player_id}>");
    let text = ns_string::from_rust_string(env, text);
    autorelease(env, text)
}

@end

};

/// The `playerID` of a player.
pub fn identifier(player: &Option<Player>) -> String {
    match player {
        Some(player) => format!("{PREFIX}{}", player.id),
        None => gk_local_player::IDENTIFIER.to_string(),
    }
}

/// The `GKPlayer*` for a player, or the local one. It isn't the caller's.
pub fn object(env: &mut Environment, player: &Option<Player>) -> id {
    let Some(player) = player else {
        return msg_class![env; GKLocalPlayer localPlayer];
    };
    let identifier = identifier(&Some(player.clone()));
    let known = env
        .framework_state
        .game_kit
        .players
        .players
        .get(&identifier);
    let object: id = match known {
        Some(&object) => object,
        None => {
            let object: id = msg_class![env; GKPlayer alloc];
            let object: id = msg![env; object init];
            let player_id = ns_string::from_rust_string(env, identifier.clone());
            env.objc.borrow_mut::<GKPlayerHostObject>(object).player_id = player_id;
            let state = &mut env.framework_state.game_kit.players;
            state.players.insert(identifier, object);
            object
        }
    };
    // The name and the picture can be new.
    if env.objc.borrow::<GKPlayerHostObject>(object).player != *player {
        let alias = ns_string::from_rust_string(env, player.name.clone());
        let host = env.objc.borrow_mut::<GKPlayerHostObject>(object);
        host.player = player.clone();
        let old = std::mem::replace(&mut host.alias, alias);
        autorelease(env, old);
    }
    object
}

/// The `GKPlayer*` with a `playerID` from this device, or `nil`.
pub fn known(env: &mut Environment, player_id: id) -> id {
    if player_id == nil {
        return nil;
    }
    let identifier = ns_string::to_rust_string(env, player_id);
    if identifier == gk_local_player::IDENTIFIER {
        return msg_class![env; GKLocalPlayer localPlayer];
    }
    let players = &env.framework_state.game_kit.players.players;
    players.get(&*identifier).copied().unwrap_or(nil)
}

/// Calls a handler with those players that exist.
fn give_players(env: &mut Environment, identifiers: &[String], handler: id) {
    let mut found = Vec::new();
    for identifier in identifiers {
        let player_id = ns_string::from_rust_string(env, identifier.clone());
        let player = known(env, player_id);
        release(env, player_id);
        if player != nil {
            retain(env, player);
            found.push(player);
        }
    }
    let found = ns_array::from_vec(env, found);
    autorelease(env, found);
    call_later(env, handler, [found, nil, nil]);
}
