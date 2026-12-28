/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The Media Player framework.

mod media_entity;
mod media_item_collection;
mod media_library;
mod media_picker_controller;
mod media_playlist;
mod media_query;
pub mod mf_mail_compose_view_controller;
mod movie_player;
pub(crate) mod movie_video;
mod mp_volume_view;
mod music_player;

pub const DYLIB: crate::dyld::HostDylib = crate::dyld::HostDylib {
    path: "/System/Library/Frameworks/MediaPlayer.framework/MediaPlayer",
    aliases: &[],
    class_exports: &[
        movie_player::CLASSES,
        music_player::CLASSES,
        media_entity::CLASSES,
        media_item_collection::CLASSES,
        media_library::CLASSES,
        media_picker_controller::CLASSES,
        media_playlist::CLASSES,
        media_query::CLASSES,
        mp_volume_view::CLASSES,
        mf_mail_compose_view_controller::CLASSES,
    ],
    constant_exports: &[
        movie_player::CONSTANTS,
        music_player::CONSTANTS,
        media_library::CONSTANTS,
        media_playlist::CONSTANTS,
    ],
    function_exports: &[mp_volume_view::FUNCTIONS],
};

#[derive(Default)]
pub struct State {
    volume_panel: Option<crate::objc::id>,
    movie_player: movie_player::State,
    system_player: Option<crate::objc::id>,
    application_player: Option<crate::objc::id>,
    library: Option<crate::objc::id>,
}

/// For use by `NSRunLoop`: check media players' status, send notifications if
/// necessary.
pub fn handle_players(env: &mut crate::Environment) {
    movie_player::handle_players(env);
    crate::frameworks::avfoundation::handle_players(env);
}

pub fn has_active_video(env: &mut crate::Environment) -> bool {
    movie_player::has_active_video(env) || crate::frameworks::avfoundation::has_active_video(env)
}

pub(crate) use movie_video::mp4_duration;
