/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Listens to the achievement libraries that are part of the games.
//!
//! Games contain the client code of services like OpenFeint. The services are
//! gone, but the code still runs: the game calls the same methods as always
//! when the player earns something. This replaces the implementations of those
//! methods by ones that note the arguments and then continue with the original
//! code. The game's files aren't modified and neither side can notice it, so
//! this works with every version of a library that has the method.
//!
//! The signatures are from the public headers of the libraries:
//! - OpenFeint: `OFAchievementService.h`, `OFHighScoreService.h`
//!   <https://github.com/trishume/SquareGame>,
//!   <https://github.com/stuartcarnie/c64iphone>
//! - Crystal: `CrystalSession.h` <https://github.com/srr313/PinataSmash-Open>
//! - GREE: `GreeAchievement.h`, `GreeScore.h`
//!   <https://github.com/wiz-r/numbers>
//! - Heyzap: `HeyzapSDK.h` <https://github.com/Trifectgaming/EdgeOnlineChallenge>

use super::dashboard::{self, Owner, Page, Period};
use super::{Definition, LeaderboardDefinition, Provider, Score, Source};
use crate::abi::{CallFromGuest, GuestFunction};
use crate::cpu::Cpu;
use crate::frameworks::foundation::{ns_string, NSUInteger};
use crate::mem::{ConstPtr, Mem, Ptr};
use crate::objc::{id, msg, nil, HostIMP, ObjC, IMP};
use crate::Environment;
use std::any::TypeId;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// What a method that is listened to means.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Report {
    /// Opens the library's own screens. The original method isn't called,
    /// because those need a server that is gone. [super::dashboard] is there
    /// instead.
    CrystalDashboard,
    /// The library gets its delegate, which wants to know when its screens
    /// are closed.
    CrystalStart,
    /// The first argument is the identifier of an achievement, and the
    /// selector may have a part for the percentage.
    OpenFeintAchievement,
    OpenFeintScore,
    CrystalAchievement,
    CrystalProgress,
    CrystalScore,
    /// The receiver is the achievement.
    GreeAchievement,
    /// The receiver is the score.
    GreeScore,
    HeyzapAchievements,
}

struct Rule {
    class: &'static str,
    is_class_method: bool,
    /// The selector, or its beginning if it ends with an asterisk. The
    /// versions of a library differ in the later parts.
    selector: &'static str,
    report: Report,
}

const fn rule(
    class: &'static str,
    is_class_method: bool,
    selector: &'static str,
    report: Report,
) -> Rule {
    Rule {
        class,
        is_class_method,
        selector,
        report,
    }
}

const RULES: &[Rule] = &[
    rule(
        "CrystalSession",
        true,
        "initWithAppID:delegate:*",
        Report::CrystalStart,
    ),
    rule(
        "CrystalSession",
        true,
        "activateCrystalUI*",
        Report::CrystalDashboard,
    ),
    // OFAchievement calls these too.
    rule(
        "OFAchievementService",
        true,
        "unlockAchievement:*",
        Report::OpenFeintAchievement,
    ),
    rule(
        "OFAchievementService",
        true,
        "queueUnlockedAchievement:",
        Report::OpenFeintAchievement,
    ),
    rule(
        "OFAchievementService",
        true,
        "updateAchievement:andPercentComplete:*",
        Report::OpenFeintAchievement,
    ),
    rule(
        "OFAchievementService",
        true,
        "queueUpdateAchievement:andPercentComplete:*",
        Report::OpenFeintAchievement,
    ),
    // OFHighScore calls these too.
    rule(
        "OFHighScoreService",
        true,
        "setHighScore:*",
        Report::OpenFeintScore,
    ),
    rule(
        "CrystalSession",
        true,
        "postAchievement:wasObtained:*",
        Report::CrystalAchievement,
    ),
    rule(
        "CrystalSession",
        true,
        "postAchievementProgressWithCrystalId:gameCenterId:percentageComplete:*",
        Report::CrystalProgress,
    ),
    rule(
        "CrystalSession",
        true,
        "postLeaderboardResult:forLeaderboardId:*",
        Report::CrystalScore,
    ),
    rule(
        "GreeAchievement",
        false,
        "unlockWithBlock:",
        Report::GreeAchievement,
    ),
    rule("GreeScore", false, "submitWithBlock:", Report::GreeScore),
    rule(
        "HeyzapSDK",
        false,
        "unlockAchievementsWithIDs:*",
        Report::HeyzapAchievements,
    ),
    rule(
        "HeyzapSDK",
        false,
        "silentlyUnlockAchievements:",
        Report::HeyzapAchievements,
    ),
];

impl Rule {
    fn matches(&self, selector: &str) -> bool {
        match self.selector.strip_suffix('*') {
            Some(start) => selector.starts_with(start),
            None => selector == self.selector,
        }
    }
}

/// A method implementation that listens and then runs the original one.
struct Listener {
    original: GuestFunction,
    selector: String,
    report: Report,
}

impl CallFromGuest for Listener {
    fn call_from_guest(&self, env: &mut Environment) {
        let regs = *env.cpu.regs();
        listen(env, self.report, &self.selector);
        // Reading the arguments may have run guest code.
        env.cpu.regs_mut().copy_from_slice(&regs);
        if self.report == Report::CrystalDashboard {
            // It returns nothing.
            return;
        }
        if env.is_direct_guest_call() {
            // The same as for other guest methods, see `objc_msgSend_inner`.
            env.cpu.branch(self.original);
            env.note_guest_control_flow_redirect();
        } else {
            self.original.call_without_pushing_stack_frame(env);
        }
    }
}

impl HostIMP for Listener {
    fn type_info(&self) -> (TypeId, &'static str) {
        (TypeId::of::<Listener>(), "guest method with a listener")
    }
    fn type_encoding(&self) -> String {
        // The encoding from the game is still in the class.
        String::new()
    }
    fn replaces_guest_method(&self) -> bool {
        true
    }
}

/// Installs the listeners. Must be called when the classes and categories of
/// the game are registered.
pub fn install(objc: &mut ObjC, mem: &Mem) {
    let mut count = 0;
    for class_name in [
        "OFAchievementService",
        "OFHighScoreService",
        "CrystalSession",
        "GreeAchievement",
        "GreeScore",
        "HeyzapSDK",
    ] {
        for is_class_method in [true, false] {
            count += objc.replace_guest_methods(
                class_name,
                is_class_method,
                mem,
                |selector, original| {
                    let rule = RULES.iter().find(|rule| {
                        rule.class == class_name
                            && rule.is_class_method == is_class_method
                            && rule.matches(selector)
                    })?;
                    // There are a few of them, for the whole time that the
                    // game runs, and methods can be passed on by swizzling.
                    let listener: &'static dyn HostIMP = Box::leak(Box::new(Listener {
                        original,
                        selector: selector.to_string(),
                        report: rule.report,
                    }));
                    Some(IMP::Host(listener))
                },
            );
        }
    }
    if count > 0 {
        log!("Achievements: listening to {count} methods of the game's achievement library.");
    }
}

/// Reads the arguments of a method one after the other. Like in all of iOS's
/// 32-bit ABI, 64-bit values aren't aligned to even registers.
/// <https://developer.apple.com/library/archive/documentation/Xcode/Conceptual/iPhoneOSABIReference/Articles/ARMv6FunctionCallingConventions.html>
struct Arguments {
    regs: [u32; 16],
    next: usize,
}

impl Arguments {
    fn new(env: &Environment) -> Self {
        Arguments {
            regs: *env.cpu.regs(),
            // Skip the receiver and the selector.
            next: 2,
        }
    }
    fn word(&mut self, mem: &Mem) -> u32 {
        let index = self.next;
        self.next += 1;
        if index < 4 {
            return self.regs[index];
        }
        let stack: ConstPtr<u32> = Ptr::from_bits(self.regs[Cpu::SP]);
        mem.read(stack + (index as u32 - 4))
    }
    fn long(&mut self, mem: &Mem) -> u64 {
        let low = self.word(mem);
        u64::from(low) | u64::from(self.word(mem)) << 32
    }
    fn double(&mut self, mem: &Mem) -> f64 {
        f64::from_bits(self.long(mem))
    }
    fn string(&mut self, env: &mut Environment) -> Option<String> {
        let string: id = Ptr::from_bits(self.word(&env.mem));
        to_string(env, string)
    }
}

/// Games may pass anything. Only accept what really is a string.
fn to_string(env: &mut Environment, object: id) -> Option<String> {
    if object == nil {
        return None;
    }
    let class = env.objc.get_known_class("NSString", &mut env.mem);
    let is_string: bool = msg![env; object isKindOfClass:class];
    is_string.then(|| ns_string::to_rust_string(env, object).into_owned())
}

fn leaderboard(id: String, lowest_first: bool) -> LeaderboardDefinition {
    LeaderboardDefinition {
        id,
        title: String::new(),
        lowest_first,
        position: 0,
        source: Source::Reported,
    }
}

/// `definition` with the description that the game has for an achievement.
fn described(id: &str, description: Option<String>) -> Option<Definition> {
    description.filter(|text| !text.is_empty()).map(|text| {
        // Crystal only has one text.
        // <https://github.com/srr313/PinataSmash-Open>
        Definition::new(id, &text, Source::Reported)
    })
}

/// Like in the libraries themselves, delegates aren't retained.
static CRYSTAL_DELEGATE: AtomicU32 = AtomicU32::new(0);
static OPENFEINT_DELEGATE: AtomicU32 = AtomicU32::new(0);
static IS_OPENFEINT_OPEN: AtomicBool = AtomicBool::new(false);

/// The names of the methods tell which page they open.
fn page_for(selector: &str) -> Page {
    if selector.contains("Leaderboard") {
        Page::Leaderboards
    } else if selector.contains("Achievements") {
        Page::Achievements
    } else {
        Page::Game(super::current_game())
    }
}

fn board_page(provider: Provider, id: String) -> Page {
    Page::Board {
        game: super::current_game(),
        provider,
        id,
        period: Period::AllTime,
    }
}

fn open_or_finish(env: &mut Environment, page: Page, owner: Owner) {
    // Nobody could close it.
    if env.options.headless {
        dashboard_closed(env, owner);
    } else {
        dashboard::open(page, Some(owner));
    }
}

/// Calls a method without arguments that is optional for a delegate.
fn tell(env: &mut Environment, delegate: id, method: &str) {
    let _: id = ask(env, delegate, method);
}
fn ask(env: &mut Environment, delegate: id, method: &str) -> id {
    if delegate == nil {
        return nil;
    }
    let selector = env
        .objc
        .register_host_selector(method.to_string(), &mut env.mem);
    if msg![env; delegate respondsToSelector:selector] {
        crate::objc::msg_send(env, (delegate, selector))
    } else {
        nil
    }
}

/// What a game asks of OpenFeint's main class, which HyperHLE disables (see
/// `substitute_classes`): it would only wait for its server.
/// `OpenFeint.h`, `OpenFeint+Dashboard.h`, `OFDelegatesContainer.h`:
/// <https://github.com/stuartcarnie/c64iphone>
fn openfeint_message(env: &mut Environment, selector: &str) {
    let mut arguments = Arguments::new(env);
    if selector.starts_with("initializeWithProductKey:") && selector.ends_with("andDelegates:") {
        // The parts between differ between the versions of the library.
        let count = selector.matches(':').count();
        let container = (0..count).map(|_| arguments.word(&env.mem)).last();
        let container: id = Ptr::from_bits(container.unwrap_or(0));
        let delegate = ask(env, container, "openFeintDelegate");
        OPENFEINT_DELEGATE.store(delegate.to_bits(), Ordering::Relaxed);
    } else if selector == "dismissDashboard" {
        dashboard::close_for(Owner::OpenFeint);
        dashboard_closed(env, Owner::OpenFeint);
    } else if selector.starts_with("launchDashboard") {
        let argument: id = if selector.contains(':') {
            Ptr::from_bits(arguments.word(&env.mem))
        } else {
            nil
        };
        if selector == "launchDashboardWithDelegate:" {
            OPENFEINT_DELEGATE.store(argument.to_bits(), Ordering::Relaxed);
        }
        let page = if selector == "launchDashboardWithHighscorePage:" {
            match to_string(env, argument) {
                Some(id) => board_page(Provider::OpenFeint, id),
                None => Page::Leaderboards,
            }
        } else {
            page_for(selector)
        };
        // Games pause in these. <https://github.com/stuartcarnie/c64iphone>
        let delegate = Ptr::from_bits(OPENFEINT_DELEGATE.load(Ordering::Relaxed));
        tell(env, delegate, "dashboardWillAppear");
        tell(env, delegate, "dashboardDidAppear");
        IS_OPENFEINT_OPEN.store(true, Ordering::Relaxed);
        open_or_finish(env, page, Owner::OpenFeint);
    }
}

/// The player has closed the dashboard that was opened for a library.
pub(super) fn dashboard_closed(env: &mut Environment, owner: Owner) {
    match owner {
        Owner::OpenFeint => {
            if !IS_OPENFEINT_OPEN.swap(false, Ordering::Relaxed) {
                return;
            }
            let delegate = Ptr::from_bits(OPENFEINT_DELEGATE.load(Ordering::Relaxed));
            tell(env, delegate, "dashboardWillDisappear");
            tell(env, delegate, "dashboardDidDisappear");
        }
        Owner::Crystal => {
            let delegate = Ptr::from_bits(CRYSTAL_DELEGATE.load(Ordering::Relaxed));
            tell(env, delegate, "crystalUiDeactivated");
        }
        Owner::ViewController(_) => (),
    }
}

fn listen(env: &mut Environment, report: Report, selector: &str) {
    let mut arguments = Arguments::new(env);
    match report {
        Report::CrystalStart => {
            let _app = arguments.word(&env.mem);
            let delegate = arguments.word(&env.mem);
            CRYSTAL_DELEGATE.store(delegate, Ordering::Relaxed);
        }
        Report::CrystalDashboard => {
            let page = if selector.ends_with("WithId:") {
                match arguments.string(env) {
                    Some(id) => board_page(Provider::Crystal, id),
                    None => Page::Leaderboards,
                }
            } else {
                page_for(selector)
            };
            open_or_finish(env, page, Owner::Crystal);
        }
        Report::OpenFeintAchievement => {
            let Some(id) = arguments.string(env) else {
                return;
            };
            let percent = if selector.contains(":andPercentComplete:") {
                arguments.double(&env.mem)
            } else {
                100.0
            };
            super::report_progress(Provider::OpenFeint, &id, percent, None);
        }
        Report::OpenFeintScore => {
            let mut score = 0;
            let (mut display, mut board) = (None, None);
            for part in selector.split_terminator(':') {
                match part {
                    "setHighScore" => score = arguments.long(&env.mem) as i64,
                    "withDisplayText" => display = arguments.string(env),
                    "forLeaderboard" => board = arguments.string(env),
                    _ => {
                        arguments.word(&env.mem);
                    }
                }
            }
            if let Some(board) = board {
                super::report_score(
                    Provider::OpenFeint,
                    &leaderboard(board, false),
                    Score::Int(score),
                    &display.unwrap_or_default(),
                    0,
                );
            }
        }
        Report::CrystalAchievement => {
            let Some(id) = arguments.string(env) else {
                return;
            };
            // "[...] pass wasObtained:NO to reset an achievement" only affects
            // Crystal's own memory of what is new.
            let obtained = arguments.word(&env.mem) & 0xff != 0;
            let description = arguments.string(env);
            if obtained {
                let definition = described(&id, description);
                super::report_progress(Provider::Crystal, &id, 100.0, definition.as_ref());
            }
        }
        Report::CrystalProgress => {
            let id = arguments.string(env);
            let _game_center_id = arguments.word(&env.mem);
            let percent = arguments.double(&env.mem);
            let description = arguments.string(env);
            if let Some(id) = id {
                let definition = described(&id, description);
                super::report_progress(Provider::Crystal, &id, percent, definition.as_ref());
            }
        }
        Report::CrystalScore => {
            let result = arguments.double(&env.mem);
            let board = arguments.string(env);
            let lowest_first = arguments.word(&env.mem) & 0xff != 0;
            if let Some(board) = board {
                super::report_score(
                    Provider::Crystal,
                    &leaderboard(board, lowest_first),
                    Score::Real(result),
                    "",
                    0,
                );
            }
        }
        Report::GreeAchievement => {
            let achievement: id = Ptr::from_bits(arguments.regs[0]);
            let identifier: id = msg![env; achievement identifier];
            if let Some(id) = to_string(env, identifier) {
                super::report_progress(Provider::Gree, &id, 100.0, None);
            }
        }
        Report::GreeScore => {
            let score: id = Ptr::from_bits(arguments.regs[0]);
            let board: id = msg![env; score leaderboardId];
            let value: i64 = msg![env; score score];
            if let Some(board) = to_string(env, board) {
                super::report_score(
                    Provider::Gree,
                    &leaderboard(board, false),
                    Score::Int(value),
                    "",
                    0,
                );
            }
        }
        Report::HeyzapAchievements => {
            let array: id = Ptr::from_bits(arguments.word(&env.mem));
            let count: NSUInteger = msg![env; array count];
            for index in 0..count {
                let mut item: id = msg![env; array objectAtIndex:index];
                // "[...] you can pass those objects. Just have them conform to
                // the HeyzapAchievementProtocol."
                if env
                    .objc
                    .object_has_method_named(&env.mem, item, "heyzapAchievementIdentifier")
                {
                    item = msg![env; item heyzapAchievementIdentifier];
                }
                if let Some(id) = to_string(env, item) {
                    super::report_progress(Provider::Heyzap, &id, 100.0, None);
                }
            }
        }
    }
}

/// Hears of the messages to libraries that HyperHLE disables (see
/// `substitute_classes`).
pub fn note_disabled_class_message(
    env: &mut Environment,
    class: &str,
    is_class_method: bool,
    selector: &str,
) {
    let regs = *env.cpu.regs();
    if class.starts_with("Flurry") && selector.starts_with("logEvent:") {
        // The events of the analytics library are statistics of the player.
        // <https://github.com/flurry/flurry-ios-sdk>
        if let Some(name) = Arguments::new(env).string(env) {
            super::count_custom_event(&name);
        }
    } else if class == "OpenFeint" && is_class_method {
        openfeint_message(env, selector);
    }
    env.cpu.regs_mut().copy_from_slice(&regs);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(class: &str, selector: &str) -> Option<Report> {
        RULES
            .iter()
            .find(|rule| rule.class == class && rule.matches(selector))
            .map(|rule| rule.report)
    }

    #[test]
    fn screens_of_libraries_open_the_same_page() {
        for (selector, page) in [
            ("activateCrystalUI", None),
            ("activateCrystalUIAtAchievements", Some(Page::Achievements)),
            ("activateCrystalUIAtLeaderboards", Some(Page::Leaderboards)),
            ("launchDashboard", None),
            (
                "launchDashboardWithListLeaderboardsPage",
                Some(Page::Leaderboards),
            ),
            (
                "launchDashboardWithAchievementsPage",
                Some(Page::Achievements),
            ),
        ] {
            if selector.contains("Crystal") {
                let report = find("CrystalSession", selector);
                assert_eq!(report, Some(Report::CrystalDashboard));
            }
            let expected = page.unwrap_or(Page::Game(super::super::current_game()));
            assert_eq!(page_for(selector), expected);
        }
        assert_eq!(find("CrystalSession", "deactivateCrystalUI"), None);
    }

    #[test]
    fn rules_match_all_versions_of_the_methods() {
        for selector in [
            "unlockAchievement:",
            "unlockAchievement:onSuccess:onFailure:",
            "updateAchievement:andPercentComplete:andShowNotification:onSuccess:onFailure:",
            "queueUnlockedAchievement:",
        ] {
            assert_eq!(
                find("OFAchievementService", selector),
                Some(Report::OpenFeintAchievement)
            );
        }
        // Sends what the library already has, without a report from the game.
        assert_eq!(
            find(
                "OFAchievementService",
                "sendPendingAchievements:syncOnly:onSuccess:onFailure:"
            ),
            None
        );
        assert_eq!(
            find(
                "OFAchievementService",
                "alreadyUnlockedAchievement:forUser:"
            ),
            None
        );
        assert_eq!(
            find(
                "CrystalSession",
                "postAchievement:wasObtained:withDescription:alwaysPopup:"
            ),
            Some(Report::CrystalAchievement)
        );
    }
}
