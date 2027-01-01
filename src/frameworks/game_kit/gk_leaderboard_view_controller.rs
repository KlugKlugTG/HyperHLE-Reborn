/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0.
 * If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
#![allow(dead_code)]
//! `GKLeaderboardViewController`, `GKAchievementViewController` and
//! `GKGameCenterViewController`.
//!
//! The controllers are presented like all others, and [dashboard] is shown on
//! top while they are visible. When the player closes it, their delegates hear
//! of it, and dismiss them.

use crate::achievements::dashboard::{self, Owner, Page, Period};
use crate::achievements::{current_game, Provider};
use crate::frameworks::foundation::{ns_string, NSInteger};
use crate::Environment;
use crate::frameworks::uikit::ui_view_controller::UIViewControllerHostObject;
use crate::mem::Ptr;
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_send, msg_super, nil, objc_classes, release, retain, ClassExports,
    NSZonePtr,
};

type GKLeaderboardTimeScope = NSInteger;
type GKLeaderboardPlayerScope = NSInteger;

// GKLeaderboardTimeScope values
const GKLeaderboardTimeScopeToday: GKLeaderboardTimeScope = 0;
const GKLeaderboardTimeScopeWeek: GKLeaderboardTimeScope = 1;
const GKLeaderboardTimeScopeAllTime: GKLeaderboardTimeScope = 2;

// GKLeaderboardPlayerScope values
const GKLeaderboardPlayerScopeGlobal: GKLeaderboardPlayerScope = 0;
const GKLeaderboardPlayerScopeFriendsOnly: GKLeaderboardPlayerScope = 1;

// MARK: - GKLeaderboardViewController

#[derive(Default)]
struct GKLeaderboardViewControllerHostObject {
    superclass: UIViewControllerHostObject,
    /// GKLeaderboardViewControllerDelegate — weak reference
    leaderboard_delegate: id,
    /// NSString* — category filter
    category: id,
    time_scope: GKLeaderboardTimeScope,
}
impl_HostObject_with_superclass!(GKLeaderboardViewControllerHostObject);

// MARK: - GKFriendRequestComposeViewController

#[derive(Default)]
struct GKFriendRequestComposeViewControllerHostObject {
    superclass: UIViewControllerHostObject,
    /// GKFriendRequestComposeViewControllerDelegate — weak reference
    compose_view_delegate: id,
    /// NSString*
    message: id,
    /// NSInteger
    max_recipients: NSInteger,
}
impl_HostObject_with_superclass!(GKFriendRequestComposeViewControllerHostObject);

// MARK: - GKAchievementViewController

#[derive(Default)]
struct GKAchievementViewControllerHostObject {
    superclass: UIViewControllerHostObject,
    /// GKAchievementViewControllerDelegate — weak reference
    achievement_delegate: id,
}
impl_HostObject_with_superclass!(GKAchievementViewControllerHostObject);

// MARK: - GKGameCenterViewController

// `GKGameCenterViewController.h` of the OS X 10.8 SDK, which has the same
// interface: https://github.com/phracker/MacOSX-SDKs
type GKGameCenterViewControllerState = NSInteger;
const GKGameCenterViewControllerStateDefault: GKGameCenterViewControllerState = -1;
const GKGameCenterViewControllerStateLeaderboards: GKGameCenterViewControllerState = 0;
const GKGameCenterViewControllerStateAchievements: GKGameCenterViewControllerState = 1;

#[derive(Default)]
struct GKGameCenterViewControllerHostObject {
    superclass: UIViewControllerHostObject,
    /// GKGameCenterControllerDelegate — weak reference
    delegate: id,
    view_state: GKGameCenterViewControllerState,
    time_scope: GKLeaderboardTimeScope,
    /// NSString*
    category: id,
}
impl_HostObject_with_superclass!(GKGameCenterViewControllerHostObject);

/// The leaderboard with this name, or the list of all without one.
fn board_or_list(
    env: &mut Environment,
    category: id, // NSString*
    scope: GKLeaderboardTimeScope,
) -> Page {
    if category == nil {
        return Page::Leaderboards;
    }
    Page::Board {
        game: current_game(),
        provider: Provider::GameCenter,
        id: ns_string::to_rust_string(env, category).into_owned(),
        period: match scope {
            GKLeaderboardTimeScopeToday => Period::Today,
            GKLeaderboardTimeScopeWeek => Period::Week,
            _ => Period::AllTime,
        },
    }
}

fn show_dashboard(env: &mut Environment, controller: id, page: Page) {
    if !env.options.headless {
        dashboard::open(page, Some(Owner::ViewController(controller.to_bits())));
        return;
    }
    // Nobody could close it.
    let selector = env
        .objc
        .lookup_selector("_HyperHLE_dashboardDidClose")
        .unwrap();
    () = msg![env; controller performSelector:selector withObject:nil afterDelay:0.0];
}

/// The player has closed what was opened for a controller. It's still there:
/// otherwise its `viewWillDisappear:` would have said so.
pub fn dashboard_closed(env: &mut Environment, controller: u32) {
    let controller: id = Ptr::from_bits(controller);
    () = msg![env; controller _HyperHLE_dashboardDidClose];
}

/// Tells the delegate, whose job it is to dismiss the controller.
fn finish(env: &mut Environment, controller: id, delegate: id, method: &str) {
    if delegate != nil {
        let selector = env.objc.register_host_selector(method.to_string(), &mut env.mem);
        if msg![env; delegate respondsToSelector:selector] {
            () = msg_send(env, (delegate, selector, controller));
            return;
        }
    }
    // Games that set no delegate mustn't be stuck behind an empty view.
    () = msg![env; controller dismissModalViewControllerAnimated:true];
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

// =========================================================================
// GKLeaderboardViewController
// =========================================================================

@implementation GKLeaderboardViewController: UIViewController

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(GKLeaderboardViewControllerHostObject {
        time_scope: GKLeaderboardTimeScopeAllTime,
        ..Default::default()
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (())dealloc {
    let host = env.objc.borrow::<GKLeaderboardViewControllerHostObject>(this);
    let category = host.category;
    release(env, category);
    () = msg_super![env; this dealloc];
}

// MARK: Delegate

- (id)leaderboardDelegate {
    env.objc.borrow::<GKLeaderboardViewControllerHostObject>(this).leaderboard_delegate
}

- (())setLeaderboardDelegate:(id)delegate {
    // Weak reference — no retain.
    env.objc.borrow_mut::<GKLeaderboardViewControllerHostObject>(this)
        .leaderboard_delegate = delegate;
}

// MARK: Category

- (id)category {
    env.objc.borrow::<GKLeaderboardViewControllerHostObject>(this).category
}

- (())setCategory:(id)category {
    let old = env.objc.borrow::<GKLeaderboardViewControllerHostObject>(this).category;
    release(env, old);
    retain(env, category);
    env.objc.borrow_mut::<GKLeaderboardViewControllerHostObject>(this).category = category;
}

// MARK: Time scope

- (GKLeaderboardTimeScope)timeScope {
    env.objc.borrow::<GKLeaderboardViewControllerHostObject>(this).time_scope
}

- (())setTimeScope:(GKLeaderboardTimeScope)scope {
    env.objc.borrow_mut::<GKLeaderboardViewControllerHostObject>(this).time_scope = scope;
}

// MARK: Presentation

- (())viewWillAppear:(bool)animated {
    let host = env.objc.borrow::<GKLeaderboardViewControllerHostObject>(this);
    let (category, scope) = (host.category, host.time_scope);
    let page = board_or_list(env, category, scope);
    show_dashboard(env, this, page);
    () = msg_super![env; this viewWillAppear:animated];
}

- (())viewWillDisappear:(bool)animated {
    dashboard::close_for(Owner::ViewController(this.to_bits()));
    () = msg_super![env; this viewWillDisappear:animated];
}

- (())_HyperHLE_dashboardDidClose {
    let delegate = env.objc
        .borrow::<GKLeaderboardViewControllerHostObject>(this)
        .leaderboard_delegate;
    finish(env, this, delegate, "leaderboardViewControllerDidFinish:");
}

@end

// =========================================================================
// GKFriendRequestComposeViewController
// =========================================================================

@implementation GKFriendRequestComposeViewController: UIViewController

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKFriendRequestComposeViewControllerHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)init {
    this
}

- (())dealloc {
    let host = env.objc.borrow::<GKFriendRequestComposeViewControllerHostObject>(this);
    let message = host.message;
    release(env, message);
    // delegate is weak — no release
    env.objc.dealloc_object(this, &mut env.mem)
}

// MARK: Delegate

- (id)composeViewDelegate {
    env.objc.borrow::<GKFriendRequestComposeViewControllerHostObject>(this).compose_view_delegate
}

- (())setComposeViewDelegate:(id)delegate {
    // Weak reference — no retain.
    env.objc.borrow_mut::<GKFriendRequestComposeViewControllerHostObject>(this)
        .compose_view_delegate = delegate;
}

// MARK: Properties

- (id)message {
    env.objc.borrow::<GKFriendRequestComposeViewControllerHostObject>(this).message
}

- (())setMessage:(id)message {
    let old = env.objc.borrow::<GKFriendRequestComposeViewControllerHostObject>(this).message;
    release(env, old);
    retain(env, message);
    env.objc.borrow_mut::<GKFriendRequestComposeViewControllerHostObject>(this).message = message;
}

- (NSInteger)maxRecipients {
    env.objc.borrow::<GKFriendRequestComposeViewControllerHostObject>(this).max_recipients
}

- (())setMaxRecipients:(NSInteger)max_recipients {
    env.objc.borrow_mut::<GKFriendRequestComposeViewControllerHostObject>(this).max_recipients = max_recipients;
}

// MARK: Add Recipients

- (())addRecipientsWithPlayerIDs:(id)_playerIDs {
    // В эмуляторе реальная отправка не происходит, поэтому мы просто принимаем
    // данные
}

- (())addRecipientsWithEmailAddresses:(id)_emailAddresses {
}

- (())addRecipientWithPlayerID:(id)_playerID {
}

// MARK: Presentation & Lifecycle

- (())viewDidLoad {
    log!("GKFriendRequestComposeViewController viewDidLoad: stubbed (UI not shown)");
}

- (())viewWillAppear:(bool)_animated {
    log!("GKFriendRequestComposeViewController viewWillAppear: stubbed");

    // Эмуляция закрытия окна сразу после "открытия", чтобы игра не висела
    let delegate = env.objc
        .borrow::<GKFriendRequestComposeViewControllerHostObject>(this)
        .compose_view_delegate;

    if delegate != nil {
        let sel = env.objc.register_host_selector(
            "friendRequestComposeViewControllerDidFinish:".to_string(),
            &mut env.mem,
        );
        let responds: bool = msg![env; delegate respondsToSelector:sel];
        if responds {
            () = msg![env; delegate friendRequestComposeViewControllerDidFinish:this];
        }
    }
}

- (())viewDidAppear:(bool)_animated {
    // Уже "закрыто" в viewWillAppear — ничего не делаем.
}

- (())presentModalViewController:(id)_vc animated:(bool)_animated {
    log!("GKFriendRequestComposeViewController presentModalViewController: stubbed");
}

- (())dismissModalViewControllerAnimated:(bool)_animated {
    log!("GKFriendRequestComposeViewController dismissModalViewControllerAnimated: stubbed");
}

@end

// =========================================================================
// GKAchievementViewController
// =========================================================================

@implementation GKAchievementViewController: UIViewController

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKAchievementViewControllerHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (())dealloc {
    // delegate is weak — no release
    () = msg_super![env; this dealloc];
}

// MARK: Delegate

- (id)achievementDelegate {
    env.objc.borrow::<GKAchievementViewControllerHostObject>(this).achievement_delegate
}

- (())setAchievementDelegate:(id)delegate {
    // Weak reference — no retain.
    env.objc.borrow_mut::<GKAchievementViewControllerHostObject>(this)
        .achievement_delegate = delegate;
}

// MARK: Presentation

- (())viewWillAppear:(bool)animated {
    show_dashboard(env, this, Page::Achievements);
    () = msg_super![env; this viewWillAppear:animated];
}

- (())viewWillDisappear:(bool)animated {
    dashboard::close_for(Owner::ViewController(this.to_bits()));
    () = msg_super![env; this viewWillDisappear:animated];
}

- (())_HyperHLE_dashboardDidClose {
    let delegate = env.objc
        .borrow::<GKAchievementViewControllerHostObject>(this)
        .achievement_delegate;
    finish(env, this, delegate, "achievementViewControllerDidFinish:");
}

@end

// =========================================================================
// GKGameCenterViewController (iOS 6)
// =========================================================================

@implementation GKGameCenterViewController: UIViewController

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::new(GKGameCenterViewControllerHostObject {
        view_state: GKGameCenterViewControllerStateDefault,
        time_scope: GKLeaderboardTimeScopeAllTime,
        ..Default::default()
    });
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (())dealloc {
    let category = env.objc.borrow::<GKGameCenterViewControllerHostObject>(this).category;
    release(env, category);
    () = msg_super![env; this dealloc];
}

- (id)gameCenterDelegate {
    env.objc.borrow::<GKGameCenterViewControllerHostObject>(this).delegate
}
- (())setGameCenterDelegate:(id)delegate {
    // Weak reference: no retain.
    env.objc.borrow_mut::<GKGameCenterViewControllerHostObject>(this).delegate = delegate;
}

- (GKGameCenterViewControllerState)viewState {
    env.objc.borrow::<GKGameCenterViewControllerHostObject>(this).view_state
}
- (())setViewState:(GKGameCenterViewControllerState)state {
    env.objc.borrow_mut::<GKGameCenterViewControllerHostObject>(this).view_state = state;
}

- (GKLeaderboardTimeScope)leaderboardTimeScope {
    env.objc.borrow::<GKGameCenterViewControllerHostObject>(this).time_scope
}
- (())setLeaderboardTimeScope:(GKLeaderboardTimeScope)scope {
    env.objc.borrow_mut::<GKGameCenterViewControllerHostObject>(this).time_scope = scope;
}

- (id)leaderboardCategory {
    env.objc.borrow::<GKGameCenterViewControllerHostObject>(this).category
}
- (())setLeaderboardCategory:(id)category { // NSString*
    let category: id = msg![env; category copy];
    let host = env.objc.borrow_mut::<GKGameCenterViewControllerHostObject>(this);
    let old = std::mem::replace(&mut host.category, category);
    release(env, old);
}
// The new name since iOS 7.
- (id)leaderboardIdentifier {
    msg![env; this leaderboardCategory]
}
- (())setLeaderboardIdentifier:(id)identifier { // NSString*
    msg![env; this setLeaderboardCategory:identifier]
}

- (())viewWillAppear:(bool)animated {
    let host = env.objc.borrow::<GKGameCenterViewControllerHostObject>(this);
    let (state, category, scope) = (host.view_state, host.category, host.time_scope);
    let page = match state {
        GKGameCenterViewControllerStateLeaderboards => board_or_list(env, category, scope),
        GKGameCenterViewControllerStateAchievements => Page::Achievements,
        _ => Page::Game(current_game()),
    };
    show_dashboard(env, this, page);
    () = msg_super![env; this viewWillAppear:animated];
}

- (())viewWillDisappear:(bool)animated {
    dashboard::close_for(Owner::ViewController(this.to_bits()));
    () = msg_super![env; this viewWillDisappear:animated];
}

- (())_HyperHLE_dashboardDidClose {
    let delegate = env.objc.borrow::<GKGameCenterViewControllerHostObject>(this).delegate;
    finish(env, this, delegate, "gameCenterViewControllerDidFinish:");
}

@end

};
