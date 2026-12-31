//! `GKMatchmaker` — matchmaking singleton.
//!
//! touchHLE has no Game Center connectivity, so matchmaking can never
//! actually find peers. The singleton is nevertheless a real object:
//! games call `[GKMatchmaker sharedMatchmaker]` during start-up and then
//! register matchmaking handlers / query properties. Returning `nil`
//! (the previous unimplemented-class behaviour) made some games conclude
//! Game Center is broken and skip otherwise-working features.
//!
//! Asynchronous APIs (`startMatchableRequestWithCompletionHandler:`,
//! `findMatchForRequest:withCompletionHandler:` etc.) invoke their
//! completion block with `nil` match / a GKError so games take their
//! "no match available" path promptly instead of waiting forever.

use crate::abi::{CallFromHost, GuestFunction};
use crate::frameworks::foundation::{NSInteger, NSUInteger};
use crate::frameworks::game_kit::gk_local_player::make_no_connection_error;
use crate::frameworks::uikit::ui_view_controller::UIViewControllerHostObject;
use crate::mem::{ConstVoidPtr, MutPtr, Ptr};
use crate::objc::{
    id, impl_HostObject_with_superclass, msg, msg_class, msg_super, nil, objc_classes, release,
    retain, ClassExports, HostObject, NSZonePtr,
};
use crate::Environment;

/// Apple Block ABI: word offset 3 (== byte offset 12) of a block struct
/// holds its `invoke` function pointer.
/// <https://clang.llvm.org/docs/Block-ABI-Apple.html>
const BLOCK_INVOKE_WORD_OFFSET: u32 = 3;

fn block_invoke(env: &mut Environment, block: id) -> Option<GuestFunction> {
    if block == nil {
        return None;
    }
    let block_ptr: MutPtr<u32> = Ptr::from_bits(block.to_bits());
    let invoke_addr: u32 = env.mem.read(block_ptr + BLOCK_INVOKE_WORD_OFFSET);
    if invoke_addr == 0 {
        log!(
            "Warning: GKMatchmaker block {:?} has NULL invoke pointer; not calling.",
            block
        );
        return None;
    }
    Some(GuestFunction::from_addr_with_thumb_bit(invoke_addr))
}

/// Invoke an ObjC block with the signature `void (^)(GKMatch *, NSError *)`
/// or `void (^)(GKMatchRequest *, NSError *)` — second argument is
/// an `NSError`, first is `nil`.
fn invoke_match_error_block(env: &mut Environment, block: id) {
    let Some(invoke) = block_invoke(env, block) else {
        return;
    };
    let error = make_no_connection_error(env);
    let block_arg: ConstVoidPtr = Ptr::from_bits(block.to_bits()).cast_const();
    <GuestFunction as CallFromHost<(), (ConstVoidPtr, id, id)>>::call_from_host(
        &invoke,
        env,
        (block_arg, nil, error),
    );
}

/// Invoke an ObjC block with the signature `void (^)(NSError *)`.
fn invoke_error_block(env: &mut Environment, block: id) {
    let Some(invoke) = block_invoke(env, block) else {
        return;
    };
    let error = make_no_connection_error(env);
    let block_arg: ConstVoidPtr = Ptr::from_bits(block.to_bits()).cast_const();
    <GuestFunction as CallFromHost<(), (ConstVoidPtr, id)>>::call_from_host(
        &invoke,
        env,
        (block_arg, error),
    );
}

/// Invoke an ObjC block with the signature `void (^)(NSInteger, NSError *)`.
fn invoke_activity_block(env: &mut Environment, block: id) {
    let Some(invoke) = block_invoke(env, block) else {
        return;
    };
    let error = make_no_connection_error(env);
    let block_arg: ConstVoidPtr = Ptr::from_bits(block.to_bits()).cast_const();
    <GuestFunction as CallFromHost<(), (ConstVoidPtr, NSInteger, id)>>::call_from_host(
        &invoke,
        env,
        (block_arg, 0, error),
    );
}

#[derive(Default)]
struct GKMatchmakerHostObject;

impl HostObject for GKMatchmakerHostObject {}

#[derive(Default)]
struct GKMatchRequestHostObject {
    min_players: NSUInteger,
    max_players: NSUInteger,
    default_number_of_players: NSUInteger,
    player_group: NSUInteger,
    player_attributes: u32,
    /// NSArray*
    players_to_invite: id,
    /// NSString*
    invite_message: id,
}
impl HostObject for GKMatchRequestHostObject {}

#[derive(Default)]
struct GKMatchmakerViewControllerHostObject {
    superclass: UIViewControllerHostObject,
    /// GKMatchmakerViewControllerDelegate, a weak reference.
    delegate: id,
    /// GKMatchRequest*
    request: id,
    /// NSString*
    message: id,
    is_hosted: bool,
}
impl_HostObject_with_superclass!(GKMatchmakerViewControllerHostObject);

/// Singleton cache for `[GKMatchmaker sharedMatchmaker]`.
#[derive(Default)]
pub struct State {
    matchmaker: Option<id>,
    /// A block that isn't called, since nobody can send an invitation.
    invite_handler: Option<id>,
}

impl State {
    fn get(env: &mut Environment) -> &mut State {
        &mut env.framework_state.game_kit.matchmaker
    }
}

pub const CLASSES: ClassExports = objc_classes! {

(env, this, _cmd);

@implementation GKMatchmaker: NSObject

// + (GKMatchmaker *)sharedMatchmaker
+ (id)sharedMatchmaker {
    if let Some(matchmaker) = State::get(env).matchmaker {
        return matchmaker;
    }
    let new: id = msg_class![env; GKMatchmaker alloc];
    let matchmaker: id = msg![env; new init];
    State::get(env).matchmaker = Some(matchmaker);
    matchmaker
}

// The singleton is intentionally immortal (like GKLocalPlayer's), so
// `-release` is a no-op.
- (())release {
}

- (id)retain {
    this
}

// https://developer.apple.com/documentation/gamekit/gkmatchmaker/invitehandler
- (id)inviteHandler {
    State::get(env).invite_handler.unwrap_or(nil)
}
- (())setInviteHandler:(id)handler {
    let handler: id = msg![env; handler copy];
    let old = State::get(env).invite_handler.replace(handler);
    release(env, old.unwrap_or(nil));
}

// - (void)startBrowsingForPlayers:(void (^)(NSArray<GKPlayer *> *, ...))...
- (())startBrowsingForPlayers:(id)_handler {
    log!("GKMatchmaker startBrowsingForPlayers: stubbed (no peers in offline mode)");
}

- (())stopBrowsingForPlayers {
}

// - (void)startMatchableRequest... (iOS 6+, private-ish but used by some
// engines); completion signature varies, so we only accept the common
// `void (^)(GKMatch *, NSError *)` shape via findMatchForRequest below.

// - (void)findMatchForRequest:(GKMatchRequest *)request
//       withCompletionHandler:(void (^)(GKMatch *, NSError *))handler
- (())findMatchForRequest:(id)_request
    withCompletionHandler:(id)handler {
    log!("GKMatchmaker findMatchForRequest:withCompletionHandler: stubbed (offline)");
    if handler != nil {
        invoke_match_error_block(env, handler);
    }
}

// - (void)findPlayersForHostedMatchRequest:(GKMatchRequest *)request
//                    withCompletionHandler:(void (^)(NSArray *, NSError *))handler
- (())findPlayersForHostedMatchRequest:(id)_request
                 withCompletionHandler:(id)handler {
    log!("GKMatchmaker findPlayersForHostedMatchRequest: stubbed (offline)");
    if handler != nil {
        invoke_match_error_block(env, handler);
    }
}

// - (void)cancel {
- (())cancel {
}

// - (void)queryPlayerGroupActivity:(NSUInteger)group
//            withCompletionHandler:(void (^)(NSInteger, NSError *))handler
- (())queryPlayerGroupActivity:(u32)_group
         withCompletionHandler:(id)handler {
    log!("GKMatchmaker queryPlayerGroupActivity:withCompletionHandler: stubbed");
    if handler != nil {
        invoke_activity_block(env, handler);
    }
}

// - (void)queryActivityStartingWithInvite:(GKInvite *)invite
//                   withCompletionHandler:(void (^)(NSInteger, NSError *))handler
- (())queryActivityStartingWithInvite:(id)_invite
                withCompletionHandler:(id)handler {
    log!("GKMatchmaker queryActivityStartingWithInvite: stubbed");
    if handler != nil {
        invoke_activity_block(env, handler);
    }
}

// - (void)invitePlayer:(GKPlayer *)player { ... } (block-tail variants
// exist across SDK versions; ignore them all)
- (())invitePlayer:(id)_player {
}

- (())cancelInvite:(id)_player {
}

// - (void)loadMatchDataWithCompletionHandler:(void (^)(NSData *, NSError *))handler
- (())loadMatchDataWithCompletionHandler:(id)handler {
    log!("GKMatchmaker loadMatchDataWithCompletionHandler: stubbed (empty)");
    if handler == nil {
        return;
    }
    let empty_data: id = msg_class![env; NSData data];
    let Some(invoke) = block_invoke(env, handler) else {
        return;
    };
    let error = make_no_connection_error(env);
    let block_arg: ConstVoidPtr = Ptr::from_bits(handler.to_bits()).cast_const();
    <GuestFunction as CallFromHost<(), (ConstVoidPtr, id, id)>>::call_from_host(
        &invoke,
        env,
        (block_arg, empty_data, error),
    );
}

// - (BOOL)isInvitable:(GKPlayer *)player
- (bool)isInvitable:(id)_player {
    false
}

// - (void)addPlayersToMatch:(GKMatch *)match
//   players:(NSArray *)playersToInvite
//   withCompletionHandler:(void (^)(NSError *))handler
- (())addPlayersToMatch:(id)_match
                players:(id)_players
  withCompletionHandler:(id)handler {
    log!("GKMatchmaker addPlayersToMatch: stubbed");
    if handler != nil {
        invoke_error_block(env, handler);
    }
}

// - (void)finishMatchmakingForMatch:(GKMatch *)match
- (())finishMatchmakingForMatch:(id)_match {
}

// - (void)match:(GKMatch *)match didFail:(NSError *)error (delegate-style)
- (())match:(id)_match didFail:(id)_error {
}

@end

// What the game wants to play:
// https://developer.apple.com/documentation/gamekit/gkmatchrequest
@implementation GKMatchRequest: NSObject

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKMatchRequestHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

// GKMatchTypePeerToPeer, GKMatchTypeHosted and GKMatchTypeTurnBased. The
// numbers are from the same documentation.
+ (NSUInteger)maxPlayersAllowedForMatchOfType:(NSUInteger)match_type {
    if match_type == 0 { 4 } else { 16 }
}

- (())dealloc {
    let host = env.objc.borrow::<GKMatchRequestHostObject>(this);
    let (players, message) = (host.players_to_invite, host.invite_message);
    release(env, players);
    release(env, message);
    env.objc.dealloc_object(this, &mut env.mem)
}

- (NSUInteger)minPlayers {
    env.objc.borrow::<GKMatchRequestHostObject>(this).min_players
}
- (())setMinPlayers:(NSUInteger)value {
    env.objc.borrow_mut::<GKMatchRequestHostObject>(this).min_players = value;
}
- (NSUInteger)maxPlayers {
    env.objc.borrow::<GKMatchRequestHostObject>(this).max_players
}
- (())setMaxPlayers:(NSUInteger)value {
    env.objc.borrow_mut::<GKMatchRequestHostObject>(this).max_players = value;
}
- (NSUInteger)defaultNumberOfPlayers {
    env.objc.borrow::<GKMatchRequestHostObject>(this).default_number_of_players
}
- (())setDefaultNumberOfPlayers:(NSUInteger)value {
    env.objc.borrow_mut::<GKMatchRequestHostObject>(this).default_number_of_players = value;
}
- (NSUInteger)playerGroup {
    env.objc.borrow::<GKMatchRequestHostObject>(this).player_group
}
- (())setPlayerGroup:(NSUInteger)value {
    env.objc.borrow_mut::<GKMatchRequestHostObject>(this).player_group = value;
}
- (u32)playerAttributes {
    env.objc.borrow::<GKMatchRequestHostObject>(this).player_attributes
}
- (())setPlayerAttributes:(u32)value {
    env.objc.borrow_mut::<GKMatchRequestHostObject>(this).player_attributes = value;
}
- (id)playersToInvite {
    env.objc.borrow::<GKMatchRequestHostObject>(this).players_to_invite
}
- (())setPlayersToInvite:(id)value {
    retain(env, value);
    let host = env.objc.borrow_mut::<GKMatchRequestHostObject>(this);
    let old = std::mem::replace(&mut host.players_to_invite, value);
    release(env, old);
}
- (id)inviteMessage {
    env.objc.borrow::<GKMatchRequestHostObject>(this).invite_message
}
- (())setInviteMessage:(id)value {
    retain(env, value);
    let host = env.objc.borrow_mut::<GKMatchRequestHostObject>(this);
    let old = std::mem::replace(&mut host.invite_message, value);
    release(env, old);
}

@end

// Looks for other players. There are none here, so it tells the game that it
// couldn't connect, like an iPhone without a connection. The delegate then
// has to dismiss it:
// https://developer.apple.com/documentation/gamekit/gkmatchmakerviewcontrollerdelegate
@implementation GKMatchmakerViewController: UIViewController

+ (id)allocWithZone:(NSZonePtr)_zone {
    let host_object = Box::<GKMatchmakerViewControllerHostObject>::default();
    env.objc.alloc_object(this, host_object, &mut env.mem)
}

- (id)initWithMatchRequest:(id)request {
    let this: id = msg![env; this init];
    if this != nil {
        retain(env, request);
        env.objc.borrow_mut::<GKMatchmakerViewControllerHostObject>(this).request = request;
    }
    this
}
- (id)initWithInvite:(id)_invite { // GKInvite*
    msg![env; this init]
}

- (())dealloc {
    let host = env.objc.borrow::<GKMatchmakerViewControllerHostObject>(this);
    let (request, message) = (host.request, host.message);
    release(env, request);
    release(env, message);
    () = msg_super![env; this dealloc];
}

- (id)matchRequest {
    env.objc.borrow::<GKMatchmakerViewControllerHostObject>(this).request
}
- (id)matchmakerDelegate {
    env.objc.borrow::<GKMatchmakerViewControllerHostObject>(this).delegate
}
- (())setMatchmakerDelegate:(id)value {
    env.objc.borrow_mut::<GKMatchmakerViewControllerHostObject>(this).delegate = value;
}
- (id)defaultInvitationMessage {
    env.objc.borrow::<GKMatchmakerViewControllerHostObject>(this).message
}
- (())setDefaultInvitationMessage:(id)value {
    retain(env, value);
    let host = env.objc.borrow_mut::<GKMatchmakerViewControllerHostObject>(this);
    let old = std::mem::replace(&mut host.message, value);
    release(env, old);
}
- (bool)isHosted {
    env.objc.borrow::<GKMatchmakerViewControllerHostObject>(this).is_hosted
}
- (())setHosted:(bool)value {
    env.objc.borrow_mut::<GKMatchmakerViewControllerHostObject>(this).is_hosted = value;
}
// There are no such players.
- (())addPlayersToMatch:(id)_match {}
- (())setHostedPlayerReady:(id)_player {}
- (())setHostedPlayer:(id)_player connected:(bool)_is_connected {}

- (())viewDidAppear:(bool)animated {
    () = msg_super![env; this viewDidAppear:animated];
    // Not at once: the game might not expect it before it has presented this.
    let selector = env.objc.lookup_selector("_HyperHLE_findsNoPlayers").unwrap();
    () = msg![env; this performSelector:selector withObject:nil afterDelay:0.5];
}

// The delegate may be gone after this.
- (())viewWillDisappear:(bool)animated {
    () = msg_class![env; NSObject cancelPreviousPerformRequestsWithTarget:this];
    () = msg_super![env; this viewWillDisappear:animated];
}

- (())_HyperHLE_findsNoPlayers {
    let presenter: id = msg![env; this presentingViewController];
    let delegate = env.objc.borrow::<GKMatchmakerViewControllerHostObject>(this).delegate;
    let selector = env.objc.lookup_selector("matchmakerViewController:didFailWithError:").unwrap();
    if delegate != nil && msg![env; delegate respondsToSelector:selector] {
        let error = make_no_connection_error(env);
        () = msg![env; delegate matchmakerViewController:this didFailWithError:error];
    } else if presenter != nil {
        // The game mustn't be stuck behind an empty view.
        () = msg![env; presenter dismissModalViewControllerAnimated:true];
    }
}

@end

// https://developer.apple.com/documentation/gamekit/gkvoicechat
@implementation GKVoiceChat: NSObject

+ (bool)isVoIPAllowed {
    false
}

@end

};
