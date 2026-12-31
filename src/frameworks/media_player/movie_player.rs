/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! `MPMoviePlayerController` and `MPMoviePlayerViewController`.
//!
//! `MPMoviePlayerController` decodes H.264 and MPEG-4 Visual movies
//! and presents decoded frames through the Core Animation layer. The
//! controller also reproduces Apple's asynchronous load and playback lifecycle.
//!
//! 1. By default, `initWithContentURL:` starts the legacy asynchronous preload
//!    sequence immediately. Pass `--fix-movie-player` to defer loading
//!    until `prepareToPlay` or `play`, matching the behavior that fixes GTA III.
//! 2. Once the content is determined playable, the player posts
//!    `MPMoviePlayerLoadStateDidChangeNotification`, followed by
//!    `MPMovieNaturalSizeAvailableNotification` and
//!    `MPMovieDurationAvailableNotification`.
//! 3. In legacy mode, `readyForDisplay` also becomes true after metadata loads
//!    when there is no supported video track. With the movie-player fix enabled
//!    it remains false until a decoded video frame is presented; the movie view
//!    stays hidden until then and is not automatically presented fullscreen.
//! 4. For backwards compatibility with apps written against the
//!    `MPMoviePlayerController` introduced in iPhone OS 2 the player also
//!    posts the (now deprecated) `MPMoviePlayerContentPreloadDidFinishNotification`.
//! 5. If `shouldAutoplay` is `YES`, playback transitions to
//!    `MPMoviePlaybackStatePlaying`, posting
//!    `MPMoviePlayerNowPlayingMovieDidChangeNotification` and
//!    `MPMoviePlayerPlaybackStateDidChangeNotification`.
//! 6. Finally `MPMoviePlayerPlaybackDidFinishNotification` is posted with a
//!    `userInfo` dictionary containing
//!    `MPMoviePlayerPlaybackDidFinishReasonUserInfoKey` set to either
//!    `MPMovieFinishReasonPlaybackEnded` (file existed) or
//!    `MPMovieFinishReasonPlaybackError` (file was missing on disk).
//!
//! See:
//! * <https://developer.apple.com/documentation/mediaplayer/mpmoviefinishreason>
//! * <https://developer.apple.com/documentation/mediaplayer/mpmovieloadstate>
//! * <https://developer.apple.com/documentation/mediaplayer/mpmovieplayercontroller>

use super::movie_video::{MovieVideo, MovieVideoInfo};
use crate::dyld::{ConstantExports, HostConstant};
use crate::frameworks::core_animation::ca_layer::{
    kCAGravityCenter, kCAGravityResize, kCAGravityResizeAspect, kCAGravityResizeAspectFill,
};
use crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform;
use crate::frameworks::core_graphics::{CGPoint, CGRect, CGSize};
use crate::frameworks::uikit::ui_application::UIInterfaceOrientation;
use crate::window::DeviceOrientation;
use crate::frameworks::foundation::{ns_string, ns_url, NSInteger, NSUInteger};
use crate::frameworks::uikit::ui_device::UIDeviceOrientation;
use crate::objc::{
    id, msg, msg_class, msg_super, nil, objc_classes, release, retain, ClassExports, HostObject,
    NSZonePtr,
};
use crate::Environment;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// Variants of `MPMoviePlayerController` notifications that we schedule on the
/// run loop. The `id` is the player instance; we keep a +1 retain for each
/// queued entry and release it after posting.
#[derive(Copy, Clone)]
enum PendingNotification {
    LoadStateChange(id),
    NaturalSizeAvailable(id),
    DurationAvailable(id),
    ReadyForDisplayChange(id),
    /// Posted for backwards-compatibility with the original
    /// `MPMoviePlayerController` API.
    ContentPreloadDidFinish(id),
    NowPlayingMovieChange(id),
    PlaybackStateChange(id),
    /// `reason` is one of the `MPMovieFinishReason*` values.
    PlaybackDidFinish {
        player: id,
        reason: NSInteger,
    },
}

impl PendingNotification {
    fn player(&self) -> id {
        match *self {
            PendingNotification::LoadStateChange(p)
            | PendingNotification::NaturalSizeAvailable(p)
            | PendingNotification::DurationAvailable(p)
            | PendingNotification::ReadyForDisplayChange(p)
            | PendingNotification::ContentPreloadDidFinish(p)
            | PendingNotification::NowPlayingMovieChange(p)
            | PendingNotification::PlaybackStateChange(p) => p,
            PendingNotification::PlaybackDidFinish { player, .. } => player,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            PendingNotification::LoadStateChange(_) => MPMoviePlayerLoadStateDidChangeNotification,
            PendingNotification::NaturalSizeAvailable(_) => MPMovieNaturalSizeAvailableNotification,
            PendingNotification::DurationAvailable(_) => MPMovieDurationAvailableNotification,
            PendingNotification::ReadyForDisplayChange(_) => {
                MPMoviePlayerReadyForDisplayDidChangeNotification
            }
            PendingNotification::ContentPreloadDidFinish(_) => {
                MPMoviePlayerContentPreloadDidFinishNotification
            }
            PendingNotification::NowPlayingMovieChange(_) => {
                MPMoviePlayerNowPlayingMovieDidChangeNotification
            }
            PendingNotification::PlaybackStateChange(_) => {
                MPMoviePlayerPlaybackStateDidChangeNotification
            }
            PendingNotification::PlaybackDidFinish { .. } => {
                MPMoviePlayerPlaybackDidFinishNotification
            }
        }
    }
}

#[derive(Default)]
pub struct State {
    /// The currently-active player. Some apps (e.g. NFSU) rely on us holding a
    /// strong reference to keep the player alive between callbacks.
    active_player: Option<id>,
    /// Earliest deadline first, FIFO for ties. Each entry retains its player.
    pending_notifications: VecDeque<(PendingNotification, Instant)>,
    /// Video decoders for players that are currently playing (see
    /// [super::movie_video]).
    videos: HashMap<id, MovieVideo>,
    /// The `MPMoviePlayerController` owned by each live
    /// `MPMoviePlayerViewController` (its `moviePlayer` property). Each value
    /// is retained and released when the view controller is deallocated.
    /// `UIViewController`'s host object is shared with every subclass, so the
    /// link lives here rather than in a host-object field.
    view_controller_players: HashMap<id, id>,
}
impl State {
    fn get(env: &mut Environment) -> &mut Self {
        &mut env.framework_state.media_player.movie_player
    }
}

pub(super) fn has_active_video(env: &mut Environment) -> bool {
    !State::get(env).videos.is_empty()
}

type MPMovieScalingMode = NSInteger;
const MPMovieScalingModeNone: MPMovieScalingMode = 0;
const MPMovieScalingModeAspectFit: MPMovieScalingMode = 1;
const MPMovieScalingModeAspectFill: MPMovieScalingMode = 2;
const MPMovieScalingModeFill: MPMovieScalingMode = 3;
type MPMovieControlStyle = NSInteger;
type MPMovieSourceType = NSInteger;
type MPMovieRepeatMode = NSInteger;
/// `MPMovieRepeatModeOne`: the movie loops until it is stopped.
const MPMovieRepeatModeOne: MPMovieRepeatMode = 1;

type MPMoviePlaybackState = NSInteger;
const MPMoviePlaybackStateStopped: MPMoviePlaybackState = 0;
const MPMoviePlaybackStatePlaying: MPMoviePlaybackState = 1;
const MPMoviePlaybackStatePaused: MPMoviePlaybackState = 2;

/// `MPMovieLoadState` bitmask, matching Apple's `MPMoviePlayerController.h`.
type MPMovieLoadState = NSUInteger;
const MPMovieLoadStateUnknown: MPMovieLoadState = 0;
const MPMovieLoadStatePlayable: MPMovieLoadState = 1 << 0;
const MPMovieLoadStatePlaythroughOK: MPMovieLoadState = 1 << 1;
#[allow(dead_code)]
const MPMovieLoadStateStalled: MPMovieLoadState = 1 << 2;

/// `MPMovieFinishReason` from Apple's MediaPlayer framework.
const MPMovieFinishReasonPlaybackEnded: NSInteger = 0;
const MPMovieFinishReasonPlaybackError: NSInteger = 1;
#[allow(dead_code)]
const MPMovieFinishReasonUserExited: NSInteger = 2;

// Notification names — values copy Apple's symbol names so that
// `[NSNotificationCenter addObserverForName:]` callers match the right key.
pub const MPMoviePlayerPlaybackDidFinishNotification: &str =
    "MPMoviePlayerPlaybackDidFinishNotification";
pub const MPMoviePlayerContentPreloadDidFinishNotification: &str =
    "MPMoviePlayerContentPreloadDidFinishNotification";
pub const MPMoviePlayerScalingModeDidChangeNotification: &str =
    "MPMoviePlayerScalingModeDidChangeNotification";
pub const MPMoviePlayerPlaybackStateDidChangeNotification: &str =
    "MPMoviePlayerPlaybackStateDidChangeNotification";
pub const MPMoviePlayerLoadStateDidChangeNotification: &str =
    "MPMoviePlayerLoadStateDidChangeNotification";
pub const MPMoviePlayerNowPlayingMovieDidChangeNotification: &str =
    "MPMoviePlayerNowPlayingMovieDidChangeNotification";
pub const MPMoviePlayerWillEnterFullscreenNotification: &str =
    "MPMoviePlayerWillEnterFullscreenNotification";
pub const MPMoviePlayerDidEnterFullscreenNotification: &str =
    "MPMoviePlayerDidEnterFullscreenNotification";
pub const MPMoviePlayerWillExitFullscreenNotification: &str =
    "MPMoviePlayerWillExitFullscreenNotification";
pub const MPMoviePlayerDidExitFullscreenNotification: &str =
    "MPMoviePlayerDidExitFullscreenNotification";
const MPMovieDurationAvailableNotification: &str = "MPMovieDurationAvailableNotification";
const MPMoviePlayerReadyForDisplayDidChangeNotification: &str =
    "MPMoviePlayerReadyForDisplayDidChangeNotification";
const MPMovieNaturalSizeAvailableNotification: &str = "MPMovieNaturalSizeAvailableNotification";
const MPMovieMediaTypesAvailableNotification: &str = "MPMovieMediaTypesAvailableNotification";
const MPMovieSourceTypeAvailableNotification: &str = "MPMovieSourceTypeAvailableNotification";
const MPMoviePlayerPlaybackDidFinishReasonUserInfoKey: &str =
    "MPMoviePlayerPlaybackDidFinishReasonUserInfoKey";
// `MPMediaPlayback` (a protocol adopted by `MPMoviePlayerController`)
// posts this notification when `-isPreparedToPlay` flips. Declared in
// `MPMediaPlayback.h`, iOS 3.2+. Canonical NSString value matches the
// symbol name, see
// <https://developer.apple.com/documentation/mediaplayer/mpmediaplaybackispreparedtoplaydidchangenotification>.
const MPMediaPlaybackIsPreparedToPlayDidChangeNotification: &str =
    "MPMediaPlaybackIsPreparedToPlayDidChangeNotification";
// `requestThumbnailImagesAtTimes:timeOption:` result-delivery
// notification + `userInfo` keys. Declared in `MPMoviePlayerController.h`
// (iOS 3.2+, deprecated in 9.0). See
// <https://developer.apple.com/documentation/mediaplayer/mpmovieplayerthumbnailimagerequestdidfinishnotification>.
const MPMoviePlayerThumbnailImageRequestDidFinishNotification: &str =
    "MPMoviePlayerThumbnailImageRequestDidFinishNotification";
const MPMoviePlayerThumbnailImageKey: &str = "MPMoviePlayerThumbnailImageKey";
const MPMoviePlayerThumbnailErrorKey: &str = "MPMoviePlayerThumbnailErrorKey";
const MPMoviePlayerThumbnailTimeKey: &str = "MPMoviePlayerThumbnailTimeKey";

/// `NSNotificationName` values and other constants.
pub const CONSTANTS: ConstantExports = &[
    (
        "_MPMoviePlayerPlaybackDidFinishNotification",
        HostConstant::NSString(MPMoviePlayerPlaybackDidFinishNotification),
    ),
    (
        "_MPMoviePlayerContentPreloadDidFinishNotification",
        HostConstant::NSString(MPMoviePlayerContentPreloadDidFinishNotification),
    ),
    (
        "_MPMoviePlayerScalingModeDidChangeNotification",
        HostConstant::NSString(MPMoviePlayerScalingModeDidChangeNotification),
    ),
    (
        "_MPMoviePlayerPlaybackStateDidChangeNotification",
        HostConstant::NSString(MPMoviePlayerPlaybackStateDidChangeNotification),
    ),
    (
        "_MPMoviePlayerLoadStateDidChangeNotification",
        HostConstant::NSString(MPMoviePlayerLoadStateDidChangeNotification),
    ),
    (
        "_MPMoviePlayerNowPlayingMovieDidChangeNotification",
        HostConstant::NSString(MPMoviePlayerNowPlayingMovieDidChangeNotification),
    ),
    (
        "_MPMoviePlayerWillEnterFullscreenNotification",
        HostConstant::NSString(MPMoviePlayerWillEnterFullscreenNotification),
    ),
    (
        "_MPMoviePlayerDidEnterFullscreenNotification",
        HostConstant::NSString(MPMoviePlayerDidEnterFullscreenNotification),
    ),
    (
        "_MPMoviePlayerWillExitFullscreenNotification",
        HostConstant::NSString(MPMoviePlayerWillExitFullscreenNotification),
    ),
    (
        "_MPMoviePlayerDidExitFullscreenNotification",
        HostConstant::NSString(MPMoviePlayerDidExitFullscreenNotification),
    ),
    (
        "_MPMoviePlayerPlaybackDidFinishReasonUserInfoKey",
        HostConstant::NSString(MPMoviePlayerPlaybackDidFinishReasonUserInfoKey),
    ),
    (
        "_MPMovieDurationAvailableNotification",
        HostConstant::NSString(MPMovieDurationAvailableNotification),
    ),
    (
        "_MPMoviePlayerReadyForDisplayDidChangeNotification",
        HostConstant::NSString(MPMoviePlayerReadyForDisplayDidChangeNotification),
    ),
    (
        "_MPMovieNaturalSizeAvailableNotification",
        HostConstant::NSString(MPMovieNaturalSizeAvailableNotification),
    ),
    (
        "_MPMovieMediaTypesAvailableNotification",
        HostConstant::NSString(MPMovieMediaTypesAvailableNotification),
    ),
    (
        "_MPMovieSourceTypeAvailableNotification",
        HostConstant::NSString(MPMovieSourceTypeAvailableNotification),
    ),
    (
        "_MPMediaPlaybackIsPreparedToPlayDidChangeNotification",
        HostConstant::NSString(MPMediaPlaybackIsPreparedToPlayDidChangeNotification),
    ),
    (
        "_MPMoviePlayerThumbnailImageRequestDidFinishNotification",
        HostConstant::NSString(MPMoviePlayerThumbnailImageRequestDidFinishNotification),
    ),
    (
        "_MPMoviePlayerThumbnailImageKey",
        HostConstant::NSString(MPMoviePlayerThumbnailImageKey),
    ),
    (
        "_MPMoviePlayerThumbnailErrorKey",
        HostConstant::NSString(MPMoviePlayerThumbnailErrorKey),
    ),
    (
        "_MPMoviePlayerThumbnailTimeKey",
        HostConstant::NSString(MPMoviePlayerThumbnailTimeKey),
    ),
];

#[derive(Default)]
struct MPMoviePlayerControllerHostObject {
    // NSURL *
    content_url: id,
    // UIView *
    view: id,
    /// The temporary fullscreen presenter used by the legacy behavior for an
    /// unparented movie view. The opt-in GTA III path keeps the view in the
    /// app's hierarchy instead.
    presentation_view_controller: id,
    /// Before iPhone OS 3.2 the player owned a separate key window.
    legacy_window: Option<MovieWindow>,
    background_view: id,
    audio_player: id,
    audio_synced_state: MPMoviePlaybackState,
    /// An audio-only fallback which actually started playback at 1×.
    audio_only_timing: bool,

    scaling_mode: MPMovieScalingMode,
    fullscreen: bool,
    /// Fullscreen mode was requested while the view wasn't in a window. It then
    /// has no effect on iOS, where only a visible view can be expanded.
    fullscreen_outside_window: bool,
    fullscreen_original_geometry: Option<(CGRect, CGPoint, CGAffineTransform)>,
    requested_orientation: Option<DeviceOrientation>,
    last_movie_layout: Option<(CGRect, CGPoint, CGAffineTransform)>,
    control_style: MPMovieControlStyle,
    source_type: MPMovieSourceType,
    repeat_mode: MPMovieRepeatMode,
    should_autoplay: bool,
    /// `initialPlaybackTime`: where a play run that starts from the stopped
    /// state begins, in seconds. Negative (the default, -1) means "from the
    /// natural start of the movie".
    initial_playback_time: f64,
    /// `endPlaybackTime`: where playback ends, in seconds. Negative (the
    /// default, -1) means "at the natural end of the movie".
    end_playback_time: f64,
    playback_state: MPMoviePlaybackState,
    /// `currentPlaybackRate`: how fast the playback clock advances, where 1.0
    /// is normal speed. Only meaningful while `playback_state` is
    /// `MPMoviePlaybackStatePlaying`; Apple documents that the property reads
    /// back as 0.0 whenever the movie is paused or stopped.
    playback_rate: f64,
    load_state: MPMovieLoadState,
    /// Natural dimensions reported by the supported video track.
    video_info: Option<MovieVideoInfo>,
    /// Placeholder dimensions used when the movie has no supported video track.
    natural_size: CGSize,
    duration: f64,
    /// `true` once `duration` holds the movie's real (encoded) duration
    /// rather than [PLACEHOLDER_DURATION].
    duration_known: bool,
    /// Playback clock: position (seconds) accumulated before the current
    /// play run, and when the current run started (`None` unless playing).
    /// We can't decode the video, but apps still time their UI against
    /// `currentPlaybackTime` (e.g. fading a menu in over a background movie).
    clock_offset: f64,
    clock_started: Option<Instant>,
    ready_for_display: bool,
    /// `true` once we have scheduled the post-load notification burst, so
    /// `prepareToPlay` / `play` / `setContentURL:` don't queue it twice.
    preload_scheduled: bool,
    /// `true` once a `PlaybackDidFinish` notification has been queued for
    /// the current content URL, to prevent duplicates when both autoplay
    /// and an explicit `play` happen.
    /// Natural completion was requested; its deadline may be unrepresentable.
    finish_scheduled: bool,
}
impl HostObject for MPMoviePlayerControllerHostObject {}

/// Default natural size for movies we cannot decode. Matches the 480x320 frame
/// of the iPhone (4:3 letterboxed).
const PLACEHOLDER_NATURAL_SIZE: CGSize = CGSize {
    width: 480.0,
    height: 320.0,
};
/// Fallback duration when we don't know the real one. Real Apple movies report
/// the encoded duration here; we use a small non-zero value to avoid divide-by-
/// zero crashes in app code that builds a progress bar from `currentPlaybackTime
/// / duration`.
const PLACEHOLDER_DURATION: f64 = 1.0;

/// The explicit `endPlaybackTime`, if one is set and lies inside the movie.
///
/// Per Apple's `MPMoviePlayerController` reference, `endPlaybackTime` is "the
/// end time (measured in seconds) for playback of the movie"; the default,
/// -1, plays to the natural end. An end time at or past the movie's known
/// duration is the same as the natural end.
fn explicit_end_time(host: &MPMoviePlayerControllerHostObject) -> Option<f64> {
    let end = host.end_playback_time;
    if !end.is_finite() || end <= 0.0 {
        return None;
    }
    if host.duration_known && host.duration > 0.0 && end >= host.duration {
        return None;
    }
    Some(end)
}

/// Where the current play-through stops: the explicit `endPlaybackTime` if
/// set, otherwise the movie's duration.
fn effective_end_time(host: &MPMoviePlayerControllerHostObject) -> f64 {
    explicit_end_time(host).unwrap_or(host.duration)
}

fn effective_movie_playback_rate(requested: f64, audio_only_timing: bool) -> f64 {
    // The embedded AVAudioPlayer uses normal output speed; pitch-preserving
    // rate adjustment is not implemented. Keep the fallback clock in sync.
    if audio_only_timing {
        1.0
    } else {
        requested
    }
}

/// Current position of the player's playback clock, in seconds. Wraps around
/// for `MPMovieRepeatModeOne`, otherwise stops at the end of the movie (or at
/// `endPlaybackTime`, if set).
fn playback_position(host: &MPMoviePlayerControllerHostObject) -> f64 {
    let elapsed = host
        .clock_started
        .map_or(0.0, |started| started.elapsed().as_secs_f64())
        * effective_movie_playback_rate(host.playback_rate, host.audio_only_timing);
    let position = host.clock_offset + elapsed;
    if host.duration <= 0.0 && explicit_end_time(host).is_none() {
        position
    } else if host.repeat_mode == MPMovieRepeatModeOne {
        // The video decoder loops over the whole file, so the clock has to
        // as well; `endPlaybackTime` only ends non-repeating playback.
        if host.duration > 0.0 {
            position % host.duration
        } else {
            position
        }
    } else {
        position.min(effective_end_time(host))
    }
}

/// Whether to use the opt-in movie-player behavior that fixes GTA III while
/// preserving the legacy lifecycle for other games by default. That behavior
/// is of the embeddable player, which is newer than some apps.
fn fix_movie_player_enabled(env: &Environment) -> bool {
    env.options.fix_movie_player && !is_built_for_fullscreen_api(env)
}

/// Ensure the player has a valid dummy view, creating one lazily if needed.
/// Returns the view id (always non-nil after this call).
fn ensure_view(env: &mut Environment, this: id) -> id {
    let existing = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .view;
    if existing != nil {
        return existing;
    }
    let view_alloc: id = msg_class![env; UIView alloc];
    let view: id = msg![env; view_alloc init];
    let black: id = msg_class![env; UIColor blackColor];
    () = msg![env; view setBackgroundColor:black];
    let mode = env.objc.borrow::<MPMoviePlayerControllerHostObject>(this).scaling_mode;
    apply_movie_scaling_mode(env, view, mode);
    if fix_movie_player_enabled(env) {
        () = msg![env; view setHidden:true];
    }
    // Transfer the +1 from alloc/init to the player.
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
        .view = view;
    view
}

fn ensure_background_view(env: &mut Environment, this: id) -> id {
    let existing = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .background_view;
    if existing != nil {
        return existing;
    }
    let view_alloc: id = msg_class![env; UIView alloc];
    let view: id = msg![env; view_alloc init];
    // Transfer the +1 from alloc/init to the player.
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
        .background_view = view;
    view
}

/// Before iPhone OS 3.2, movies could only be played on the full screen.
fn is_built_for_fullscreen_api(env: &Environment) -> bool {
    env.bundle.build_sdk_version().is_some_and(|sdk| sdk < (3, 2))
}

fn uses_movie_window(env: &Environment) -> bool {
    !env.options.skip_movie_player && is_built_for_fullscreen_api(env)
}

struct MovieWindow {
    window: id,
    previous_key: id,
}

// Before the embeddable view API, -play immediately exposed a new key
// window. Apps add their own controls above the video before the first frame.
// https://github.com/cokecoffe/ios-demo/blob/master/MoviePlayer_iPhone/Classes/MyMovieViewController.m#L66-L77
// https://github.com/cocos2d/cocos2d-iphone-extensions/blob/master/Extensions/CCVideoPlayer/iOS/CCVideoPlayerImpliOS.m#L56-L92
fn present_movie_window(env: &mut Environment, player: id, view: id) {
    let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
    if host.legacy_window.is_some() || view == nil {
        return;
    }
    let parent: id = msg![env; view superview];
    if parent != nil {
        return;
    }

    let app: id = msg_class![env; UIApplication sharedApplication];
    let previous_key: id = msg![env; app keyWindow];
    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];
    // Apps look for this class to put their own controls above the movie.
    let window: id = msg_class![env; UIEventObservableWindow alloc];
    let window: id = msg![env; window initWithFrame:bounds];
    retain(env, previous_key);
    env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player).legacy_window =
        Some(MovieWindow { window, previous_key });
    () = msg![env; window addSubview:view];
    update_fullscreen_movie_view_frame(env, player, view);
    () = msg![env; window makeKeyAndVisible];
}

/// Present an unattached movie view fullscreen on the first decoded frame.
fn present_unparented_movie_view(env: &mut Environment, player: id, view: id) {
    if view == nil {
        return;
    }
    let superview: id = msg![env; view superview];
    if superview != nil {
        return;
    }
    let presentation_view_controller = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(player)
        .presentation_view_controller;
    if presentation_view_controller != nil {
        return;
    }

    let app: id = msg_class![env; UIApplication sharedApplication];
    let mut window: id = msg![env; app keyWindow];
    if window == nil {
        let windows = crate::frameworks::uikit::ui_view::ui_window::app_windows(env);
        for candidate in windows.into_iter().rev() {
            let hidden: bool = msg![env; candidate isHidden];
            if !hidden {
                window = candidate;
                break;
            }
        }
    }
    if window == nil {
        return;
    }

    let mut presenter: id = msg![env; window rootViewController];
    if presenter == nil {
        let content_view: id = msg![env; window contentView];
        if content_view != nil {
            let candidate: id = msg![env; content_view nextResponder];
            let view_controller_class: id = msg_class![env; UIViewController class];
            if candidate != nil && msg![env; candidate isKindOfClass:view_controller_class] {
                presenter = candidate;
            }
        }
    }
    if presenter != nil {
        for _ in 0..16 {
            let presented: id = msg![env; presenter presentedViewController];
            if presented == nil {
                break;
            }
            presenter = presented;
        }
    }

    let bounds: CGRect = msg![env; window bounds];
    if bounds.size.width <= 0.0 || bounds.size.height <= 0.0 {
        return;
    }
    let controller_alloc: id = msg_class![env; _HyperHLE_MoviePresentationController alloc];
    let controller: id = msg![env; controller_alloc init];
    () = msg![env; controller setView:view];
    () = msg![env; controller setWantsFullScreenLayout:true];
    () = msg![env; view setFrame:bounds];
    let resize_mask: NSUInteger = (1 << 1) | (1 << 4);
    () = msg![env; view setAutoresizingMask:resize_mask];

    if presenter != nil {
        () = msg![env; presenter presentModalViewController:controller animated:false];
    }
    let mut superview: id = msg![env; view superview];
    if superview == nil {
        () = msg![env; window addSubview:view];
        superview = msg![env; view superview];
    }
    if superview == nil {
        () = msg![env; controller setView:nil];
        release(env, controller);
        return;
    }

    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(player)
        .presentation_view_controller = controller;
    log!(
        "MPMoviePlayerController {:?}: presenting unparented movie view fullscreen",
        player
    );
}

fn dismiss_unparented_movie_view(env: &mut Environment, player: id) {
    let (controller, view, legacy_window) = {
        let host = env
            .objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(player);
        (
            std::mem::replace(&mut host.presentation_view_controller, nil),
            host.view,
            host.legacy_window.take(),
        )
    };
    if let Some(MovieWindow { window, previous_key }) = legacy_window {
        env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player).last_movie_layout = None;
        let parent: id = msg![env; view superview];
        if parent == window {
            () = msg![env; view removeFromSuperview];
        }
        () = msg![env; window setHidden:true];
        if previous_key != nil && msg![env; window isKeyWindow] {
            () = msg![env; previous_key makeKeyWindow];
        }
        release(env, window);
        release(env, previous_key);
        return;
    }
    if controller == nil {
        return;
    }

    env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player).last_movie_layout = None;
    let presenter: id = msg![env; controller presentingViewController];
    let presented: id = if presenter != nil {
        msg![env; presenter presentedViewController]
    } else {
        nil
    };
    if presenter != nil && presented == controller {
        () = msg![env; presenter dismissModalViewControllerAnimated:false];
    } else if view != nil {
        let superview: id = msg![env; view superview];
        if superview != nil {
            () = msg![env; view removeFromSuperview];
        }
    }
    () = msg![env; controller setView:nil];
    release(env, controller);
}

fn clear_movie_frame(env: &mut Environment, player: id) {
    let view = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(player)
        .view;
    if view != nil {
        let layer: id = msg![env; view layer];
        crate::frameworks::core_animation::ca_eagl_layer::clear_presented_pixels(env, layer);
    }
}

fn set_movie_view_hidden(env: &mut Environment, player: id, hidden: bool) {
    let view = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(player)
        .view;
    if view != nil {
        () = msg![env; view setHidden:hidden];
    }
}

/// Enqueue a pending notification, retaining the player so it stays alive
/// until [handle_players] dispatches it.
fn enqueue(env: &mut Environment, notification: PendingNotification, when: Instant) {
    retain(env, notification.player());
    // A distant finish must not block first-frame or other player events.
    let pending = &mut State::get(env).pending_notifications;
    let index = pending.partition_point(|&(_, deadline)| deadline <= when);
    pending.insert(index, (notification, when));
}

fn cancel_pending_playback_finish(env: &mut Environment, player: id) {
    let removed = {
        let pending = &mut State::get(env).pending_notifications;
        let original_len = pending.len();
        pending.retain(|(notification, _)| {
            !matches!(
                *notification,
                PendingNotification::PlaybackDidFinish {
                    player: candidate,
                    ..
                } if candidate == player
            )
        });
        original_len - pending.len()
    };
    for _ in 0..removed {
        release(env, player);
    }
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(player)
        .finish_scheduled = false;
}

fn playable_movie_end(
    explicit_end: Option<f64>,
    video_end: Option<f64>,
    known_duration: Option<f64>,
    audio_playing: bool,
) -> Option<f64> {
    explicit_end
        .or(video_end)
        .or(known_duration.filter(|_| audio_playing))
}

fn movie_finish_delay(
    playable_end: Option<f64>,
    position: f64,
    rate: f64,
    force_short_finish: bool,
) -> Option<Duration> {
    let Some(end) = playable_end.filter(|end| {
        !force_short_finish && end.is_finite() && *end > 0.0
    }) else {
        return Some(Duration::from_millis(150));
    };
    let remaining = (end - position).clamp(0.0, 31_536_000.0);
    // Movie seconds advance at currentPlaybackRate.
    let rate = if rate.is_finite() && rate > 0.0 {
        rate
    } else {
        1.0
    };
    Duration::try_from_secs_f64(remaining / rate).ok()
}

fn schedule_playback_finish(
    env: &mut Environment,
    player: id,
    start_at: Instant,
    use_media_duration: bool,
) {
    let force_short_finish = env.options.skip_movie_player || !use_media_duration;
    let audio_player = {
        let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
        if !force_short_finish && host.duration_known && host.video_info.is_none() {
            host.audio_player
        } else {
            nil
        }
    };
    let audio_playing = audio_player != nil && msg![env; audio_player isPlaying];
    let finish_at = {
        let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
        // A movie can have decodable audio even if its video is unsupported.
        // Do not tear down that audio on the short placeholder deadline.
        let playable_end = playable_movie_end(
            explicit_end_time(host),
            host.video_info.as_ref().map(|_| host.duration),
            host.duration_known.then_some(host.duration),
            audio_playing,
        );
        let rate = effective_movie_playback_rate(host.playback_rate, host.audio_only_timing);
        movie_finish_delay(
            playable_end,
            playback_position(host),
            rate,
            force_short_finish,
        )
        .and_then(|delay| start_at.checked_add(delay))
    };
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(player)
        .finish_scheduled = true;
    // A tiny rate may put the natural end beyond Duration or Instant.
    // Leave it pending so a subsequent rate change can schedule it again.
    if let Some(finish_at) = finish_at {
        enqueue(
            env,
            PendingNotification::PlaybackDidFinish {
                player,
                reason: MPMovieFinishReasonPlaybackEnded,
            },
            finish_at,
        );
    }
}

/// Schedule the asynchronous lifecycle of a newly-prepared movie. This is the
/// sequence Apple's `MPMoviePlayerController` posts once it has determined the
/// content is playable. We add small staggered delays so observers that watch
/// for these notifications via `addObserverForName:` (rather than KVO) can
/// distinguish them.
fn schedule_preload_sequence(env: &mut Environment, this: id) {
    {
        let host = env
            .objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        if host.preload_scheduled {
            return;
        }
        host.preload_scheduled = true;
    }

    // Check whether the file actually exists on disk so we can report a
    // meaningful finish reason later.
    let playback_error_reason = {
        let url = env
            .objc
            .borrow::<MPMoviePlayerControllerHostObject>(this)
            .content_url;
        if url == nil {
            Some(MPMovieFinishReasonPlaybackError)
        } else {
            let path = ns_url::to_rust_path(env, url);
            if env.fs.is_file(&path) {
                None
            } else {
                log!(
                    "MPMoviePlayerController: content URL {:?} is not a readable \
                     file in the guest filesystem; will report MPMovieFinishReasonPlaybackError.",
                    path.as_str()
                );
                Some(MPMovieFinishReasonPlaybackError)
            }
        }
    };

    if playback_error_reason.is_none() {
        let url = env
            .objc
            .borrow::<MPMoviePlayerControllerHostObject>(this)
            .content_url;
        let path = ns_url::to_rust_path(env, url);
        if let Ok(bytes) = env.fs.read(&path) {
            if let Some(duration) = super::mp4_duration(&bytes) {
                log_dbg!(
                    "MPMoviePlayerController {:?}: {:?} is {:.2}s long",
                    this,
                    path.as_str(),
                    duration
                );
                let host = env
                    .objc
                    .borrow_mut::<MPMoviePlayerControllerHostObject>(this);
                host.duration = duration;
                host.duration_known = true;
            }
            if let Some(info) = MovieVideo::probe(&bytes) {
                log_dbg!(
                    "MPMoviePlayerController {:?}: video is {}x{}",
                    this,
                    info.width,
                    info.height
                );
                let host = env
                    .objc
                    .borrow_mut::<MPMoviePlayerControllerHostObject>(this);
                host.natural_size = CGSize {
                    width: info.width as f32,
                    height: info.height as f32,
                };
                host.video_info = Some(info);
            }
        }
    }

    let now = Instant::now();
    let base = now + Duration::from_millis(20);

    if playback_error_reason.is_some() {
        // For a missing file, real iOS still posts a single finish
        // notification (with reason = PlaybackError); load-state etc. are
        // never posted. Mirror that.
        env.objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
            .finish_scheduled = true;
        enqueue(
            env,
            PendingNotification::PlaybackDidFinish {
                player: this,
                reason: MPMovieFinishReasonPlaybackError,
            },
            base,
        );
        return;
    }

    // Promote loadState to "Playable | PlaythroughOK".
    {
        let host = env
            .objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        host.load_state = MPMovieLoadStatePlayable | MPMovieLoadStatePlaythroughOK;
    }
    enqueue(env, PendingNotification::LoadStateChange(this), base);

    let video_supported = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .video_info
        .is_some();
    let metadata_at = base + Duration::from_millis(10);
    enqueue(
        env,
        PendingNotification::NaturalSizeAvailable(this),
        metadata_at,
    );
    enqueue(
        env,
        PendingNotification::DurationAvailable(this),
        metadata_at,
    );
    if env.options.skip_movie_player || (!video_supported && !fix_movie_player_enabled(env)) {
        env.objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
            .ready_for_display = true;
        enqueue(
            env,
            PendingNotification::ReadyForDisplayChange(this),
            metadata_at,
        );
    }

    // Legacy `ContentPreloadDidFinish` (iPhone OS 2 API).
    enqueue(
        env,
        PendingNotification::ContentPreloadDidFinish(this),
        metadata_at,
    );

    // Embedded players default to autoplay, unlike the fullscreen-only API.
    let should_autoplay = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .should_autoplay;
    if should_autoplay {
        schedule_playback(env, this, metadata_at + Duration::from_millis(10));
    } else if !video_supported && !env.options.skip_movie_player {
        schedule_playback_finish(env, this, metadata_at, false);
    }
}

fn schedule_playback(env: &mut Environment, this: id, start_at: Instant) {
    cancel_pending_playback_finish(env, this);
    if env.options.skip_movie_player {
        log_dbg!("MPMoviePlayerController: skipping movie after normal playback notifications");
        clear_movie_frame(env, this);
        set_movie_view_hidden(env, this, true);
    }
    {
        let host = env
            .objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        let starting_from_stop = host.playback_state == MPMoviePlaybackStateStopped
            && host.clock_started.is_none();
        host.playback_state = MPMoviePlaybackStatePlaying;
        // `play` starts at normal speed unless the app already asked for a
        // different `currentPlaybackRate`. The property reads back as 0.0
        // outside the playing state, so a stale 0.0 must not stall the clock.
        if !host.playback_rate.is_finite() || host.playback_rate <= 0.0 {
            host.playback_rate = 1.0;
        }
        if starting_from_stop
            && host.initial_playback_time.is_finite()
            && host.initial_playback_time > 0.0
        {
            // `initialPlaybackTime`: "The time, specified in seconds within
            // the video timeline, when playback should start."
            host.clock_offset = host.initial_playback_time;
        }
        if host.clock_started.is_none() {
            host.clock_started = Some(start_at);
        }
    }

    enqueue(
        env,
        PendingNotification::NowPlayingMovieChange(this),
        start_at,
    );
    enqueue(
        env,
        PendingNotification::PlaybackStateChange(this),
        start_at,
    );
    schedule_playback_finish(env, this, start_at, true);
    if uses_movie_window(env) {
        let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(this);
        if host.video_info.is_some() {
            let view = host.view;
            present_movie_window(env, this, view);
        }
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// The window of a movie before iPhone OS 3.2.
// https://github.com/iMokhles/MyTheosHeaders/blob/master/include/MediaPlayer/UIEventObservableWindow.h
@implementation UIEventObservableWindow: UIWindow
@end

@implementation MPMoviePlayerController: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(MPMoviePlayerControllerHostObject {
        content_url: nil,
        view: nil,
        presentation_view_controller: nil,
        legacy_window: None,
        background_view: nil,
        audio_player: nil,
        audio_synced_state: MPMoviePlaybackStateStopped,
        audio_only_timing: false,

        scaling_mode: MPMovieScalingModeAspectFit,
        fullscreen: false,
        fullscreen_outside_window: false,
        fullscreen_original_geometry: None,
        requested_orientation: None,
        last_movie_layout: None,
        control_style: 0,
        source_type: 0,
        repeat_mode: 0,
        // The original fullscreen-only API preloads, then waits for -play.
        should_autoplay: !uses_movie_window(env),

        initial_playback_time: -1.0,
        end_playback_time: -1.0,
        playback_state: MPMoviePlaybackStateStopped,
        playback_rate: 1.0,
        load_state: MPMovieLoadStateUnknown,
        video_info: None,
        natural_size: PLACEHOLDER_NATURAL_SIZE,
        duration: PLACEHOLDER_DURATION,
        duration_known: false,
        clock_offset: 0.0,
        clock_started: None,
        ready_for_display: false,
        preload_scheduled: false,
        finish_scheduled: false,
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithContentURL:(id)url { // NSURL*
    log_dbg!(
        "[(MPMoviePlayerController*){:?} initWithContentURL:{:?} ({:?})]",
        this,
        url,
        ns_url::to_rust_path(env, url),
    );

    let this: id = msg![env; this init];
    retain(env, url);

    {
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        host.content_url = url;
    }

    ensure_view(env, this);
    ensure_background_view(env, this);

    if !fix_movie_player_enabled(env) {
        // Legacy behavior: loading starts as soon as the controller is created.
        // Apps wait for its notification before they call -play.
        // https://github.com/cokecoffe/ios-demo/blob/master/MoviePlayer_iPhone/Classes/MyViewController.m
        schedule_preload_sequence(env, this);
    }

    this
}

- (())setContentURL:(id)url { // NSURL*
    log_dbg!(
        "[(MPMoviePlayerController*){:?} setContentURL:{:?} ({:?})]",
        this,
        url,
        ns_url::to_rust_path(env, url),
    );

    cancel_pending_playback_finish(env, this);
    State::get(env).videos.remove(&this);
    let use_movie_player_fix = fix_movie_player_enabled(env);
    if use_movie_player_fix {
        clear_movie_frame(env, this);
        set_movie_view_hidden(env, this, true);
    }
    stop_movie_audio(env, this);
    if !use_movie_player_fix {
        dismiss_unparented_movie_view(env, this);
    }

    let (old_url, was_preloaded) = {
        let host = env
            .objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        let old = host.content_url;
        host.content_url = url;
        host.video_info = None;
        host.last_movie_layout = None;
        host.natural_size = PLACEHOLDER_NATURAL_SIZE;
        host.duration = PLACEHOLDER_DURATION;
        host.duration_known = false;
        host.clock_offset = 0.0;
        host.clock_started = None;
        host.preload_scheduled = false;
        host.finish_scheduled = false;
        host.load_state = MPMovieLoadStateUnknown;
        host.ready_for_display = false;
        let was = host.playback_state == MPMoviePlaybackStatePlaying;
        host.playback_state = MPMoviePlaybackStateStopped;
        host.playback_rate = 1.0;
        (old, was)
    };
    retain(env, url);
    if old_url != nil {
        release(env, old_url);
    }

    if was_preloaded {
        // A state change is observable when we tear down the previous
        // playback session.
        enqueue(env, PendingNotification::PlaybackStateChange(this), Instant::now());
    }

    schedule_preload_sequence(env, this);
}

- (())dealloc {
    State::get(env).videos.remove(&this);
    let use_movie_player_fix = fix_movie_player_enabled(env);
    if use_movie_player_fix {
        clear_movie_frame(env, this);
        set_movie_view_hidden(env, this, true);
    }
    stop_movie_audio(env, this);
    if !use_movie_player_fix {
        dismiss_unparented_movie_view(env, this);
    }

    // No need to drain pending notifications: each pending entry holds a
    // +1 retain on the player, so dealloc can only run once all queued
    // notifications have been delivered and released.
    let url = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .content_url;
    release(env, url);

    let view = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .view;
    release(env, view);

    let bg_view = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .background_view;
    release(env, bg_view);

    env.objc.dealloc_object(this, &mut env.mem);
}

- (id)contentURL {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .content_url
}

- (id)backgroundColor {
    msg_class![env; UIColor blackColor]
}
- (())setBackgroundColor:(id)_color { // UIColor*
    // Background color is a visual property; we have no movie view to tint.
}

// --- Scaling mode ---

- (MPMovieScalingMode)scalingMode {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .scaling_mode
}
- (())setScalingMode:(MPMovieScalingMode)mode {
    let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
    host.scaling_mode = mode;
    let view = host.view;
    if view != nil {
        apply_movie_scaling_mode(env, view, mode);
    }
}

// --- Control style ---

- (MPMovieControlStyle)controlStyle {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .control_style
}
- (())setControlStyle:(MPMovieControlStyle)style {
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
        .control_style = style;
}

// --- Source type ---

- (MPMovieSourceType)movieSourceType {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .source_type
}
- (())setMovieSourceType:(MPMovieSourceType)source_type {
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
        .source_type = source_type;
}

// --- Repeat mode ---

- (MPMovieRepeatMode)repeatMode {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .repeat_mode
}
- (())setRepeatMode:(MPMovieRepeatMode)mode {
    log_dbg!("[(MPMoviePlayerController*){:?} setRepeatMode:{}]", this, mode);
    let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
    host.repeat_mode = mode;
    let audio_player = host.audio_player;
    if audio_player != nil {
        let loops: NSInteger = if mode == MPMovieRepeatModeOne { -1 } else { 0 };
        () = msg![env; audio_player setNumberOfLoops:loops];
    }
}

// --- Autoplay ---

- (bool)shouldAutoplay {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .should_autoplay
}
- (())setShouldAutoplay:(bool)autoplay {
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
        .should_autoplay = autoplay;
}

// --- Misc setters ---

- (())setUseApplicationAudioSession:(bool)_use_session {
    // No audio session integration needed in the emulator.
}

- (bool)isFullscreen {
    let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(this);
    host.fullscreen || host.presentation_view_controller != nil || host.legacy_window.is_some()
}

- (())setFullscreen:(bool)fullscreen {
    set_movie_fullscreen(env, this, fullscreen);
}

- (())setFullscreen:(bool)fullscreen animated:(bool)_animated {
    set_movie_fullscreen(env, this, fullscreen);
}

// --- View ---

// Returns the player's backing view. Created lazily if initWithContentURL:
// somehow failed to allocate it, so this always returns a non-nil UIView.
- (id)view {
    ensure_view(env, this)
}

- (id)backgroundView {
    ensure_background_view(env, this)
}
- (())setBackgroundView:(id)view {
    retain(env, view);
    let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
    let old = std::mem::replace(&mut host.background_view, view);
    release(env, old);
}

// --- Playback state / time ---

- (MPMoviePlaybackState)playbackState {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .playback_state
}

- (MPMovieLoadState)loadState {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .load_state
}

// Apple's
// <https://developer.apple.com/documentation/mediaplayer/mpmovieplayercontroller/1620773-currentplaybackrate>:
// "The current playback rate for the movie. ... A value of 0.0 means the
// movie is paused; 1.0 is normal playback. ... This property is set to 0.0
// when the movie is paused or stopped."
- (f32)currentPlaybackRate {
    let host = env
        .objc
        .borrow::<MPMoviePlayerControllerHostObject>(this);
    if host.playback_state == MPMoviePlaybackStatePlaying {
        effective_movie_playback_rate(host.playback_rate, host.audio_only_timing) as f32
    } else {
        0.0
    }
}
- (())setCurrentPlaybackRate:(f32)rate {
    // Reverse playback is not implemented; pause for negative or non-finite
    // requests rather than storing them in the forward-only clock.
    let rate = if rate.is_finite() {
        rate.max(0.0) as f64
    } else {
        0.0
    };
    let (previous_state, was_finish_scheduled) = {
        let host = env
            .objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        if host.playback_state == MPMoviePlaybackStatePlaying {
            // Rebase the clock so that the new rate only affects time
            // from now on — time already played keeps its value.
            host.clock_offset = playback_position(host);
            host.clock_started = Some(Instant::now());
        }
        host.playback_rate = rate;
        (host.playback_state, host.finish_scheduled)
    };
    let was_playing = previous_state == MPMoviePlaybackStatePlaying;
    if rate == 0.0 {
        if was_playing {
            () = msg![env; this pause];
        }
    } else if previous_state == MPMoviePlaybackStatePaused {
        // Setting a non-zero rate while paused resumes playback.
        () = msg![env; this play];
    } else if was_playing && was_finish_scheduled {
        // The pending end of playback was computed for the old rate.
        cancel_pending_playback_finish(env, this);
        schedule_playback_finish(env, this, Instant::now(), true);
    }
}

- (CGSize)naturalSize {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .natural_size
}

- (f64)currentPlaybackTime {
    playback_position(env.objc.borrow::<MPMoviePlayerControllerHostObject>(this))
}
- (())setCurrentPlaybackTime:(f64)time {
    let (audio_player, playing, backwards) = {
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        let old_position = playback_position(host);
        host.clock_offset = if time.is_finite() { time.max(0.0) } else { 0.0 };
        let backwards = host.clock_offset + 0.01 < old_position;
        if host.clock_started.is_some() {
            host.clock_started = Some(Instant::now());
        }
        (host.audio_player, host.playback_state == MPMoviePlaybackStatePlaying, backwards)
    };
    if backwards {
        // The decoder is forward-only. Reopen on a backwards seek rather
        // than dropping queued frames and continuing from the old position.
        State::get(env).videos.remove(&this);
        if playing { start_video_if_playing(env, this); }
    }
    if audio_player != nil {
        let current_time = env.objc.borrow::<MPMoviePlayerControllerHostObject>(this).clock_offset;
        // AVAudioPlayer's seek updates the read cursor, not queued PCM.
        // Dispose the old queue so the new one starts at the requested time.
        () = msg![env; audio_player stop];
        () = msg![env; audio_player setCurrentTime:current_time];
        if playing {
            let started: bool = msg![env; audio_player play];
            let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
            host.audio_only_timing = started && host.video_info.is_none() && host.duration_known;
        }
    }
    if playing {
        let start_at = Instant::now();
        env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this).clock_started = Some(start_at);
        cancel_pending_playback_finish(env, this);
        schedule_playback_finish(env, this, start_at, true);
    }
}

- (f64)initialPlaybackTime {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .initial_playback_time
}
- (())setInitialPlaybackTime:(f64)time {
    env.objc
        .borrow_mut::<MPMoviePlayerControllerHostObject>(this)
        .initial_playback_time = time;
}

- (f64)endPlaybackTime {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .end_playback_time
}
- (())setEndPlaybackTime:(f64)time {
    let playing = {
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        host.end_playback_time = time;
        host.playback_state == MPMoviePlaybackStatePlaying
    };
    // If the movie is already playing, move the pending end-of-playback to
    // the new end time (or back to the natural end for a negative value).
    if playing {
        let start_at = Instant::now();
        cancel_pending_playback_finish(env, this);
        schedule_playback_finish(env, this, start_at, true);
    }
}

- (f64)duration {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .duration
}
- (f64)playableDuration {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .duration
}
- (bool)isPreparedToPlay {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .load_state
        & (MPMovieLoadStatePlayable | MPMovieLoadStatePlaythroughOK)
        != 0
}
- (bool)readyForDisplay {
    env.objc
        .borrow::<MPMoviePlayerControllerHostObject>(this)
        .ready_for_display
}

- (())prepareToPlay {
    // Per Apple docs `prepareToPlay` is the asynchronous load entry point.
    // Make sure the preload sequence has been scheduled.
    schedule_preload_sequence(env, this);
}

// Apparently an undocumented, private API, but Spore Origins uses it.
- (())setMovieControlMode:(NSInteger)_mode {
    // As this is undocumented and we don't have real video playback yet, let's
    // ignore it.
}

// Another undocumented one! But some apps may still use it :/
// https://stackoverflow.com/a/1390079/2241008
- (())setOrientation:(UIDeviceOrientation)orientation animated:(bool)_animated {
    let pose = match orientation {
        1 => Some(DeviceOrientation::Portrait),
        2 => Some(DeviceOrientation::PortraitUpsideDown),
        3 => Some(DeviceOrientation::LandscapeLeft),
        4 => Some(DeviceOrientation::LandscapeRight),
        _ => None,
    };
    if let Some(pose) = pose {
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        host.requested_orientation = Some(pose);
        host.last_movie_layout = None;
        let view = host.view;
        if view != nil {
            update_fullscreen_movie_view_frame(env, this, view);
        }
    }
}

// MPMediaPlayback implementation
- (())play {
    // Preload can itself schedule autoplay. Check the state *after* preload,
    // otherwise an explicit play on a new controller queues a second start.
    schedule_preload_sequence(env, this);
    // A failed preload already queued PlaybackError. Starting a new
    // timeline would cancel it and report a successful finish instead.
    let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(this);
    if host.load_state & MPMovieLoadStatePlayable != 0
        && host.playback_state != MPMoviePlaybackStatePlaying
    {
        let when = Instant::now() + Duration::from_millis(20);
        schedule_playback(env, this, when);
    }
}

- (())pause {
    // Finish observers may call pause followed by stop. Reviving a stopped
    // player here would make stop post a second finish synchronously.
    if env.objc.borrow::<MPMoviePlayerControllerHostObject>(this).playback_state
        != MPMoviePlaybackStatePlaying
    {
        return;
    }
    cancel_pending_playback_finish(env, this);
    {
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        host.clock_offset = playback_position(host);
        host.clock_started = None;
        host.playback_state = MPMoviePlaybackStatePaused;
    }
    sync_movie_audio(env, this);
    enqueue(env, PendingNotification::PlaybackStateChange(this), Instant::now());
}

- (())stop {
    // Finish observers often call stop again while tearing down the UI.
    if env.objc.borrow::<MPMoviePlayerControllerHostObject>(this).playback_state
        == MPMoviePlaybackStateStopped {
        return;
    }
    retain(env, this);
    cancel_pending_playback_finish(env, this);
    {
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(this);
        host.clock_offset = 0.0;
        host.clock_started = None;
        host.playback_state = MPMoviePlaybackStateStopped;
        host.playback_rate = 1.0;
    }
    State::get(env).videos.remove(&this);
    let use_movie_player_fix = fix_movie_player_enabled(env);
    if use_movie_player_fix {
        clear_movie_frame(env, this);
        set_movie_view_hidden(env, this, true);
    }
    enqueue(env, PendingNotification::PlaybackStateChange(this), Instant::now());
    if !use_movie_player_fix {
        dismiss_unparented_movie_view(env, this);
    }
    if env
        .framework_state
        .media_player
        .movie_player
        .active_player == Some(this)
    {
        env.framework_state.media_player.movie_player.active_player = None;
        release(env, this);
    }
    stop_movie_audio(env, this);
    post_finish(env, this, MPMovieFinishReasonPlaybackEnded);
    release(env, this);
}

@end

// The generic UIViewController only accepts portrait on legacy iOS.
// A movie presenter must accept the game's existing landscape orientation.
@implementation _HyperHLE_MoviePresentationController: UIViewController

- (bool)shouldAutorotateToInterfaceOrientation:(UIInterfaceOrientation)orientation {
    (1..=4).contains(&orientation)
}

@end

@implementation MPMoviePlayerViewController: UIViewController

- (bool)shouldAutorotateToInterfaceOrientation:(UIInterfaceOrientation)orientation {
    (1..=4).contains(&orientation)
}

- (id)initWithContentURL:(id)url {
    log_dbg!(
        "[(MPMoviePlayerViewController*){:?} initWithContentURL:{:?} ({:?})]",
        this,
        url,
        ns_url::to_rust_path(env, url),
    );
    // Call designated initializer of UIViewController superclass.
    let this: id = msg![env; this init];

    // Per Apple docs, MPMoviePlayerViewController creates and manages its
    // own MPMoviePlayerController. Create one and store it so the
    // `moviePlayer` property can return it.
    // https://developer.apple.com/documentation/mediaplayer/mpmovieplayerviewcontroller
    let player: id = msg_class![env; MPMoviePlayerController alloc];
    let player: id = msg![env; player initWithContentURL:url];
    // The +1 reference from alloc/init is owned by the view controller and
    // given up in -dealloc. This deliberately isn't stored through KVC: an
    // app subclass has no setter for a private key, so KVC would fall back
    // to its never-freed dynamic storage (and warn about it).
    if this != nil {
        let old = State::get(env).view_controller_players.insert(this, player);
        if let Some(old) = old {
            release(env, old);
        }
    } else {
        release(env, player);
    }

    this
}

- (())dealloc {
    if let Some(player) = State::get(env).view_controller_players.remove(&this) {
        release(env, player);
    }
    msg_super![env; this dealloc]
}

// Apple docs: "The movie player controller object used to present the movie."
// @property(nonatomic, readonly) MPMoviePlayerController *moviePlayer
// https://developer.apple.com/documentation/mediaplayer/mpmovieplayerviewcontroller/1619165-movieplayer
- (id)moviePlayer {
    State::get(env)
        .view_controller_players
        .get(&this)
        .copied()
        .unwrap_or(nil)
}

- (())viewDidLoad {
    let parent_view: id = msg![env; this view];
    let movie_player: id = msg![env; this moviePlayer];
    if parent_view == nil || movie_player == nil {
        return;
    }

    let movie_view: id = msg![env; movie_player view];
    if movie_view == nil {
        return;
    }
    env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(movie_player).fullscreen = true;
    let bounds: CGRect = msg![env; parent_view bounds];
    let resize_mask: NSUInteger = (1 << 1) | (1 << 4);
    () = msg![env; movie_view setFrame:bounds];
    () = msg![env; movie_view setAutoresizingMask:resize_mask];
    () = msg![env; parent_view addSubview:movie_view];
}

@end

};

/// For use by `NSRunLoop` via [super::handle_players]: check movie players'
/// status, send notifications if necessary.
/// Start decoding the player's movie for display, if it is playing and has
/// no decoder yet.
fn stop_movie_audio(env: &mut Environment, player: id) {
    let audio_player = {
        let host = env
            .objc
            .borrow_mut::<MPMoviePlayerControllerHostObject>(player);
        let audio_player = host.audio_player;
        host.audio_player = nil;
        host.audio_synced_state = MPMoviePlaybackStateStopped;
        host.audio_only_timing = false;
        audio_player
    };
    if audio_player != nil {
        () = msg![env; audio_player stop];
        release(env, audio_player);
    }
}

fn sync_movie_audio(env: &mut Environment, player: id) {
    if env.options.skip_movie_player { return; }
    let (playback_state, previous_state, mut audio_player, url, looping, playback_time) = {
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player);
        let state = host.playback_state;
        let old = host.audio_synced_state;
        if old == state {
            // Notification delivery is not a request to seek/restart audio.
            // Autoplay and explicit play may both produce a state change.
            return;
        }
        host.audio_synced_state = state;
        (state, old, host.audio_player, host.content_url,
         host.repeat_mode == MPMovieRepeatModeOne, host.clock_offset)
    };

    match playback_state {
        MPMoviePlaybackStatePaused => {
            if audio_player != nil {
                () = msg![env; audio_player pause];
            }
        }
        MPMoviePlaybackStateStopped => stop_movie_audio(env, player),
        MPMoviePlaybackStatePlaying => {
            if audio_player == nil && url != nil {
                let path = ns_url::to_rust_path(env, url);
                if let Ok(bytes) = env.fs.read(&path) {
                    audio_player = crate::frameworks::avfoundation::av_player::make_audio_player(
                        env, bytes,
                    );
                }
                if audio_player != nil {
                    env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player)
                        .audio_player = audio_player;
                    // Seek before play primes the queue with decoded PCM.
                    () = msg![env; audio_player setCurrentTime:playback_time];
                } else {
                    log_once!("MPMoviePlayerController: movie has no decodable audio track");
                }
            }

            let mut audio_started = false;
            if audio_player != nil {
                let loops: NSInteger = if looping { -1 } else { 0 };
                () = msg![env; audio_player setNumberOfLoops:loops];
                // Resume a paused queue as-is. Do not rewind queued PCM.
                audio_started = msg![env; audio_player play];
                if !audio_started {
                    log!("Warning: MPMoviePlayerController: embedded audio output could not start");
                } else {
                    log_dbg!("MPMoviePlayerController: audio started/resumed at {:.3}s", playback_time);
                }
            }
            // Initial audio decoding/queue priming may take appreciable time.
            // Start the video clock at the same movie position as the audio.
            // On resume preserve the paused timeline, not load/prepare latency.
            if previous_state != MPMoviePlaybackStatePlaying {
                let now = Instant::now();
                let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player);
                host.audio_only_timing =
                    audio_started && host.video_info.is_none() && host.duration_known;
                host.clock_offset = playback_time;
                host.clock_started = Some(now);
                cancel_pending_playback_finish(env, player);
                schedule_playback_finish(env, player, now, true);
            }
        }
        _ => {}
    }
}

fn start_video_if_playing(env: &mut Environment, player: id) {
    if env.options.skip_movie_player { return; }
    let (playing, looping, supported, url) = {
        let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
        (
            host.playback_state == MPMoviePlaybackStatePlaying,
            host.repeat_mode == MPMovieRepeatModeOne,
            host.video_info.is_some(),
            host.content_url,
        )
    };
    if !playing || !supported || url == nil || State::get(env).videos.contains_key(&player) {
        return;
    }
    let path = ns_url::to_rust_path(env, url);
    let Ok(bytes) = env.fs.read(&path) else {
        return;
    };
    if let Some(video) = MovieVideo::start(&bytes, looping) {
        State::get(env).videos.insert(player, video);
    }
}

fn movie_view_geometry(env: &mut Environment, view: id) -> (CGRect, CGPoint, CGAffineTransform) {
    let bounds: CGRect = msg![env; view bounds];
    let center: CGPoint = msg![env; view center];
    let transform: CGAffineTransform = msg![env; view transform];
    (bounds, center, transform)
}

fn set_movie_view_geometry(
    env: &mut Environment,
    view: id,
    geometry: (CGRect, CGPoint, CGAffineTransform),
) {
    let (bounds, center, transform) = geometry;
    let (old_bounds, old_center, old_transform) = movie_view_geometry(env, view);
    // setFrame: is undefined for a rotated UIView. Set the three independent
    // geometry properties instead, avoiding a width/height swap every frame.
    if old_transform != transform {
        () = msg![env; view setTransform:transform];
    }
    if old_bounds != bounds {
        () = msg![env; view setBounds:bounds];
    }
    if old_center != center {
        () = msg![env; view setCenter:center];
    }
}

fn set_movie_fullscreen(env: &mut Environment, player: id, fullscreen: bool) {
    let (was_fullscreen, mut view) = {
        let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
        (host.fullscreen, host.view)
    };
    if fullscreen && view == nil {
        view = ensure_view(env, player);
    }
    if was_fullscreen != fullscreen {
        let window: id = msg![env; view window];
        let original = if fullscreen && view != nil {
            let parent: id = msg![env; view superview];
            (parent != nil).then(|| movie_view_geometry(env, view))
        } else {
            None
        };
        let host = env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player);
        host.fullscreen = fullscreen;
        host.fullscreen_outside_window = fullscreen && window == nil;
        host.last_movie_layout = None;
        if fullscreen {
            host.fullscreen_original_geometry = original;
        } else {
            let restore = host.fullscreen_original_geometry.take();
            if let Some(geometry) = restore {
                if view != nil {
                    set_movie_view_geometry(env, view, geometry);
                }
            }
        }
    }
    if fullscreen && view != nil {
        update_fullscreen_movie_view_frame(env, player, view);
    }
}

fn rects_nearly_equal(a: CGRect, b: CGRect) -> bool {
    (a.origin.x - b.origin.x).abs() < 1.0
        && (a.origin.y - b.origin.y).abs() < 1.0
        && (a.size.width - b.size.width).abs() < 1.0
        && (a.size.height - b.size.height).abs() < 1.0
}

// In fixed legacy screen coordinates, the window rotates the finished canvas.
// In an interface-oriented canvas it doesn't. Cancel that rotation and the
// parent view's existing rotation exactly once for a fullscreen movie.
fn movie_geometry_in_parent(
    parent: CGRect,
    parent_angle: f32,
    screen_angle: f32,
    requested_delta: f32,
) -> (CGRect, CGPoint, CGAffineTransform) {
    use std::f32::consts::FRAC_PI_2;
    let quarter_turns = ((requested_delta - screen_angle - parent_angle) / FRAC_PI_2).round() as i32;
    let angle = (quarter_turns.rem_euclid(4) as f32) * FRAC_PI_2;
    let mut size = parent.size;
    if quarter_turns.rem_euclid(2) != 0 {
        size = CGSize { width: size.height, height: size.width };
    }
    (
        CGRect { origin: CGPoint::default(), size },
        CGPoint {
            x: parent.origin.x + parent.size.width * 0.5,
            y: parent.origin.y + parent.size.height * 0.5,
        },
        CGAffineTransform::make_rotation(angle),
    )
}

/// An app may turn a movie which is stored sideways itself.
fn is_rotated(transform: CGAffineTransform) -> bool {
    transform.b.abs() > 0.01 || transform.c.abs() > 0.01 || transform.a < 0.0
}

fn update_fullscreen_movie_view_frame(env: &mut Environment, player: id, view: id) {
    let (fullscreen, outside_window, automatic, requested, last_layout) = {
        let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
        // Legacy movies used a fixed +90° landscape rotation. The app
        // could then transform the movie window, including its controls.
        // https://github.com/cokecoffe/ios-demo/blob/master/MoviePlayer_iPhone/Classes/MyOverlayView.m#L57-L75
        let legacy = host.legacy_window.is_some();
        let orientation = host
            .requested_orientation
            .or(legacy.then_some(DeviceOrientation::LandscapeLeft));
        (
            host.fullscreen,
            host.fullscreen_outside_window,
            legacy || host.presentation_view_controller != nil,
            orientation,
            host.last_movie_layout,
        )
    };
    let parent: id = msg![env; view superview];
    if parent == nil {
        return;
    }
    let window: id = msg![env; view window];
    if window == nil {
        return;
    }
    let parent_bounds: CGRect = msg![env; parent bounds];
    if parent_bounds.size.width <= 0.0 || parent_bounds.size.height <= 0.0 {
        return;
    }
    let old_geometry = movie_view_geometry(env, view);
    let frame: CGRect = msg![env; view frame];
    // Games often attach the movie directly, without calling setFullscreen.
    // Treat only a view which actually fills its parent as fullscreen;
    // embedded video, thumbnails and arbitrarily transformed views stay intact.
    let parent_on_window: CGRect = msg![env; parent convertRect:parent_bounds toView:window];
    let window_bounds: CGRect = msg![env; window bounds];
    let fills_parent = rects_nearly_equal(frame, parent_bounds)
        || last_layout == Some(old_geometry);
    let covers_window = parent == window || rects_nearly_equal(parent_on_window, window_bounds);
    if !fullscreen && !automatic && !(fills_parent && covers_window) {
        return;
    }

    let (screen_angle, pose) = match env.window.as_ref() {
        Some(host_window) => {
            let matrix = host_window.compositor_rotation_matrix();
            let x = matrix.columns()[0];
            (x[1].atan2(x[0]), host_window.current_rotation())
        }
        None => return,
    };
    // Older engines may use an upright landscape framebuffer in a fixed
    // portrait UIWindow. In that case the compositor already has swapped
    // its canvas dimensions, so an unattached fullscreen movie must too.
    let upright_canvas = parent == window
        && pose.is_landscape()
        && screen_angle.abs() < 0.01
        && parent_bounds.size.width < parent_bounds.size.height;
    if !automatic
        && !upright_canvas
        && (!fullscreen || outside_window)
        && last_layout != Some(old_geometry)
        && is_rotated(old_geometry.2)
    {
        return;
    }
    let origin = CGPoint::default();
    let unit_x = CGPoint { x: 1.0, y: 0.0 };
    let unit_y = CGPoint { x: 0.0, y: 1.0 };
    let p0: CGPoint = msg![env; parent convertPoint:origin toView:window];
    let px: CGPoint = msg![env; parent convertPoint:unit_x toView:window];
    let py: CGPoint = msg![env; parent convertPoint:unit_y toView:window];
    let (xx, xy) = (px.x - p0.x, px.y - p0.y);
    let (yx, yy) = (py.x - p0.x, py.y - p0.y);
    // Only fix axis-aligned rotations, never reinterpret a scaled, skewed
    // or mirrored application transform as a fullscreen orientation.
    let parent_angle = xy.atan2(xx);
    let nearest = (parent_angle / std::f32::consts::FRAC_PI_2).round()
        * std::f32::consts::FRAC_PI_2;
    if !parent_angle.is_finite() || (parent_angle - nearest).abs() > 0.01
        || (xx.hypot(xy) - 1.0).abs() > 0.01
        || (yx.hypot(yy) - 1.0).abs() > 0.01
        || (xx * yy - xy * yx - 1.0).abs() > 0.01 {
        return;
    }
    let mut target_bounds = parent_bounds;
    if upright_canvas {
        target_bounds.size = CGSize {
            width: parent_bounds.size.height,
            height: parent_bounds.size.width,
        };
    }

    let requested_delta = requested.map_or(0.0, |requested| {
        pose.rotation_angle() - requested.rotation_angle()
    });
    let geometry = movie_geometry_in_parent(target_bounds, parent_angle, screen_angle, requested_delta);
    if fullscreen && env.objc.borrow::<MPMoviePlayerControllerHostObject>(player)
        .fullscreen_original_geometry.is_none() {
        env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player)
            .fullscreen_original_geometry = Some(old_geometry);
    }

    if last_layout != Some(geometry) {
        log!(
            "Movie orientation: player={player:?} pose={pose:?} requested={requested:?} parent={parent_bounds:?} parent_angle={parent_angle:.3} canvas_angle={screen_angle:.3} layout={geometry:?}"
        );
    }
    set_movie_view_geometry(env, view, geometry);
    env.objc.borrow_mut::<MPMoviePlayerControllerHostObject>(player)
        .last_movie_layout = Some(geometry);
}

/// Scaling changes the movie content within the app's view.
/// https://developer.apple.com/documentation/mediaplayer/mpmovieplayercontroller/scalingmode
fn apply_movie_scaling_mode(env: &mut Environment, view: id, mode: MPMovieScalingMode) {
    let gravity = match mode {
        MPMovieScalingModeNone => kCAGravityCenter,
        MPMovieScalingModeAspectFill => kCAGravityResizeAspectFill,
        MPMovieScalingModeFill => kCAGravityResize,
        _ => kCAGravityResizeAspect,
    };
    let layer: id = msg![env; view layer];
    let gravity = ns_string::get_static_str(env, gravity);
    () = msg![env; layer setContentsGravity:gravity];
}

/// Show the latest decoded frame of each playing movie in its player's view.
fn present_video_frames(env: &mut Environment) {
    let use_movie_player_fix = fix_movie_player_enabled(env);
    let players: Vec<id> = State::get(env).videos.keys().copied().collect();
    let mut frames = Vec::new();
    for player in players {
        let playback_time = {
            let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
            playback_position(host)
        };
        let frame = State::get(env)
            .videos
            .get_mut(&player)
            .and_then(|video| video.take_frame(playback_time));
        let Some(frame) = frame else {
            continue;
        };
        frames.push((player, frame));
    }

    for (player, frame) in frames {
        let view = env
            .objc
            .borrow::<MPMoviePlayerControllerHostObject>(player)
            .view;
        if view == nil {
            continue;
        }
        if !use_movie_player_fix {
            present_unparented_movie_view(env, player, view);
            let superview: id = msg![env; view superview];
            if superview == nil {
                continue;
            }
        }
        update_fullscreen_movie_view_frame(env, player, view);
        let layer: id = msg![env; view layer];
        let pts = frame.pts;
        crate::frameworks::core_animation::ca_eagl_layer::present_pixels(
            env,
            layer,
            frame.rgba,
            frame.width,
            frame.height,
        );
        let became_ready = {
            let host = env
                .objc
                .borrow_mut::<MPMoviePlayerControllerHostObject>(player);
            if host.ready_for_display {
                false
            } else {
                host.ready_for_display = true;
                true
            }
        };
        if use_movie_player_fix {
            set_movie_view_hidden(env, player, false);
        }
        if became_ready {
            enqueue(
                env,
                PendingNotification::ReadyForDisplayChange(player),
                Instant::now(),
            );
            let bounds: CGRect = msg![env; view bounds];
            log!(
                "MPMoviePlayerController {:?}: first video frame {}x{} at {:.3}s, view {:?}",
                player, frame.width, frame.height, pts, bounds
            );
        }
    }
}

pub(super) fn handle_players(env: &mut Environment) {
    present_video_frames(env);

    // Keep later events cancellable if an observer stops playback.
    let now = Instant::now();
    loop {
        let pending = &mut State::get(env).pending_notifications;
        let Some(&(_, deadline)) = pending.front() else {
            break;
        };
        if deadline > now {
            break;
        }
        let (notif, _) = pending.pop_front().unwrap();
        let player = notif.player();

        // A looping movie (`MPMovieRepeatModeOne`) never reaches its end, so
        // Apple's player never posts `PlaybackDidFinish` for it on its own;
        // it keeps playing until the app calls `stop`. Apps that play a
        // looping background movie behind their UI (e.g. BioShock's main
        // menu) treat an early "playback ended" as the movie being dismissed
        // and tear down that screen. The repeat mode is usually set after
        // `initWithContentURL:` has already queued the finish, so check it
        // here, at dispatch time.
        if let PendingNotification::PlaybackDidFinish {
            reason: MPMovieFinishReasonPlaybackEnded,
            ..
        } = notif
        {
            let host = env.objc.borrow::<MPMoviePlayerControllerHostObject>(player);
            if !env.options.skip_movie_player
                && host.repeat_mode == MPMovieRepeatModeOne
                && host.playback_state == MPMoviePlaybackStatePlaying
            {
                log_dbg!(
                    "MPMoviePlayerController {:?}: looping movie, not posting PlaybackDidFinish",
                    player
                );
                env.objc
                    .borrow_mut::<MPMoviePlayerControllerHostObject>(player)
                    .finish_scheduled = false;
                release(env, player);
                continue;
            }
        }

        // A movie event is a run-loop callback, just like an NSTimer.
        // Drain temporary objects such as UIApplication.windows snapshots
        // before the next event so they do not keep old windows alive.
        // https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/MemoryMgmt/Articles/mmAutoreleasePools.html
        let pool: id = msg_class![env; NSAutoreleasePool new];

        // For PlaybackDidFinish we must update playbackState BEFORE posting,
        // so observers that read [player playbackState] see Stopped.
        if matches!(notif, PendingNotification::PlaybackDidFinish { .. }) {
            let use_movie_player_fix = fix_movie_player_enabled(env);
            let host = env
                .objc
                .borrow_mut::<MPMoviePlayerControllerHostObject>(player);
            host.playback_state = MPMoviePlaybackStateStopped;
            host.clock_offset = 0.0;
            host.clock_started = None;
            host.playback_rate = 1.0;
            host.finish_scheduled = false;
            State::get(env).videos.remove(&player);
            if use_movie_player_fix || env.options.skip_movie_player {
                clear_movie_frame(env, player);
                set_movie_view_hidden(env, player, true);
            }
            stop_movie_audio(env, player);
            if !use_movie_player_fix {
                dismiss_unparented_movie_view(env, player);
            }
        }

        if matches!(notif, PendingNotification::PlaybackStateChange(_)) {
            start_video_if_playing(env, player);
            sync_movie_audio(env, player);
        }

        if let PendingNotification::PlaybackDidFinish { reason, .. } = notif {
            post_finish(env, player, reason);
        } else {
            let name = ns_string::get_static_str(env, notif.name());
            let center: id = msg_class![env; NSNotificationCenter defaultCenter];
            let _: () = msg![env; center postNotificationName:name object:player];
        }

        // Release the retain we took when queuing this notification.
        release(env, player);
        release(env, pool);
    }
}

fn post_finish(env: &mut Environment, player: id, reason: NSInteger) {
    let name = ns_string::get_static_str(env, MPMoviePlayerPlaybackDidFinishNotification);
    let center: id = msg_class![env; NSNotificationCenter defaultCenter];
    let reason_num: id = msg_class![env; NSNumber numberWithInt:(reason)];
    let reason_key = ns_string::get_static_str(env, MPMoviePlayerPlaybackDidFinishReasonUserInfoKey);
    let user_info: id = msg_class![env; NSDictionary
        dictionaryWithObject:reason_num
        forKey:reason_key];
    let _: () = msg![env; center postNotificationName:name object:player userInfo:user_info];
}

#[cfg(test)]
mod movie_player_tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn only_an_app_rotated_movie_counts_as_rotated() {
        for angle in [FRAC_PI_2, -FRAC_PI_2, 2.0 * FRAC_PI_2] {
            assert!(is_rotated(CGAffineTransform::make_rotation(angle)));
        }
        assert!(!is_rotated(CGAffineTransform::make_rotation(0.0)));
        assert!(!is_rotated(CGAffineTransform::make_scale(2.0, 2.0)));
    }

    #[test]
    fn play_preserves_a_failed_preloads_single_error_notification() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let env = &mut Environment::new_without_app(options, icon).unwrap();
        let pool: id = msg_class![env; NSAutoreleasePool new];
        let player: id = msg_class![env; MPMoviePlayerController new];
        () = msg![env; player play];
        () = msg![env; player play];
        let state: MPMoviePlaybackState = msg![env; player playbackState];
        assert_eq!(state, MPMoviePlaybackStateStopped);
        let pending = &State::get(env).pending_notifications;
        assert_eq!(pending.len(), 1);
        assert!(matches!(
            pending[0].0,
            PendingNotification::PlaybackDidFinish {
                player: target,
                reason: MPMovieFinishReasonPlaybackError,
            } if target == player
        ));
        cancel_pending_playback_finish(env, player);
        release(env, player);
        release(env, pool);
    }

    #[test]
    fn pause_then_stop_after_finish_keeps_the_player_stopped() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let env = &mut Environment::new_without_app(options, icon).unwrap();
        let pool: id = msg_class![env; NSAutoreleasePool new];
        let player: id = msg_class![env; MPMoviePlayerController new];
        let pending = State::get(env).pending_notifications.len();
        () = msg![env; player pause];
        let state: MPMoviePlaybackState = msg![env; player playbackState];
        assert_eq!(state, MPMoviePlaybackStateStopped);
        () = msg![env; player stop];
        assert_eq!(State::get(env).pending_notifications.len(), pending);
        release(env, player);
        release(env, pool);
    }

    #[test]
    fn movie_window_is_available_for_overlays_and_restores_the_key_window() {
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        let options = crate::options::Options {
            headless: true,
            popup_errors: false,
            ..Default::default()
        };
        let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
        let env = &mut Environment::new_without_app(options, icon).unwrap();
        let pool: id = msg_class![env; NSAutoreleasePool new];
        let app = crate::frameworks::uikit::ui_application::create_test_application(env);
        let screen: id = msg_class![env; UIScreen mainScreen];
        let bounds: CGRect = msg![env; screen bounds];
        let window: id = msg_class![env; UIWindow alloc];
        let window: id = msg![env; window initWithFrame:bounds];
        () = msg![env; window makeKeyAndVisible];
        let player: id = msg_class![env; MPMoviePlayerController new];
        let view = ensure_view(env, player);
        present_movie_window(env, player, view);
        let movie: id = msg![env; app keyWindow];
        assert_ne!(movie, window);
        assert_ne!(movie, nil);
        let actual: id = msg![env; view superview];
        assert_eq!(actual, movie);
        present_movie_window(env, player, view);
        let actual: id = msg![env; app keyWindow];
        assert_eq!(actual, movie);
        dismiss_unparented_movie_view(env, player);
        let actual: id = msg![env; app keyWindow];
        assert_eq!(actual, window);
        let actual: id = msg![env; view superview];
        assert_eq!(actual, nil);
        assert!(!env.framework_state.uikit.ui_view.ui_window.windows.contains(&movie));

        // A player with an embedded view leaves the app's hierarchy intact.
        () = msg![env; window addSubview:view];
        present_movie_window(env, player, view);
        let actual: id = msg![env; app keyWindow];
        assert_eq!(actual, window);
        let actual: id = msg![env; view superview];
        assert_eq!(actual, window);
        release(env, player);
        release(env, window);
        release(env, pool);
    }

    #[test]
    fn embedded_audio_fallback_uses_the_rate_it_can_play() {
        let end = playable_movie_end(None, None, Some(35.0), true);
        for request in [0.5, 2.0] {
            let rate = effective_movie_playback_rate(request, true);
            assert_eq!(rate, 1.0);
            assert_eq!(
                movie_finish_delay(end, 5.0, rate, false),
                Some(Duration::from_secs(30))
            );
        }
        let bounded_end = playable_movie_end(Some(12.0), None, Some(35.0), true);
        assert_eq!(
            movie_finish_delay(bounded_end, 5.0, 1.0, false),
            Some(Duration::from_secs(7))
        );
    }

    #[test]
    fn video_clock_keeps_valid_rates_and_defers_unrepresentably_slow_finish() {
        let end = playable_movie_end(None, Some(35.0), None, false);
        let fast = effective_movie_playback_rate(2.0, false);
        let tiny = effective_movie_playback_rate(f64::from(f32::MIN_POSITIVE), false);
        assert_eq!(
            movie_finish_delay(end, 5.0, fast, false),
            Some(Duration::from_secs(15))
        );
        assert_eq!(movie_finish_delay(end, 5.0, tiny, false), None);
    }

    #[test]
    fn skip_and_unplayable_media_keep_the_short_finish_deadline() {
        let fallback = Some(Duration::from_millis(150));
        let no_audio = playable_movie_end(None, None, Some(35.0), false);
        let unknown_duration = playable_movie_end(None, None, None, true);
        let playable = playable_movie_end(None, None, Some(35.0), true);

        assert_eq!(movie_finish_delay(no_audio, 0.0, 1.0, false), fallback);
        assert_eq!(
            movie_finish_delay(unknown_duration, 0.0, 1.0, false),
            fallback
        );
        assert_eq!(movie_finish_delay(playable, 0.0, 1.0, true), fallback);
    }

    #[test]
    fn legacy_landscape_movie_cancels_canvas_rotation_once() {
        let parent = CGRect {
            origin: CGPoint::default(),
            size: CGSize { width: 320.0, height: 480.0 },
        };
        for angle in [-FRAC_PI_2, FRAC_PI_2] {
            let (bounds, center, transform) = movie_geometry_in_parent(parent, 0.0, angle, 0.0);
            assert_eq!(bounds.size, CGSize { width: 480.0, height: 320.0 });
            assert_eq!(center, CGPoint { x: 160.0, y: 240.0 });
            let expected = CGAffineTransform::make_rotation(-angle);
            assert!((transform.a - expected.a).abs() < 0.0001);
            assert!((transform.b - expected.b).abs() < 0.0001);
        }
    }

    #[test]
    fn already_rotated_parent_and_modern_landscape_canvas_are_unchanged() {
        let parent = CGRect {
            origin: CGPoint::default(),
            size: CGSize { width: 480.0, height: 320.0 },
        };
        for (parent_angle, screen_angle) in [(0.0, 0.0), (-FRAC_PI_2, FRAC_PI_2), (FRAC_PI_2, -FRAC_PI_2)] {
            let (bounds, _, transform) = movie_geometry_in_parent(parent, parent_angle, screen_angle, 0.0);
            assert_eq!(bounds, parent);
            assert_eq!(transform, CGAffineTransform::make_rotation(0.0));
        }
    }
}
