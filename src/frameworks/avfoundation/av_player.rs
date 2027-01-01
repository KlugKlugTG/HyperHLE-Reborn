/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! AVFoundation video playback classes: `AVAsset` / `AVURLAsset`,
//! `AVPlayerItem`, `AVPlayer` and `AVPlayerLayer`.
//!
//! AVPlayer shares demuxing and H.264 and MPEG-4 Visual decoding with
//! MPMoviePlayerController. AVPlayerLayer presents the decoded frames
//! through its Core Animation backing store.

use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::{ns_string, ns_url, NSUInteger};
use super::av_capture::{
    AVLayerVideoGravityResize, AVLayerVideoGravityResizeAspect, AVLayerVideoGravityResizeAspectFill,
};
use crate::frameworks::core_animation::ca_layer::{
    contents_rect_for_gravity, kCAGravityResize, kCAGravityResizeAspect,
    kCAGravityResizeAspectFill,
};
use crate::frameworks::media_player::movie_video::{
    media_tracks, MovieMediaTrackInfo, MovieMediaType, MovieVideo, MovieVideoInfo,
};
use crate::frameworks::media_toolbox::CMTime;
use crate::mem::MutPtr;
use crate::objc::{
    autorelease, id, msg, msg_class, msg_super, nil, objc_classes, release, retain, ClassExports,
    HostObject, NSZonePtr,
};
use crate::Environment;
use std::time::Instant;

#[derive(Default)]
struct AVAssetHostObject {
    url: id,
    duration: CMTime,
    video_info: Option<MovieVideoInfo>,
    tracks: Vec<MovieMediaTrackInfo>,
}
impl HostObject for AVAssetHostObject {}

struct AVAssetTrackHostObject {
    asset: id,
    track_id: u32,
    media_type: MovieMediaType,
}

impl Default for AVAssetTrackHostObject {
    fn default() -> Self {
        Self {
            asset: nil,
            track_id: 0,
            media_type: MovieMediaType::Audio,
        }
    }
}
impl HostObject for AVAssetTrackHostObject {}

#[derive(Default)]
struct AVAudioMixHostObject {
    input_parameters: id,
}
impl HostObject for AVAudioMixHostObject {}

struct AVAudioMixInputParametersHostObject {
    track: id,
    volume: f32,
}

impl Default for AVAudioMixInputParametersHostObject {
    fn default() -> Self {
        Self {
            track: nil,
            volume: 1.0,
        }
    }
}
impl HostObject for AVAudioMixInputParametersHostObject {}

const AVPlayerItemStatusUnknown: i32 = 0;
const AVPlayerItemStatusReadyToPlay: i32 = 1;
const AVPlayerItemStatusFailed: i32 = 2;

#[derive(Default)]
struct AVPlayerItemHostObject {
    asset: id,
    audio_mix: id,
    current_time: CMTime,
    duration: CMTime,
    status: i32,
    preparing: bool,
}
impl HostObject for AVPlayerItemHostObject {}

struct AVPlayerHostObject {
    current_item: id,
    rate: f32,
    muted: bool,
    volume: f32,
}

impl Default for AVPlayerHostObject {
    fn default() -> Self {
        Self {
            current_item: nil,
            rate: 0.0,
            muted: false,
            volume: 1.0,
        }
    }
}

impl HostObject for AVPlayerHostObject {}

pub(crate) struct Playback {
    item: id,
    video: Option<MovieVideo>,
    audio_player: id,
    offset: f64,
    started_at: Option<Instant>,
    duration: f64,
}

impl Playback {
    fn current_time(&self, rate: f32) -> f64 {
        let elapsed = self
            .started_at
            .map_or(0.0, |started| started.elapsed().as_secs_f64());
        (self.offset + elapsed * f64::from(rate)).clamp(0.0, self.duration)
    }
}

fn finish_notification(env: &mut Environment, item: id) {
    let name = ns_string::get_static_str(env, "AVPlayerItemDidPlayToEndTimeNotification");
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    () = msg![env; center postNotificationName:name object:item];
}

fn stop_playback(env: &mut Environment, player: id) {
    let playback = env
        .framework_state
        .avfoundation
        .av_player_playbacks
        .remove(&player);
    if let Some(playback) = playback {
        if playback.audio_player != nil {
            let audio_player = playback.audio_player;
            () = msg![env; audio_player stop];
            release(env, audio_player);
        }
    }
}

fn player_item_url(env: &Environment, item: id) -> id {
    if item == nil {
        return nil;
    }
    let asset = env.objc.borrow::<AVPlayerItemHostObject>(item).asset;
    if asset == nil {
        return nil;
    }
    env.objc.borrow::<AVAssetHostObject>(asset).url
}

fn asset_tracks(
    env: &mut Environment,
    asset: id,
    media_type_filter: Option<MovieMediaType>,
) -> id {
    let tracks = env.objc.borrow::<AVAssetHostObject>(asset).tracks.clone();
    let result: id = msg_class![env; NSMutableArray array];
    for track_info in tracks {
        if media_type_filter.is_some_and(|media_type| media_type != track_info.media_type) {
            continue;
        }
        let media_type = match track_info.media_type {
            MovieMediaType::Audio => ns_string::get_static_str(env, "soun"),
            MovieMediaType::Video => ns_string::get_static_str(env, "vide"),
        };
        let track_id = track_info.track_id;
        let track: id = msg_class![env; AVAssetTrack alloc];
        let track: id = msg![env; track initWithAsset:asset trackID:track_id mediaType:media_type];
        if track != nil {
            () = msg![env; result addObject:track];
            release(env, track);
        }
    }
    result
}

// Host-loaded movies already own their bytes. Staging them in guest
// memory and copying them into NSData costs two movie-sized allocations
// against the guest heap limit before the decoder copies them back.
pub(crate) fn make_audio_player(env: &mut Environment, bytes: Vec<u8>) -> id {
    let player: id = msg_class![env; AVAudioPlayer alloc];
    super::av_audio_player::init_with_audio_bytes(env, player, bytes, MutPtr::null())
}

fn probe_audio_duration(bytes: &[u8]) -> Option<f64> {
    let file = crate::audio::AudioFile::read_from_vec(bytes.to_vec()).ok()?;
    let desc = file.audio_description();
    if desc.sample_rate <= 0.0 || desc.frames_per_packet == 0 {
        return None;
    }
    let total_frames = file.packet_count() * u64::from(desc.frames_per_packet);
    let secs = total_frames as f64 / desc.sample_rate;
    (secs.is_finite() && secs > 0.0).then_some(secs)
}

fn effective_audio_volume(env: &mut Environment, item: id, volume: f32, muted: bool) -> f32 {
    if muted {
        return 0.0;
    }
    if item == nil {
        return volume;
    }
    let audio_mix = env.objc.borrow::<AVPlayerItemHostObject>(item).audio_mix;
    if audio_mix == nil {
        return volume;
    }
    let parameters = env
        .objc
        .borrow::<AVAudioMixHostObject>(audio_mix)
        .input_parameters;
    if parameters == nil {
        return volume;
    }
    let count: NSUInteger = msg![env; parameters count];
    if count == 0 {
        return volume;
    }
    let input_parameters: id = msg![env; parameters objectAtIndex:0u32];
    if input_parameters == nil {
        return volume;
    }
    let mix_volume = env
        .objc
        .borrow::<AVAudioMixInputParametersHostObject>(input_parameters)
        .volume;
    if mix_volume.is_finite() {
        volume * mix_volume.clamp(0.0, 1.0)
    } else {
        volume
    }
}

fn start_audio(
    env: &mut Environment,
    audio_player: id,
    item: id,
    position: f64,
    volume: f32,
    muted: bool,
) {
    if audio_player == nil {
        return;
    }
    let volume = effective_audio_volume(env, item, volume, muted);
    () = msg![env; audio_player setVolume:volume];
    // Set the packet cursor before play() primes the audio queue.
    () = msg![env; audio_player setCurrentTime:position];
    let _started: bool = msg![env; audio_player play];
}

fn start_playback(env: &mut Environment, player: id) -> bool {
    let item = env.objc.borrow::<AVPlayerHostObject>(player).current_item;
    if item == nil {
        return false;
    }
    let existing = env
        .framework_state
        .avfoundation
        .av_player_playbacks
        .get_mut(&player)
        .and_then(|playback| {
            if playback.item == item {
                Some((playback.audio_player, playback.started_at.is_some()))
            } else {
                None
            }
        });
    if let Some((audio_player, already_playing)) = existing {
        if already_playing { return true; }
        // Resume the buffered audio instead of rewinding its packet cursor.
        if audio_player != nil {
            let _started: bool = msg![env; audio_player play];
        }
        if let Some(playback) = env.framework_state.avfoundation.av_player_playbacks.get_mut(&player) {
            playback.started_at = Some(Instant::now());
        }
        return true;
    }
    stop_playback(env, player);

    let url = player_item_url(env, item);
    if url == nil {
        return false;
    }
    let path = ns_url::to_rust_path(env, url);
    let Ok(bytes) = env.fs.read(&path) else {
        log!("AVPlayer: couldn't read media at {:?}", path.as_str());
        return false;
    };
    if env.options.skip_movie_player && media_tracks(&bytes).iter().any(|track| track.media_type == MovieMediaType::Video) {
        // Preserve the usual end-of-item event, without opening either the
        // video decoder or the movie's audio track. Audio-only AVPlayer
        // items (music, effects) are not skipped.
        let duration = crate::frameworks::media_player::mp4_duration(&bytes)
            .filter(|duration| duration.is_finite() && *duration > 0.0)
            .unwrap_or(0.1);
        env.objc.borrow_mut::<AVPlayerItemHostObject>(item).duration = CMTime::from_seconds_f64(duration);
        env.framework_state.avfoundation.av_player_playbacks.insert(player, Playback {
            item, video: None, audio_player: nil, offset: duration,
            started_at: Some(Instant::now()), duration,
        });
        log_dbg!("AVPlayer: video skipped, scheduling normal end-of-item notification");
        return true;
    }
    let video = MovieVideo::start(&bytes, false);
    let mut duration = crate::frameworks::media_player::mp4_duration(&bytes)
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .or_else(|| probe_audio_duration(&bytes))
        .unwrap_or_else(|| {
            env.objc
                .borrow::<AVPlayerItemHostObject>(item)
                .duration
                .as_seconds()
        });
    let audio_player = make_audio_player(env, bytes);
    if video.is_none() && audio_player == nil {
        log!(
            "AVPlayer: media at {:?} has no supported video or audio track",
            path.as_str()
        );
        return false;
    }
    if (!duration.is_finite() || duration <= 0.0) && audio_player != nil {
        duration = msg![env; audio_player duration];
    }
    if !duration.is_finite() || duration <= 0.0 {
        if audio_player != nil {
            () = msg![env; audio_player stop];
            release(env, audio_player);
        }
        return false;
    }
    let (volume, muted) = {
        let host = env.objc.borrow::<AVPlayerHostObject>(player);
        (host.volume, host.muted)
    };
    let mut offset = env
        .objc
        .borrow::<AVPlayerItemHostObject>(item)
        .current_time
        .as_seconds();
    if !offset.is_finite() || offset < 0.0 || offset >= duration {
        offset = 0.0;
    }
    env.objc.borrow_mut::<AVPlayerItemHostObject>(item).duration =
        CMTime::from_seconds_f64(duration);
    env.objc
        .borrow_mut::<AVPlayerItemHostObject>(item)
        .current_time = CMTime::from_seconds_f64(offset);
    log_once!(
        "AVPlayer started playback ({})",
        if video.is_some() {
            "video+audio"
        } else {
            "audio-only"
        }
    );
    env.framework_state.avfoundation.av_player_playbacks.insert(
        player,
        Playback {
            item,
            video,
            audio_player,
            offset,
            started_at: Some(Instant::now()),
            duration,
        },
    );
    start_audio(env, audio_player, item, offset, volume, muted);
    if let Some(playback) = env.framework_state.avfoundation.av_player_playbacks.get_mut(&player) {
        playback.started_at = Some(Instant::now());
    }
    true
}

fn pause_playback(env: &mut Environment, player: id) {
    let rate = env.objc.borrow::<AVPlayerHostObject>(player).rate;
    let (item, audio_player, position) = {
        let Some(playback) = env
            .framework_state
            .avfoundation
            .av_player_playbacks
            .get_mut(&player)
        else {
            return;
        };
        let position = playback.current_time(rate);
        playback.offset = position;
        playback.started_at = None;
        (playback.item, playback.audio_player, position)
    };
    env.objc
        .borrow_mut::<AVPlayerItemHostObject>(item)
        .current_time = CMTime::from_seconds_f64(position);
    if audio_player != nil {
        () = msg![env; audio_player pause];
    }
}

pub(crate) fn has_active_video(env: &mut Environment) -> bool {
    env.framework_state
        .avfoundation
        .av_player_playbacks
        .values()
        .any(|playback| playback.video.is_some() && playback.started_at.is_some())
}

fn prepare_item(env: &mut Environment, item: id) {
    if item == nil {
        return;
    }
    let host = env.objc.borrow_mut::<AVPlayerItemHostObject>(item);
    if host.preparing || host.status != AVPlayerItemStatusUnknown {
        return;
    }
    host.preparing = true;
    // Notify on the main run loop after the caller has installed its player.
    retain(env, item);
    env.framework_state
        .avfoundation
        .av_player_preparing_items
        .push(item);
}

fn finish_item_preparations(env: &mut Environment) {
    let items = std::mem::take(&mut env.framework_state.avfoundation.av_player_preparing_items);
    for item in items {
        let asset = env.objc.borrow::<AVPlayerItemHostObject>(item).asset;
        let playable = asset != nil && {
            let host = env.objc.borrow::<AVAssetHostObject>(asset);
            !host.tracks.is_empty() || host.duration.as_seconds() > 0.0
        };
        let status_key = ns_string::get_static_str(env, "status");
        () = msg![env; item willChangeValueForKey:status_key];
        let host = env.objc.borrow_mut::<AVPlayerItemHostObject>(item);
        host.status = if playable {
            AVPlayerItemStatusReadyToPlay
        } else {
            AVPlayerItemStatusFailed
        };
        host.preparing = false;
        () = msg![env; item didChangeValueForKey:status_key];
        release(env, item);
    }
}

pub(crate) fn handle_players(env: &mut Environment) {
    finish_item_preparations(env);
    let players: Vec<id> = env
        .framework_state
        .avfoundation
        .av_player_playbacks
        .keys()
        .copied()
        .collect();
    for player in players {
        let rate = env.objc.borrow::<AVPlayerHostObject>(player).rate;
        let (item, position, duration, frame) = {
            let Some(playback) = env
                .framework_state
                .avfoundation
                .av_player_playbacks
                .get_mut(&player)
            else {
                continue;
            };
            let position = playback.current_time(rate);
            let frame = playback
                .video
                .as_mut()
                .and_then(|video| video.take_frame(position));
            (playback.item, position, playback.duration, frame)
        };
        env.objc
            .borrow_mut::<AVPlayerItemHostObject>(item)
            .current_time = CMTime::from_seconds_f64(position);
        if let Some(frame) = frame {
            let layers: Vec<id> = env
                .framework_state
                .avfoundation
                .av_player_layer_players
                .iter()
                .filter_map(|(layer, candidate)| (*candidate == player).then_some(*layer))
                .collect();
            for layer in layers {
                let newly_ready = env
                    .framework_state
                    .avfoundation
                    .av_player_layers_ready
                    .insert(layer);
                if newly_ready {
                    let key = ns_string::get_static_str(env, "readyForDisplay");
                    () = msg![env; layer willChangeValueForKey:key];
                }
                crate::frameworks::core_animation::ca_eagl_layer::present_pixels(
                    env,
                    layer,
                    frame.rgba.clone(),
                    frame.width,
                    frame.height,
                );
                if newly_ready {
                    let key = ns_string::get_static_str(env, "readyForDisplay");
                    () = msg![env; layer didChangeValueForKey:key];
                }
            }
        }
        if rate > 0.0 && position >= duration {
            stop_playback(env, player);
            env.objc.borrow_mut::<AVPlayerHostObject>(player).rate = 0.0;
            env.objc
                .borrow_mut::<AVPlayerItemHostObject>(item)
                .current_time = CMTime::from_seconds_f64(duration);
            finish_notification(env, item);
        }
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// ===========================================================================
// AVAsset / AVURLAsset
// ===========================================================================

@implementation AVAsset: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::new(AVAssetHostObject::default());
    env.objc.alloc_object(this, host, &mut env.mem)
}

- (())dealloc {
    let url = env.objc.borrow::<AVAssetHostObject>(this).url;
    release(env, url);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)tracks {
    asset_tracks(env, this, None)
}
- (id)commonMetadata {
    msg_class![env; NSArray array]
}
- (CMTime)duration {
    env.objc.borrow::<AVAssetHostObject>(this).duration
}
- (bool)isPlayable { true }
- (bool)isReadable { true }
- (bool)isExportable { false }
- (bool)hasProtectedContent { false }

- (id)tracksWithMediaType:(id)media_type {
    match ns_string::to_rust_string(env, media_type).as_ref() {
        "vide" => asset_tracks(env, this, Some(MovieMediaType::Video)),
        "soun" => asset_tracks(env, this, Some(MovieMediaType::Audio)),
        _ => msg_class![env; NSArray array],
    }
}

- (id)tracksWithMediaCharacteristic:(id)characteristic {
    match ns_string::to_rust_string(env, characteristic).as_ref() {
        "public.visual" => asset_tracks(env, this, Some(MovieMediaType::Video)),
        "public.audible" => asset_tracks(env, this, Some(MovieMediaType::Audio)),
        _ => msg_class![env; NSArray array],
    }
}

- (())loadValuesAsynchronouslyForKeys:(id)_keys
                    completionHandler:(id)handler {
    // Report completion immediately so apps that gate startup on the
    // callback don't wait forever.
    if handler != nil {
        () = msg![env; handler invoke];
    }
}

- (i32)statusOfValueForKey:(id)_key error:(crate::mem::MutPtr<id>)_error {
    // AVKeyValueStatusLoaded = 2
    2
}

@end

@implementation AVURLAsset: AVAsset

+ (id)URLAssetWithURL:(id)url options:(id)_options { // NSURL*, NSDictionary*
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithURL:url options:_options];
    autorelease(env, new)
}

- (id)initWithURL:(id)url options:(id)_options {
    let this: id = msg_super![env; this init];
    if url != nil {
        retain(env, url);
    }
    let (duration, video_info, tracks) = if url != nil {
        let path = ns_url::to_rust_path(env, url);
        match env.fs.read(&path) {
            Ok(bytes) => {
                let audio_secs = probe_audio_duration(&bytes);
                let duration = crate::frameworks::media_player::mp4_duration(&bytes)
                    .filter(|duration| duration.is_finite() && *duration > 0.0)
                    .or(audio_secs)
                    .map(CMTime::from_seconds_f64)
                    .unwrap_or_default();
                let mut tracks = media_tracks(&bytes);
                if tracks.is_empty() && audio_secs.is_some() {
                    tracks.push(MovieMediaTrackInfo {
                        track_id: 1,
                        media_type: MovieMediaType::Audio,
                    });
                }
                (duration, MovieVideo::probe(&bytes), tracks)
            }
            Err(_) => (CMTime::default(), None, Vec::new()),
        }
    } else {
        (CMTime::default(), None, Vec::new())
    };
    let host = env.objc.borrow_mut::<AVAssetHostObject>(this);
    host.url = url;
    host.duration = duration;
    host.video_info = video_info;
    host.tracks = tracks;
    this
}

- (id)URL {
    env.objc.borrow::<AVAssetHostObject>(this).url
}

@end

@implementation AVAssetTrack: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::new(AVAssetTrackHostObject::default());
    env.objc.alloc_object(this, host, &mut env.mem)
}

- (id)initWithAsset:(id)asset trackID:(u32)track_id mediaType:(id)media_type {
    let this: id = msg_super![env; this init];
    if asset != nil {
        retain(env, asset);
    }
    let media_type = match ns_string::to_rust_string(env, media_type).as_ref() {
        "vide" => MovieMediaType::Video,
        _ => MovieMediaType::Audio,
    };
    let host = env.objc.borrow_mut::<AVAssetTrackHostObject>(this);
    host.asset = asset;
    host.track_id = track_id;
    host.media_type = media_type;
    this
}

- (())dealloc {
    let asset = env.objc.borrow::<AVAssetTrackHostObject>(this).asset;
    release(env, asset);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)asset {
    env.objc.borrow::<AVAssetTrackHostObject>(this).asset
}
- (u32)trackID {
    env.objc.borrow::<AVAssetTrackHostObject>(this).track_id
}
- (id)mediaType {
    let media_type = env.objc.borrow::<AVAssetTrackHostObject>(this).media_type;
    let media_type = match media_type {
        MovieMediaType::Audio => "soun",
        MovieMediaType::Video => "vide",
    };
    ns_string::get_static_str(env, media_type)
}
- (CGSize)naturalSize {
    let host = env.objc.borrow::<AVAssetTrackHostObject>(this);
    if host.media_type == MovieMediaType::Video && host.asset != nil {
        if let Some(video) = env.objc.borrow::<AVAssetHostObject>(host.asset).video_info {
            return CGSize {
                width: video.width as f32,
                height: video.height as f32,
            };
        }
    }
    CGSize::default()
}
- (CMTime)duration {
    let asset = env.objc.borrow::<AVAssetTrackHostObject>(this).asset;
    if asset == nil {
        CMTime::default()
    } else {
        env.objc.borrow::<AVAssetHostObject>(asset).duration
    }
}
- (bool)isPlayable { true }
- (bool)isEnabled { true }

@end

@implementation AVMutableAudioMixInputParameters: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::new(AVAudioMixInputParametersHostObject::default());
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (id)audioMixInputParametersWithTrack:(id)track {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithTrack:track];
    autorelease(env, new)
}

- (id)initWithTrack:(id)track {
    let this: id = msg_super![env; this init];
    if track != nil {
        retain(env, track);
    }
    env.objc.borrow_mut::<AVAudioMixInputParametersHostObject>(this).track = track;
    this
}

- (())dealloc {
    let track = env
        .objc
        .borrow::<AVAudioMixInputParametersHostObject>(this)
        .track;
    release(env, track);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)track {
    env.objc.borrow::<AVAudioMixInputParametersHostObject>(this).track
}
- (i32)trackID {
    let track = env.objc.borrow::<AVAudioMixInputParametersHostObject>(this).track;
    if track == nil {
        0
    } else {
        let track_id: u32 = msg![env; track trackID];
        track_id as i32
    }
}
- (())setVolume:(f32)volume atTime:(CMTime)_time {
    env.objc
        .borrow_mut::<AVAudioMixInputParametersHostObject>(this)
        .volume = if volume.is_finite() {
        volume.clamp(0.0, 1.0)
    } else {
        1.0
    };
}

@end

@implementation AVMutableAudioMix: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::new(AVAudioMixHostObject::default());
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (id)audioMix {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new init];
    autorelease(env, new)
}

- (())dealloc {
    let input_parameters = env.objc.borrow::<AVAudioMixHostObject>(this).input_parameters;
    release(env, input_parameters);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)inputParameters {
    env.objc
        .borrow::<AVAudioMixHostObject>(this)
        .input_parameters
}
- (())setInputParameters:(id)input_parameters {
    let old = env.objc.borrow::<AVAudioMixHostObject>(this).input_parameters;
    if old == input_parameters {
        return;
    }
    if input_parameters != nil {
        retain(env, input_parameters);
    }
    release(env, old);
    env.objc
        .borrow_mut::<AVAudioMixHostObject>(this)
        .input_parameters = input_parameters;
}

@end


// ===========================================================================
// AVPlayerItem
// ===========================================================================

@implementation AVPlayerItem: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::new(AVPlayerItemHostObject::default());
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (id)playerItemWithAsset:(id)asset {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithAsset:asset];
    autorelease(env, new)
}

+ (id)playerItemWithURL:(id)url {
    let asset: id = msg_class![env; AVURLAsset URLAssetWithURL:url options:nil];
    msg![env; this playerItemWithAsset:asset]
}

- (id)initWithAsset:(id)asset {
    if asset != nil {
        retain(env, asset);
    }
    let duration = if asset == nil {
        CMTime::default()
    } else {
        env.objc.borrow::<AVAssetHostObject>(asset).duration
    };
    let host = env.objc.borrow_mut::<AVPlayerItemHostObject>(this);
    host.asset = asset;
    host.duration = duration;
    host.current_time = CMTime::from_seconds_f64(0.0);
    this
}

- (id)initWithURL:(id)url {
    let asset: id = msg_class![env; AVURLAsset URLAssetWithURL:url options:nil];
    msg![env; this initWithAsset:asset]
}

- (())dealloc {
    let (asset, audio_mix) = {
        let host = env.objc.borrow::<AVPlayerItemHostObject>(this);
        (host.asset, host.audio_mix)
    };
    release(env, asset);
    release(env, audio_mix);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)asset {
    env.objc.borrow::<AVPlayerItemHostObject>(this).asset
}

- (CMTime)currentTime {
    env.objc.borrow::<AVPlayerItemHostObject>(this).current_time
}

- (CMTime)duration {
    env.objc.borrow::<AVPlayerItemHostObject>(this).duration
}

- (())seekToTime:(CMTime)time {
    env.objc.borrow_mut::<AVPlayerItemHostObject>(this).current_time = time;
}

- (())addObserver:(id)observer forKeyPath:(id)key_path options:(u32)options context:(id)context {
    () = msg_super![env; this addObserver:observer forKeyPath:key_path options:options context:context];
}

- (i32)status {
    env.objc.borrow::<AVPlayerItemHostObject>(this).status
}

- (id)valueForKey:(id)key {
    if ns_string::to_rust_string(env, key) == "status" {
        let status = env.objc.borrow::<AVPlayerItemHostObject>(this).status;
        return msg_class![env; NSNumber numberWithInt:status];
    }
    msg_super![env; this valueForKey:key]
}

- (id)tracks {
    let asset = env.objc.borrow::<AVPlayerItemHostObject>(this).asset;
    if asset == nil {
        msg_class![env; NSArray array]
    } else {
        asset_tracks(env, asset, None)
    }
}

- (id)audioMix {
    env.objc.borrow::<AVPlayerItemHostObject>(this).audio_mix
}

- (())setAudioMix:(id)audio_mix {
    let old = env.objc.borrow::<AVPlayerItemHostObject>(this).audio_mix;
    if old == audio_mix {
        return;
    }
    if audio_mix != nil {
        retain(env, audio_mix);
    }
    release(env, old);
    env.objc.borrow_mut::<AVPlayerItemHostObject>(this).audio_mix = audio_mix;
}

- (())addOutput:(id)_output {}
- (())removeOutput:(id)_output {}

@end

// ===========================================================================
// AVPlayer
// ===========================================================================

@implementation AVPlayer: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host = Box::new(AVPlayerHostObject::default());
    env.objc.alloc_object(this, host, &mut env.mem)
}

+ (id)playerWithPlayerItem:(id)item {
    let new: id = msg![env; this alloc];
    let new: id = msg![env; new initWithPlayerItem:item];
    autorelease(env, new)
}

+ (id)playerWithURL:(id)url {
    let item: id = msg_class![env; AVPlayerItem playerItemWithURL:url];
    msg![env; this playerWithPlayerItem:item]
}

- (id)initWithPlayerItem:(id)item {
    if item != nil {
        retain(env, item);
    }
    env.objc.borrow_mut::<AVPlayerHostObject>(this).current_item = item;
    prepare_item(env, item);
    this
}

- (id)initWithURL:(id)url {
    let item: id = msg_class![env; AVPlayerItem playerItemWithURL:url];
    msg![env; this initWithPlayerItem:item]
}

- (())dealloc {
    stop_playback(env, this);
    let item = env.objc.borrow::<AVPlayerHostObject>(this).current_item;
    release(env, item);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (id)currentItem {
    env.objc.borrow::<AVPlayerHostObject>(this).current_item
}

- (CMTime)currentTime {
    if let Some(playback) = env
        .framework_state
        .avfoundation
        .av_player_playbacks
        .get(&this)
    {
        let rate = env.objc.borrow::<AVPlayerHostObject>(this).rate;
        return CMTime::from_seconds_f64(playback.current_time(rate));
    }
    let item = env.objc.borrow::<AVPlayerHostObject>(this).current_item;
    if item == nil {
        CMTime::default()
    } else {
        env.objc.borrow::<AVPlayerItemHostObject>(item).current_time
    }
}

- (())seekToTime:(CMTime)time {
    let item = env.objc.borrow::<AVPlayerHostObject>(this).current_item;
    if item == nil {
        return;
    }
    let duration = env
        .objc
        .borrow::<AVPlayerItemHostObject>(item)
        .duration
        .as_seconds();
    let requested = time.as_seconds();
    let position = if requested.is_finite() && requested >= 0.0 {
        if duration.is_finite() && duration > 0.0 {
            requested.min(duration)
        } else {
            requested
        }
    } else {
        0.0
    };
    let rate = env.objc.borrow::<AVPlayerHostObject>(this).rate;
    let (audio_player, restart_video) = if let Some(playback) = env
        .framework_state.avfoundation.av_player_playbacks.get_mut(&this)
    {
        let backwards = position + 0.01 < playback.current_time(rate);
        let restart_video = backwards && playback.video.is_some();
        if restart_video { playback.video = None; }
        playback.offset = position;
        playback.started_at = None;
        (playback.audio_player, restart_video)
    } else {
        (nil, false)
    };
    if restart_video {
        let url = player_item_url(env, item);
        if url != nil {
            let path = ns_url::to_rust_path(env, url);
            if let Ok(bytes) = env.fs.read(&path) {
                let video = MovieVideo::start(&bytes, false);
                if let Some(playback) = env.framework_state.avfoundation.av_player_playbacks.get_mut(&this) {
                    playback.video = video;
                }
            }
        }
    }
    if audio_player != nil {
        () = msg![env; audio_player stop];
        () = msg![env; audio_player setCurrentTime:position];
        if rate > 0.0 {
            let _started: bool = msg![env; audio_player play];
        }
    }
    if let Some(playback) = env.framework_state.avfoundation.av_player_playbacks.get_mut(&this) {
        playback.started_at = (rate > 0.0).then(Instant::now);
    }
    env.objc
        .borrow_mut::<AVPlayerItemHostObject>(item)
        .current_time = CMTime::from_seconds_f64(position);
}

- (())replaceCurrentItemWithPlayerItem:(id)item {
    stop_playback(env, this);
    let old = env.objc.borrow::<AVPlayerHostObject>(this).current_item;
    if item != nil {
        retain(env, item);
    }
    release(env, old);
    env.objc.borrow_mut::<AVPlayerHostObject>(this).current_item = item;
    prepare_item(env, item);
}

// AVPlayerStatusReadyToPlay = 1
- (i32)status { 1 }

- (f32)rate {
    env.objc.borrow::<AVPlayerHostObject>(this).rate
}
- (())setRate:(f32)rate {
    let rate = if rate.is_finite() { rate.max(0.0) } else { 0.0 };
    if rate == 0.0 {
        pause_playback(env, this);
        env.objc.borrow_mut::<AVPlayerHostObject>(this).rate = 0.0;
    } else {
        env.objc.borrow_mut::<AVPlayerHostObject>(this).rate = rate;
        if !start_playback(env, this) {
            env.objc.borrow_mut::<AVPlayerHostObject>(this).rate = 0.0;
        }
    }
}

- (())setActionAtItemEnd:(i64)_action {}
- (())setMuted:(bool)muted {
    let (volume, item) = {
        let host = env.objc.borrow_mut::<AVPlayerHostObject>(this);
        host.muted = muted;
        (host.volume, host.current_item)
    };
    let audio_player = env
        .framework_state
        .avfoundation
        .av_player_playbacks
        .get(&this)
        .map_or(nil, |playback| playback.audio_player);
    if audio_player != nil {
        let volume = effective_audio_volume(env, item, volume, muted);
        () = msg![env; audio_player setVolume:volume];
    }
}
- (bool)isMuted { env.objc.borrow::<AVPlayerHostObject>(this).muted }
- (())setVolume:(f32)volume {
    let (volume, muted, item) = {
        let host = env.objc.borrow_mut::<AVPlayerHostObject>(this);
        host.volume = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        (host.volume, host.muted, host.current_item)
    };
    let audio_player = env
        .framework_state
        .avfoundation
        .av_player_playbacks
        .get(&this)
        .map_or(nil, |playback| playback.audio_player);
    if audio_player != nil {
        let volume = effective_audio_volume(env, item, volume, muted);
        () = msg![env; audio_player setVolume:volume];
    }
}
- (f32)volume { env.objc.borrow::<AVPlayerHostObject>(this).volume }

- (())play {
    let item = env.objc.borrow::<AVPlayerHostObject>(this).current_item;
    if item == nil {
        return;
    }
    env.objc.borrow_mut::<AVPlayerHostObject>(this).rate = 1.0;
    if !start_playback(env, this) {
        let selector = env.objc.register_host_selector(
            "_touchHLE_finishPlaybackForItem:".to_string(),
            &mut env.mem,
        );
        () = msg![env; this performSelector:selector withObject:item afterDelay:0.0_f64];
    }
}

- (())_touchHLE_finishPlaybackForItem:(id)item {
    if item == nil {
        return;
    }
    let duration = env.objc.borrow::<AVPlayerItemHostObject>(item).duration;
    env.objc
        .borrow_mut::<AVPlayerItemHostObject>(item)
        .current_time = duration;
    let name = ns_string::get_static_str(env, "AVPlayerItemDidPlayToEndTimeNotification");
    let nc: id = msg_class![env; NSNotificationCenter defaultCenter];
    () = msg![env; nc postNotificationName:name object:item];
}

- (())pause {
    pause_playback(env, this);
    env.objc.borrow_mut::<AVPlayerHostObject>(this).rate = 0.0;
}

@end

// ===========================================================================
// AVPlayerLayer (CALayer subclass)
// ===========================================================================

@implementation AVPlayerLayer: CALayer

+ (id)playerLayerWithPlayer:(id)player {
    let cls: crate::objc::Class =
        env.objc.get_known_class("AVPlayerLayer", &mut env.mem);
    let layer: id = msg![env; cls alloc];
    let layer: id = msg![env; layer init];
    () = msg![env; layer setPlayer:player];
    // Keep the layer black until its first decoded frame is presented.
    let black: id = msg_class![env; UIColor blackColor];
    let cg: id = msg![env; black CGColor];
    () = msg![env; layer setBackgroundColor:cg];
    autorelease(env, layer)
}

- (id)init {
    let this: id = msg_super![env; this init];
    let gravity = ns_string::get_static_str(env, AVLayerVideoGravityResizeAspect);
    () = msg![env; this setVideoGravity:gravity];
    this
}

- (id)player {
    env.framework_state
        .avfoundation
        .av_player_layer_players
        .get(&this)
        .copied()
        .unwrap_or(nil)
}
- (())setPlayer:(id)player {
    let old = env
        .framework_state
        .avfoundation
        .av_player_layer_players
        .get(&this)
        .copied()
        .unwrap_or(nil);
    if player != nil {
        retain(env, player);
    }
    if old != nil {
        release(env, old);
    }
    env.framework_state
        .avfoundation
        .av_player_layers_ready
        .remove(&this);
    if player == nil {
        env.framework_state
            .avfoundation
            .av_player_layer_players
            .remove(&this);
        return;
    }
    env.framework_state
        .avfoundation
        .av_player_layer_players
        .insert(this, player);
}

- (())dealloc {
    let player = env
        .framework_state
        .avfoundation
        .av_player_layer_players
        .remove(&this)
        .unwrap_or(nil);
    env.framework_state
        .avfoundation
        .av_player_layers_ready
        .remove(&this);
    if player != nil {
        release(env, player);
    }
    msg_super![env; this dealloc]
}

// The gravities have the same meaning as those for the contents of layers.
// https://developer.apple.com/documentation/avfoundation/avplayerlayer/videogravity
- (id)videoGravity {
    let gravity: id = msg![env; this contentsGravity];
    let gravity = match ns_string::to_rust_string(env, gravity).as_ref() {
        kCAGravityResize => AVLayerVideoGravityResize,
        kCAGravityResizeAspectFill => AVLayerVideoGravityResizeAspectFill,
        _ => AVLayerVideoGravityResizeAspect,
    };
    ns_string::get_static_str(env, gravity)
}
- (())setVideoGravity:(id)gravity {
    let gravity = match ns_string::to_rust_string(env, gravity).as_ref() {
        AVLayerVideoGravityResize => kCAGravityResize,
        AVLayerVideoGravityResizeAspectFill => kCAGravityResizeAspectFill,
        _ => kCAGravityResizeAspect,
    };
    let gravity = ns_string::get_static_str(env, gravity);
    () = msg![env; this setContentsGravity:gravity];
}

- (bool)isReadyForDisplay {
    env.framework_state
        .avfoundation
        .av_player_layers_ready
        .contains(&this)
}

- (CGRect)videoRect {
    let bounds: CGRect = msg![env; this bounds];
    let player = env
        .framework_state
        .avfoundation
        .av_player_layer_players
        .get(&this)
        .copied()
        .unwrap_or(nil);
    if player == nil {
        return bounds;
    }
    let item = env.objc.borrow::<AVPlayerHostObject>(player).current_item;
    if item == nil {
        return bounds;
    }
    let asset = env.objc.borrow::<AVPlayerItemHostObject>(item).asset;
    if asset == nil {
        return bounds;
    }
    let Some(video) = env.objc.borrow::<AVAssetHostObject>(asset).video_info else {
        return bounds;
    };
    if video.width == 0 || video.height == 0 || bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        return bounds;
    }
    let gravity: id = msg![env; this contentsGravity];
    let gravity = ns_string::to_rust_string(env, gravity);
    let size = CGSize {
        width: video.width as f32,
        height: video.height as f32,
    };
    contents_rect_for_gravity(&gravity, bounds, size)
}

@end

};

#[cfg(test)]
mod tests {
    use super::probe_audio_duration;

    #[test]
    fn probes_wav_audio_duration() {
        // Minimal 1-second 8kHz mono 16-bit PCM WAV (16000 data bytes).
        let data_len: u32 = 16000;
        let mut wav = Vec::with_capacity(44 + data_len as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_len).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&8000u32.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_len.to_le_bytes());
        wav.resize(44 + data_len as usize, 0);

        let secs = probe_audio_duration(&wav).unwrap();
        assert!((secs - 1.0).abs() < 0.01);
        assert!(probe_audio_duration(b"not audio").is_none());
    }
}
