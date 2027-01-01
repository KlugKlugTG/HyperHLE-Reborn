/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The player's achievements, scores, posts, profiles and settings, on top of
//! a game or of the launcher.
//!
//! It takes the place of the screens that Game Center, OpenFeint and Crystal
//! had: when a game opens one of those, this is shown. Like [super::banner]
//! it's drawn over the finished frame, so it works with every game. It takes
//! all touches while it's open. Each row is a texture that is only drawn when
//! it's first seen, so that scrolling is fast.
//!
//! What the player did is in the local database, so that works without a
//! network. Everything about others is asked from the achievement server when
//! a page needs it, and kept for a while: see [Answer].

mod actions;
mod admin;
mod dialog;
pub mod form;
mod icons;
mod items;
mod online;
mod pages;
mod pictures;
mod texts;

use super::canvas::{mix, rounded_rect, text_width, Canvas, Color, Picture};
use super::store::Provider;
use super::sync::{self, Error};
use super::{banner, with_store};
use crate::environment::app_picker::localization::Text;
use crate::gles::GLES;
use crate::Environment;
use form::{Field, Form, Key, Kind};
use icons::Icon;
use items::{Area, Edges, Item, Layout, Style, BLACK, WHITE};
use pages::Context;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use texts::T;

pub(super) use online::notification_page;
pub(super) use pages::{escape, leaderboard_path};

/// A square picture of a player. It may have to come from the server, so this
/// can take a while.
pub(super) fn portrait(name: &str, avatar: Option<&str>, side: u32) -> Picture {
    let size = side as f32;
    let mut canvas = Canvas::new((size, size), 1.0);
    match avatar.and_then(pictures::load) {
        Some(picture) => canvas.image(&picture, (0.0, 0.0), (size, size), 0.0),
        None => items::draw_letter(&mut canvas, name, (0.0, 0.0), size, 0.0),
    }
    canvas.picture()
}

const SLIDE: Duration = Duration::from_millis(350);
/// In points, as in iOS.
const BAR: f32 = 44.0;
const TABS: f32 = 49.0;
const INSET: f32 = 10.0;
/// Longer lines are hard to read on a large screen.
const COLUMN: f32 = 640.0;
/// A finger that moves further than this scrolls.
const SLOP: f32 = 8.0;
/// How much of the speed is left after a millisecond, as in UIScrollView.
/// <https://developer.apple.com/documentation/uikit/uiscrollview/decelerationrate>
const DECELERATION: f32 = 0.998;

/// How long an answer of the server is good enough when a page is opened. That
/// saves requests, of which a free server has a limited number.
const FRESH: Duration = Duration::from_secs(20);
/// How long to wait for the next letter before searching.
const TYPING: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Period {
    Today,
    Week,
    Month,
    Season,
    AllTime,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Home,
    Games,
    Game(String),
    /// The leaderboards or the achievements of the running game.
    Leaderboards,
    Achievements,
    Board {
        game: String,
        provider: Provider,
        id: String,
        period: Period,
    },
    History,
    Profiles,
    Account,
    Settings,
    Restore,
    Posts,
    Post(i64),
    /// The games with achievements that the player has.
    Collection,
    More,
    /// A player of the server. The own one has no number here.
    Player(Option<String>),
    PlayerGames(String),
    PlayerGame(String, String),
    PlayerScores(String),
    PlayerPosts(String),
    Compare(String),
    Rankings,
    Challenges,
    Challenge(i64),
    Following,
    Notifications,
    Statistics,
    Search,
    Privacy,
    Security,
    Devices,
    Decisions,
    Contribute,
    ServerStatus,
    /// Codes to write down.
    Codes(Vec<String>),
    /// What is in [Dashboard::form].
    Form,
    /// The options of one of its fields.
    Choose(usize),
    Admin(admin::AdminPage),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Switch {
    Banners,
    Sound,
    Bottom,
    Posts,
    Classic,
}

/// What the player chose to see on pages. It stays when they come back.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Filters {
    /// Only those that the player follows.
    posts_followed: bool,
    /// 0: hot, 1: new, 2: top
    posts_order: usize,
    /// 0: today, 1: week, 2: month, 3: always
    posts_period: usize,
    comments_new: bool,
    all_games: bool,
    board_followed: bool,
    board_verified: bool,
    ranking: usize,
    /// The order is that of the parts on the page.
    ranking_period: usize,
    ranking_followed: bool,
    past_challenges: bool,
    reports: usize,
}

/// What follows when the server has done something.
#[derive(Clone, Debug, PartialEq)]
enum Then {
    /// Show what has changed. Forms are closed.
    Reload,
    /// The same, and a text.
    Tell(String, String),
    /// Leave the page, because what it showed is gone.
    Leave,
    /// Go to what is new.
    OpenPost,
    OpenChallenge,
    ShowCodes,
    /// The key for an authenticator app, which has to be tried.
    TryKey,
    /// Texts with a value of the answer.
    ShowCode(&'static str),
    SignedIn,
    /// The account was deleted.
    SignOut,
    /// Write all of it into a file.
    Save,
    /// The name may have changed.
    Rename,
    /// Try again what wasn't possible.
    Repeat(Box<Request>),
}

/// Something to do on the server.
#[derive(Clone, Debug, PartialEq)]
struct Request {
    method: &'static str,
    path: String,
    body: Value,
    /// Without an account.
    is_open: bool,
    then: Then,
}
impl Request {
    fn new(method: &'static str, path: impl Into<String>, body: Value) -> Self {
        Request {
            method,
            path: path.into(),
            body,
            is_open: false,
            then: Then::Reload,
        }
    }
    fn then(mut self, then: Then) -> Self {
        self.then = then;
        self
    }
    fn openly(mut self) -> Self {
        self.is_open = true;
        self
    }
}

/// `UIActionSheet`: a question, or something to choose.
#[derive(Clone, Debug, Default, PartialEq)]
struct Sheet {
    title: String,
    text: String,
    buttons: Vec<(String, Style, Action)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Action {
    Open(Page),
    /// Instead of the page that is open.
    Replace(Page),
    /// The first page of a part.
    Tab(Page),
    Back,
    Done,
    Toggle(Switch),
    Seconds,
    SelectProfile(i64),
    NewProfile,
    SignOut,
    Synchronize,
    Url(String),
    Copy(String),
    BackUp,
    Restore,
    /// Begins a form.
    Fill(Box<Form>),
    Submit,
    /// Puts the cursor into a field.
    Edit(usize),
    Flip(usize),
    /// Gives a field a value, on the page with its options.
    Pick(usize, String),
    ChoosePhoto,
    /// What the game shows.
    TakePhoto,
    OpenPhoto,
    DropPhoto,
    Ask(Box<Sheet>),
    /// Closes the sheet.
    Dismiss,
    Send(Box<Request>),
    SendComment(i64),
    /// The path of a post or a comment, its number and the vote.
    Vote(bool, i64, i64),
    Fold(i64),
    Filter(Box<Filters>),
    /// The next rows of a list from the server.
    Extend(String),
    Reload,
}

/// Something with a texture for each context that it's drawn in.
struct Tile {
    /// Where it is, in points.
    x: f32,
    y: f32,
    size: (f32, f32),
    look: Look,
    hits: Vec<(Area, Action)>,
    /// Drawn for this one of the hits being pressed.
    drawn: Option<(Option<usize>, Picture)>,
    textures: Vec<(usize, u32)>,
}

#[derive(PartialEq)]
enum Look {
    /// Green or with stripes.
    Background(bool),
    Bar {
        title: String,
        is_felt: bool,
    },
    BarButton {
        label: String,
        icon: Option<Icon>,
        is_back: bool,
        is_felt: bool,
    },
    Tabs {
        labels: Vec<String>,
        selected: Option<usize>,
        badge: i64,
    },
    Item(Box<Layout>),
    /// Behind a sheet.
    Shade,
    Sheet(Box<Layout>),
}

/// What the server said for a path.
#[derive(Default)]
struct Answer {
    value: Option<Value>,
    error: Option<Error>,
    asked: Option<Instant>,
    is_loading: bool,
}

/// Which tile is touched, and which of its hits.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Target {
    is_fixed: bool,
    tile: usize,
    hit: usize,
}

struct Touch {
    start: (f32, f32),
    last: (f32, Instant),
    scroll: f32,
    moved: bool,
    /// Whether it began on a part that doesn't scroll.
    is_fixed: bool,
    target: Option<Target>,
}

struct Dashboard {
    is_open: bool,
    /// When it was opened or closed.
    since: Option<Instant>,
    stack: Vec<Page>,
    /// Where the pages below were scrolled to.
    scrolls: Vec<f32>,
    /// The view controllers that wait for it to close, as the game's pointers.
    owner: Option<Owner>,
    finished: Vec<Owner>,
    requests: Vec<Errand>,
    /// The size in points, and how many pixels a point has.
    size: (f32, f32),
    scale: f32,
    /// Has to be built again.
    stale: bool,
    revision: u64,
    fixed: Vec<Tile>,
    rows: Vec<Tile>,
    height: f32,
    scroll: f32,
    /// In points per millisecond, and when it was last applied.
    speed: f32,
    moved_at: Option<Instant>,
    touch: Option<Touch>,
    /// Textures to delete in their contexts.
    garbage: Vec<(usize, u32)>,
    /// The page before, while it leaves to the left (1) or the right (-1).
    leaving: Option<(Instant, f32, Vec<Tile>, f32)>,
    /// None until there is something in it.
    memory: Option<Memory>,
}

/// What pages need besides the databases.
#[derive(Default)]
struct Memory {
    answers: HashMap<String, Answer>,
    /// How many parts of a list are wanted.
    parts: HashMap<String, usize>,
    /// Older answers are asked for again.
    newer_than: Option<Instant>,
    /// Whose answers these are.
    account: Option<sync::Account>,
    filters: Filters,
    folded: HashSet<i64>,
    form: Option<Form>,
    sheet: Option<Sheet>,
    /// Of the search and the comment, which aren't in a form.
    search: String,
    comment: String,
    searched: String,
    typed_at: Option<Instant>,
    /// The field with the cursor, and where that is in its value.
    editing: Option<(usize, usize)>,
    is_busy: bool,
}

/// The numbers of fields that aren't in a form.
const SEARCH: usize = 1000;
const COMMENT: usize = 1001;

/// What needs the emulator.
enum Errand {
    Url(String),
    Copy(String),
    Keyboard(bool),
}

/// Who opened it, and has to hear when it's closed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Owner {
    /// A view controller of GameKit.
    ViewController(u32),
    OpenFeint,
    Crystal,
}

static DASHBOARD: Mutex<Dashboard> = Mutex::new(Dashboard {
    is_open: false,
    since: None,
    stack: Vec::new(),
    scrolls: Vec::new(),
    owner: None,
    finished: Vec::new(),
    requests: Vec::new(),
    size: (0.0, 0.0),
    scale: 1.0,
    stale: true,
    revision: 0,
    fixed: Vec::new(),
    rows: Vec::new(),
    height: 0.0,
    scroll: 0.0,
    speed: 0.0,
    moved_at: None,
    touch: None,
    garbage: Vec::new(),
    leaving: None,
    memory: None,
});
/// Whether there is something to draw, or something changed.
static VISIBLE: AtomicBool = AtomicBool::new(false);
static DIRTY: AtomicBool = AtomicBool::new(false);
/// Whether pictures have arrived, see [pictures].
static PICTURES_CAME: AtomicBool = AtomicBool::new(false);
/// Whether a picture of the game is wanted.
static CAPTURE: AtomicBool = AtomicBool::new(false);

fn wake() {
    PICTURES_CAME.store(true, Ordering::Relaxed);
    DIRTY.store(true, Ordering::Relaxed);
}

fn dashboard() -> std::sync::MutexGuard<'static, Dashboard> {
    DASHBOARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Shows a page. Under it, for the way back, is the first page.
pub fn open(page: Page, owner: Option<Owner>) {
    let mut dashboard = dashboard();
    dashboard.stack = match page {
        // These have a tab each.
        Page::Home | Page::Posts | Page::Games | Page::Achievements | Page::More => vec![page],
        page => vec![Page::Home, page],
    };
    dashboard.scrolls.clear();
    let old = std::mem::replace(&mut dashboard.owner, owner);
    dashboard.finished.extend(old);
    if !dashboard.is_open {
        dashboard.is_open = true;
        dashboard.since = Some(Instant::now());
    }
    dashboard.memory().sheet = None;
    dashboard.show_page();
    VISIBLE.store(true, Ordering::Relaxed);
}

/// Shows a page, on top of the one that is open now, if any.
pub fn show(page: Page) {
    let mut dashboard = dashboard();
    if dashboard.is_open {
        dashboard.memory().sheet = None;
        dashboard.go(page);
        return;
    }
    drop(dashboard);
    open(page, None);
}

/// Closes it if it belongs to this owner, who doesn't have to hear of it.
pub fn close_for(owner: Owner) {
    let mut dashboard = dashboard();
    dashboard.finished.retain(|other| *other != owner);
    if dashboard.owner == Some(owner) {
        dashboard.owner = None;
        dashboard.close();
    }
}

/// Forgets everything, before a game or the launcher starts.
pub(super) fn reset() {
    let mut dashboard = dashboard();
    dashboard.is_open = false;
    dashboard.since = None;
    dashboard.stack.clear();
    dashboard.scrolls.clear();
    dashboard.owner = None;
    dashboard.finished.clear();
    dashboard.requests.clear();
    // Their contexts are gone.
    dashboard.garbage.clear();
    dashboard.rows.clear();
    dashboard.fixed.clear();
    dashboard.touch = None;
    dashboard.leaving = None;
    dashboard.stale = true;
    if let Some(memory) = &mut dashboard.memory {
        memory.editing = None;
        memory.form = None;
        memory.sheet = None;
    }
    VISIBLE.store(false, Ordering::Relaxed);
}

pub fn is_visible() -> bool {
    VISIBLE.load(Ordering::Relaxed)
}

/// Whether the screen has to be redrawn although the game doesn't do it.
pub fn is_active() -> bool {
    if DIRTY.load(Ordering::Relaxed) {
        return true;
    }
    if !VISIBLE.load(Ordering::Relaxed) {
        return false;
    }
    let dashboard = dashboard();
    dashboard.since.is_some_and(|since| since.elapsed() < SLIDE)
        || dashboard.speed != 0.0
        || dashboard.leaving.is_some()
        || dashboard.stale
        || dashboard.revision != sync::revision()
}

/// Takes who has to hear that it was closed.
pub fn take_finished() -> Vec<Owner> {
    if !VISIBLE.load(Ordering::Relaxed) && !DIRTY.load(Ordering::Relaxed) {
        return Vec::new();
    }
    std::mem::take(&mut dashboard().finished)
}

/// Does what needs the emulator. Called regularly.
pub(super) fn tick(env: &mut Environment) {
    // All of this is for the window, and headless there is none.
    if env.window.is_none() || !VISIBLE.load(Ordering::Relaxed) {
        return;
    }
    let errands = {
        let mut dashboard = dashboard();
        let now = Instant::now();
        let memory = dashboard.memory();
        if memory.typed_at.is_some_and(|at| now - at > TYPING) {
            memory.typed_at = None;
            memory.searched = memory.search.trim().to_string();
            dashboard.make_stale();
        }
        std::mem::take(&mut dashboard.requests)
    };
    for errand in errands {
        match errand {
            Errand::Url(url) => {
                if let Err(error) = crate::window::open_url(env, &url) {
                    log!("Achievements: the browser can't be opened: {error}");
                }
            }
            Errand::Copy(text) => {
                let Ok(text) = std::ffi::CString::new(text) else {
                    continue;
                };
                // SAFETY: SDL copies the text.
                env.on_parent_stack_in_coroutine(|_, _| unsafe {
                    sdl2::sys::SDL_SetClipboardText(text.as_ptr());
                });
            }
            Errand::Keyboard(is_on) => env.on_parent_stack_in_coroutine(|window, _| {
                if is_on {
                    window.start_text_input();
                } else {
                    window.stop_text_input();
                }
            }),
        }
    }
}

/// What was copied, for a text field.
fn clipboard() -> String {
    // SAFETY: SDL returns a string that belongs to the caller, or null.
    unsafe {
        let text = sdl2::sys::SDL_GetClipboardText();
        if text.is_null() {
            return String::new();
        }
        let copy = std::ffi::CStr::from_ptr(text)
            .to_string_lossy()
            .into_owned();
        sdl2::sys::SDL_free(text as *mut _);
        copy
    }
}

/// Whether keys and text are for a field here, and not for the game.
fn is_editing() -> bool {
    VISIBLE.load(Ordering::Relaxed) && {
        let dashboard = dashboard();
        dashboard.is_open
            && dashboard
                .memory
                .as_ref()
                .is_some_and(|memory| memory.editing.is_some())
    }
}
/// Returns whether it was for a field here.
fn press_key(key: Key) -> bool {
    if !is_editing() {
        return false;
    }
    dashboard().edit(key);
    true
}
/// Keys, text and dropped files. Returns whether it was for something here, so
/// that the game and the key bindings don't get it. Called on the main thread.
pub fn take_event(event: &sdl2::event::Event) -> bool {
    use sdl2::event::Event;
    use sdl2::keyboard::{Keycode, Mod};
    if let Event::DropFile { filename, .. } = event {
        return drop_file(filename);
    }
    if !is_editing() {
        return false;
    }
    let (keycode, keymod) = match event {
        Event::TextInput { text, .. } => return press_key(Key::Text(text.clone())),
        Event::KeyDown {
            keycode: Some(keycode),
            keymod,
            ..
        } => (*keycode, *keymod),
        _ => return false,
    };
    let is_command = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD | Mod::LGUIMOD | Mod::RGUIMOD);
    // Alt and Return, and the function keys, are for the window.
    if keycode == Keycode::Return && keymod.intersects(Mod::LALTMOD | Mod::RALTMOD) {
        return false;
    }
    let key = match keycode {
        Keycode::Escape | Keycode::AcBack => return back(),
        Keycode::F1 | Keycode::F2 | Keycode::F3 | Keycode::F11 | Keycode::F12 => return false,
        Keycode::V if is_command => Key::Text(clipboard()),
        Keycode::Backspace => Key::Backspace,
        Keycode::Delete => Key::Delete,
        Keycode::Return | Keycode::KpEnter => Key::Return,
        Keycode::Left => Key::Left,
        Keycode::Right => Key::Right,
        Keycode::Up => Key::Up,
        Keycode::Down => Key::Down,
        Keycode::Home => Key::Home,
        Keycode::End => Key::End,
        // Letters come as text, too.
        _ => return true,
    };
    press_key(key)
}
/// A file that was dropped on the window. Returns whether it was used.
fn drop_file(path: &str) -> bool {
    let wants_photo = VISIBLE.load(Ordering::Relaxed)
        && dashboard()
            .memory()
            .form
            .as_ref()
            .is_some_and(|form| form.fields.iter().any(|field| field.kind == Kind::Photo));
    if wants_photo {
        let path = path.to_string();
        std::thread::spawn(move || use_photo(std::fs::read(path).ok()));
    }
    wants_photo
}

/// Puts a photo into the form, on a thread of its own.
fn use_photo(bytes: Option<Vec<u8>>) {
    let Some(bytes) = bytes else {
        return;
    };
    let photo = pictures::open(&bytes);
    let mut dashboard = dashboard();
    match photo {
        Some(photo) => dashboard.set_photo(photo),
        None => {
            dashboard.tell("", texts::say(T::NoPhoto));
            wake();
        }
    }
}

/// The picture of the game, if one is wanted. Called with the finished frame,
/// before the emulator adds something of its own.
///
/// # Safety
/// The context of `gles` has to be current.
pub unsafe fn capture(gles: &mut dyn GLES, viewport: (u32, u32, u32, u32)) {
    if !CAPTURE.swap(false, Ordering::Relaxed) {
        return;
    }
    let (x, y, width, height) = viewport;
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    crate::gles::util::with_tight_rows(gles, crate::gles::util::Rows::Read, |gles| {
        gles.ReadPixels(
            x as _,
            y as _,
            width as _,
            height as _,
            crate::gles::gles11_raw::RGBA,
            crate::gles::gles11_raw::UNSIGNED_BYTE,
            pixels.as_mut_ptr().cast(),
        );
    });
    if width == 0 || height == 0 {
        return;
    }
    // OpenGL begins at the bottom.
    let mut rows: Vec<u8> = pixels
        .chunks_exact(width as usize * 4)
        .rev()
        .flatten()
        .copied()
        .collect();
    rows.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|pixel| pixel[3] = 255);
    dashboard().set_photo(Picture {
        width,
        height,
        pixels: rows,
    });
}

// Touches, like those of the other overlays. All take pixels.

pub fn touch_down(point: (f32, f32), viewport: (u32, u32, u32, u32)) -> bool {
    if !VISIBLE.load(Ordering::Relaxed) {
        return false;
    }
    let mut dashboard = dashboard();
    if !dashboard.is_open {
        return false;
    }
    let (x, y) = dashboard.to_points(point, viewport);
    let was_moving = std::mem::take(&mut dashboard.speed) != 0.0;
    let target = dashboard.target((x, y));
    // The first tile is the background.
    let is_fixed = dashboard
        .fixed
        .iter()
        .skip(1)
        .any(|tile| tile.contains((x, y)));
    dashboard.touch = Some(Touch {
        start: (x, y),
        last: (y, Instant::now()),
        scroll: dashboard.scroll,
        moved: false,
        is_fixed,
        // The first touch only stops a list that moves.
        target: target.filter(|_| is_fixed || !was_moving),
    });
    DIRTY.store(true, Ordering::Relaxed);
    true
}

pub fn touch_motion(point: (f32, f32), viewport: (u32, u32, u32, u32)) {
    let mut dashboard = dashboard();
    let (x, y) = dashboard.to_points(point, viewport);
    let Some(touch) = &mut dashboard.touch else {
        return;
    };
    let is_fixed = touch.is_fixed;
    let distance = (x - touch.start.0).hypot(y - touch.start.1);
    let was_moved = touch.moved;
    touch.moved |= distance > if is_fixed { 4.0 * SLOP } else { SLOP };
    if !touch.moved || is_fixed {
        return;
    }
    // The keyboard makes way, because it covers what the player looks for. See
    // <https://developer.apple.com/documentation/uikit/uiscrollview/keyboarddismissmode-swift.enum/ondrag>
    if !was_moved {
        dashboard.stop_editing();
    }
    let limit = dashboard.limit();
    let Some(touch) = &mut dashboard.touch else {
        return;
    };
    let milliseconds = touch.last.1.elapsed().as_secs_f32() * 1000.0;
    let speed = (touch.last.0 - y) / milliseconds.max(1.0);
    touch.last = (y, Instant::now());
    let scroll = touch.scroll + touch.start.1 - y;
    // It follows more slowly beyond the ends.
    let inside = scroll.clamp(0.0, limit);
    dashboard.scroll = inside + (scroll - inside) * 0.4;
    dashboard.moved_at = Some(Instant::now());
    // Only used when the finger is lifted, see `move_list`.
    dashboard.speed = speed.clamp(-6.0, 6.0);
    DIRTY.store(true, Ordering::Relaxed);
}

pub fn touch_up(point: (f32, f32), viewport: (u32, u32, u32, u32)) {
    let mut dashboard = dashboard();
    let (x, y) = dashboard.to_points(point, viewport);
    DIRTY.store(true, Ordering::Relaxed);
    let Some(touch) = dashboard.touch.take() else {
        return;
    };
    if touch.moved {
        // A finger that rested before it was lifted doesn't throw the list.
        if touch.last.1.elapsed() > Duration::from_millis(80) {
            dashboard.speed = 0.0;
        }
        if dashboard.speed == 0.0 && dashboard.is_beyond() {
            dashboard.speed = f32::MIN_POSITIVE;
        }
        dashboard.moved_at = Some(Instant::now());
        return;
    }
    dashboard.speed = 0.0;
    let target = dashboard.target((x, y));
    if touch.target.is_none() || target != touch.target {
        return;
    }
    let Some(target) = target else {
        return;
    };
    let tiles = if target.is_fixed {
        &dashboard.fixed
    } else {
        &dashboard.rows
    };
    let action = tiles[target.tile].hits[target.hit].1.clone();
    let place = (
        x - tiles[target.tile].x,
        y + dashboard.scroll - tiles[target.tile].y,
    );
    let width = tiles[target.tile].size.0;
    dashboard.act(action.clone());
    if let Action::Edit(index) = action {
        dashboard.place_cursor(index, width, place);
    }
}

/// One step back, for keys. Returns whether it was open.
pub fn back() -> bool {
    if !VISIBLE.load(Ordering::Relaxed) {
        return false;
    }
    let mut dashboard = dashboard();
    if !dashboard.is_open {
        return false;
    }
    let memory = dashboard.memory();
    if memory.editing.is_some() {
        dashboard.stop_editing();
    } else if memory.sheet.is_some() {
        dashboard.act(Action::Dismiss);
    } else {
        dashboard.act(Action::Back);
    }
    true
}

/// For a mouse wheel. Returns whether it was open.
pub fn wheel(steps: i32) -> bool {
    if !VISIBLE.load(Ordering::Relaxed) {
        return false;
    }
    let mut dashboard = dashboard();
    if !dashboard.is_open {
        return false;
    }
    let limit = dashboard.limit();
    dashboard.scroll = (dashboard.scroll - steps as f32 * 44.0).clamp(0.0, limit);
    DIRTY.store(true, Ordering::Relaxed);
    true
}

impl Tile {
    fn new(at: (f32, f32), size: (f32, f32), look: Look, hits: Vec<(Area, Action)>) -> Self {
        Tile {
            x: at.0,
            y: at.1,
            size,
            look,
            hits,
            drawn: None,
            textures: Vec::new(),
        }
    }
    /// With one action for all of it.
    fn simple(at: (f32, f32), size: (f32, f32), look: Look, action: Action) -> Self {
        Self::new(at, size, look, vec![((0.0, 0.0, size.0, size.1), action)])
    }
    fn contains(&self, (x, y): (f32, f32)) -> bool {
        (self.x..self.x + self.size.0).contains(&x) && (self.y..self.y + self.size.1).contains(&y)
    }
    fn hit(&self, (x, y): (f32, f32)) -> Option<usize> {
        let (x, y) = (x - self.x, y - self.y);
        self.hits
            .iter()
            .rposition(|(area, _)| items::contains(*area, (x, y)))
    }
}

impl Dashboard {
    fn to_points(&self, point: (f32, f32), viewport: (u32, u32, u32, u32)) -> (f32, f32) {
        (
            (point.0 - viewport.0 as f32) / self.scale,
            (point.1 - viewport.1 as f32) / self.scale,
        )
    }
    fn memory(&mut self) -> &mut Memory {
        self.memory.get_or_insert_with(|| Memory {
            account: sync::account(),
            ..Memory::default()
        })
    }
    /// What is below a finger.
    fn target(&self, point: (f32, f32)) -> Option<Target> {
        let find = |is_fixed: bool, (index, tile): (usize, &Tile), point| {
            tile.hit(point).map(|hit| Target {
                is_fixed,
                tile: index,
                hit,
            })
        };
        let fixed = self
            .fixed
            .iter()
            .enumerate()
            .rfind(|(index, tile)| *index > 0 && tile.contains(point));
        if let Some(found) = fixed {
            return find(true, found, point);
        }
        let point = (point.0, point.1 + self.scroll);
        let row = self
            .rows
            .iter()
            .enumerate()
            .find(|(_, tile)| tile.contains(point));
        find(false, row?, point)
    }
    fn limit(&self) -> f32 {
        // There has to be room for a keyboard.
        let is_editing = self
            .memory
            .as_ref()
            .is_some_and(|memory| memory.editing.is_some());
        let more = if is_editing { self.size.1 * 0.6 } else { 0.0 };
        (self.height + more - self.size.1).max(0.0)
    }
    fn is_beyond(&self) -> bool {
        self.scroll < 0.0 || self.scroll > self.limit()
    }
    fn make_stale(&mut self) {
        self.stale = true;
        DIRTY.store(true, Ordering::Relaxed);
    }

    // Layout

    fn update(&mut self, viewport: (u32, u32, u32, u32)) {
        if PICTURES_CAME.swap(false, Ordering::Relaxed) {
            for id in pictures::take_new() {
                for tile in &mut self.rows {
                    if matches!(&tile.look, Look::Item(layout) if layout.needs(&id)) {
                        tile.drawn = None;
                        self.garbage.append(&mut tile.textures);
                    }
                }
            }
        }
        let (width, height) = (viewport.2 as f32, viewport.3 as f32);
        // As on an iPhone. On larger screens there is more to see, too.
        let least = width.min(height);
        let scale = (least / 320.0).min((least / 480.0).max(2.0)).max(0.5);
        // A window that is minimized can have no size at all.
        let size = ((width / scale).max(160.0), (height / scale).max(120.0));
        let revision = sync::revision();
        if !self.stale && self.size == size && self.scale == scale && self.revision == revision {
            return;
        }
        if self.revision != revision {
            self.look_at_account();
        }
        let was_turned = self.size != size;
        self.stale = false;
        self.revision = revision;
        if was_turned || self.scale != scale {
            // Every picture is wrong now.
            for tile in self.fixed.drain(..).chain(self.rows.drain(..)) {
                self.garbage.extend(tile.textures);
            }
            self.leave_nothing();
        }
        self.scale = scale;
        self.size = size;
        self.build();
        let limit = self.limit();
        if was_turned || self.touch.is_none() {
            self.scroll = self.scroll.clamp(0.0, limit);
        }
        // It may have been for something that isn't there anymore.
        if let Some(touch) = &mut self.touch {
            touch.target = None;
        }
    }

    /// Ends the animation between pages.
    fn leave_nothing(&mut self) {
        if let Some((_, _, tiles, _)) = self.leaving.take() {
            for tile in tiles {
                self.garbage.extend(tile.textures);
            }
        }
    }

    fn build(&mut self) {
        let language = super::language();
        let page = self.stack.last().cloned().unwrap_or(Page::Home);
        let root = self.stack.first().cloned().unwrap_or(Page::Home);
        let is_deep = self.stack.len() > 1;
        let memory = self.memory();
        let context = Context::new(language, memory);
        let built = pages::build(&page, &context);
        let wanted = context.wanted.take();
        let sheet = memory.sheet.clone();
        let is_busy = memory.is_busy;
        let (width, height) = self.size;
        let is_felt = built.is_felt;

        let mut fixed = vec![Tile::new(
            (0.0, 0.0),
            (width, height),
            Look::Background(is_felt),
            Vec::new(),
        )];
        let title = if is_busy {
            language.text(Text::LoadingScores).to_string()
        } else {
            built.title
        };
        let look = Look::Bar { title, is_felt };
        fixed.push(Tile::new((0.0, 0.0), (width, BAR + 1.0), look, Vec::new()));
        let mut button = |label: String, icon: Option<Icon>, action: Action, is_left: bool| {
            let is_back = action == Action::Back;
            let wide = if icon.is_some() {
                36.0
            } else {
                (text_width(&label, 12.0, true) + 20.0).clamp(48.0, width * 0.3)
            };
            let wide = if is_back { wide + 6.0 } else { wide };
            let x = if is_left { 5.0 } else { width - wide - 5.0 };
            let look = Look::BarButton {
                label,
                icon,
                is_back,
                is_felt,
            };
            fixed.push(Tile::simple((x, 0.0), (wide, BAR), look, action));
        };
        let done = || language.text(Text::Done).to_string();
        if is_deep {
            let label = if page == Page::Form {
                Text::Cancel
            } else {
                Text::DashboardBack
            };
            button(language.text(label).to_string(), None, Action::Back, true);
        } else if built.button.is_some() {
            button(done(), None, Action::Done, true);
        }
        match built.button {
            Some((label, icon, action)) => button(label, icon, action, false),
            // What was written in the form would be lost.
            None if matches!(page, Page::Choose(_)) => (),
            None => button(done(), None, Action::Done, false),
        }
        let has_tabs = !matches!(page, Page::Form | Page::Choose(_));
        if has_tabs {
            let tabs = pages::tabs(language);
            let selected = tabs.iter().position(|(_, page)| *page == root);
            let part = width / tabs.len() as f32;
            let hits = tabs.iter().enumerate().map(|(index, (_, page))| {
                let area = (index as f32 * part, 0.0, part, TABS);
                (area, Action::Tab(page.clone()))
            });
            let hits = hits.collect();
            let look = Look::Tabs {
                labels: tabs.into_iter().map(|(label, _)| label).collect(),
                selected,
                badge: sync::unread(),
            };
            fixed.push(Tile::new((0.0, height - TABS), (width, TABS), look, hits));
        }
        if let Some(sheet) = sheet {
            let size = (width, height);
            let everywhere = Action::Dismiss;
            fixed.push(Tile::simple((0.0, 0.0), size, Look::Shade, everywhere));
            let wide = width.min(480.0);
            let layout = items::lay_sheet(&sheet, wide, height - 20.0);
            let hits = layout.hits.clone();
            let size = (wide, layout.height);
            let at = ((width - wide) / 2.0, height - layout.height);
            fixed.push(Tile::new(at, size, Look::Sheet(Box::new(layout)), hits));
        }

        let wide = (width - 2.0 * INSET).min(COLUMN);
        let left = ((width - wide) / 2.0).floor();
        let mut y = BAR + 12.0;
        let mut rows = Vec::new();
        let count = built.items.len();
        for (index, item) in built.items.iter().enumerate() {
            let is_grouped = item.is_grouped();
            let is_alone = |other: Option<&Item>| !other.is_some_and(Item::is_grouped);
            let edges = Edges {
                first: index == 0 || is_alone(built.items.get(index - 1)),
                last: index + 1 == count || is_alone(built.items.get(index + 1)),
            };
            let layout = items::layout(item, wide, edges, is_felt);
            let hits = layout.hits.clone();
            let size = (wide, layout.height.max(1.0));
            let gap = if is_grouped && !edges.last {
                0.0
            } else {
                item.gap()
            };
            let look = Look::Item(Box::new(layout));
            rows.push(Tile::new((left, y), size, look, hits));
            y += size.1 + gap;
        }
        self.height = y + 8.0 + if has_tabs { TABS } else { 0.0 };
        let old = std::mem::take(&mut self.fixed);
        self.fixed = self.keep(old, fixed);
        let old = std::mem::take(&mut self.rows);
        self.rows = self.keep(old, rows);
        for path in wanted {
            self.ask_server(path);
        }
    }

    /// Takes the pictures of old tiles for new ones that look the same.
    /// Most of a page stays when something changes.
    fn keep(&mut self, mut old: Vec<Tile>, mut new: Vec<Tile>) -> Vec<Tile> {
        for tile in &mut new {
            let same = old
                .iter()
                .position(|old| old.size == tile.size && old.look == tile.look);
            if let Some(same) = same {
                let same = old.swap_remove(same);
                tile.drawn = same.drawn;
                tile.textures = same.textures;
            }
        }
        self.garbage
            .extend(old.into_iter().flat_map(|tile| tile.textures));
        new
    }

    /// Lets the list go on, and come back from beyond its ends.
    fn move_list(&mut self) {
        let now = Instant::now();
        let elapsed = self
            .moved_at
            .replace(now)
            .map_or(0.0, |at| (now - at).as_secs_f32());
        if self.speed == 0.0 || self.touch.is_some() {
            return;
        }
        let milliseconds = (elapsed * 1000.0).min(100.0);
        self.scroll += self.speed * milliseconds;
        let limit = self.limit();
        if self.is_beyond() {
            let end = self.scroll.clamp(0.0, limit);
            self.scroll = end + (self.scroll - end) * 0.985f32.powf(milliseconds);
            self.speed *= 0.97f32.powf(milliseconds);
            if (self.scroll - end).abs() < 0.5 {
                self.scroll = end;
                self.speed = 0.0;
            } else if self.speed == 0.0 {
                self.speed = f32::MIN_POSITIVE;
            }
        } else {
            self.speed *= DECELERATION.powf(milliseconds);
            if self.speed.abs() < 0.02 {
                self.speed = 0.0;
            }
        }
    }
}

// Drawing

/// Calls `f` with each texture and its frame in pixels, from the back.
unsafe fn with_quads(
    gles: &mut dyn GLES,
    viewport: (u32, u32, u32, u32),
    context_token: usize,
    mut f: impl FnMut(&mut dyn GLES, u32, (f32, f32, f32, f32)),
) {
    if !VISIBLE.load(Ordering::Relaxed) {
        DIRTY.store(false, Ordering::Relaxed);
        return;
    }
    let mut dashboard = dashboard();
    DIRTY.store(false, Ordering::Relaxed);
    let elapsed = dashboard.since.map_or(SLIDE, |since| since.elapsed());
    let linear = (elapsed.as_secs_f32() / SLIDE.as_secs_f32()).min(1.0);
    // UIViewAnimationCurveEaseInOut
    let eased = linear * linear * (3.0 - 2.0 * linear);
    let hidden = if dashboard.is_open {
        1.0 - eased
    } else {
        eased
    };
    if !dashboard.is_open && linear >= 1.0 {
        let dashboard = &mut *dashboard;
        for tile in dashboard.fixed.drain(..).chain(dashboard.rows.drain(..)) {
            dashboard.garbage.extend(tile.textures);
        }
        dashboard.leave_nothing();
        dashboard.stale = true;
        if dashboard.finished.is_empty() && dashboard.requests.is_empty() {
            VISIBLE.store(false, Ordering::Relaxed);
        }
        // Once more without it.
        DIRTY.store(true, Ordering::Relaxed);
    } else {
        dashboard.update(viewport);
        dashboard.move_list();
    }
    dashboard.garbage.retain(|(token, texture)| {
        if *token == context_token {
            gles.DeleteTextures(1, texture);
        }
        *token != context_token
    });

    let dashboard = &mut *dashboard;
    let scale = dashboard.scale;
    let screen = (viewport.2 as f32, viewport.3 as f32);
    let slide = (screen.1 * hidden).round();
    let pressed = dashboard
        .touch
        .as_ref()
        .filter(|touch| !touch.moved)
        .and_then(|touch| touch.target);
    let scroll = dashboard.scroll;
    // Pages push each other away, as in UINavigationController.
    let push = dashboard.leaving.as_ref().map(|(since, direction, ..)| {
        let linear = (since.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.0);
        (linear * linear * (3.0 - 2.0 * linear), *direction)
    });
    if push.is_some_and(|(part, _)| part >= 1.0) {
        dashboard.leave_nothing();
    }
    let width = dashboard.size.0;
    let count = dashboard.fixed.len().min(1);
    let (background, bars) = dashboard.fixed.split_at_mut(count);
    let garbage = &mut dashboard.garbage;
    let mut draw = |gles: &mut dyn GLES,
                    tile: &mut Tile,
                    (across, scroll): (f32, f32),
                    pressed: Option<usize>| {
        let (x, y) = ((tile.x + across) * scale, (tile.y - scroll) * scale);
        let is_hidden = y >= screen.1 || y + tile.size.1 * scale <= 0.0;
        if is_hidden || x >= screen.0 || x + tile.size.0 * scale <= 0.0 {
            return;
        }
        if tile
            .drawn
            .as_ref()
            .is_some_and(|(drawn, _)| *drawn != pressed)
        {
            tile.drawn = None;
            garbage.append(&mut tile.textures);
        }
        let known = tile
            .textures
            .iter()
            .find(|(token, _)| *token == context_token);
        let texture = known.map(|(_, texture)| *texture);
        let (_, picture) = tile
            .drawn
            .get_or_insert_with(|| (pressed, render(&tile.look, tile.size, scale, pressed)));
        let texture = texture.unwrap_or_else(|| {
            let texture = crate::trainer_ui::upload_texture(
                gles,
                &picture.pixels,
                picture.width as usize,
                picture.height as usize,
            );
            tile.textures.push((context_token, texture));
            texture
        });
        let is_plain = matches!(tile.look, Look::Shade);
        let frame = (
            x.round(),
            y.round() + slide,
            if is_plain {
                screen.0
            } else {
                picture.width as f32
            },
            if is_plain {
                screen.1
            } else {
                picture.height as f32
            },
        );
        f(gles, texture, frame);
    };
    let mut across = 0.0;
    if let (Some((part, direction)), Some((_, _, tiles, scroll))) = (push, &mut dashboard.leaving) {
        for (index, tile) in tiles.iter_mut().enumerate() {
            // The first one is its background, which stays where it is.
            let place = if index == 0 {
                (-direction * part * width, 0.0)
            } else {
                (-direction * part * width, *scroll)
            };
            draw(gles, tile, place, None);
        }
        across = direction * (1.0 - part) * width;
    }
    for tile in background {
        draw(gles, tile, (across, 0.0), None);
    }
    let hit = |is_fixed: bool, index: usize| {
        pressed
            .filter(|target| target.is_fixed == is_fixed && target.tile == index)
            .map(|target| target.hit)
    };
    for (index, tile) in dashboard.rows.iter_mut().enumerate() {
        draw(gles, tile, (across, scroll), hit(false, index));
    }
    for (index, tile) in bars.iter_mut().enumerate() {
        draw(gles, tile, (0.0, 0.0), hit(true, index + 1));
    }
}

/// Draws it on a fixed-function (GLES 1.x) present path.
pub unsafe fn draw(gles: &mut dyn GLES, viewport: (u32, u32, u32, u32), context_token: usize) {
    with_quads(gles, viewport, context_token, |gles, texture, frame| {
        crate::trainer_ui::draw_texture(gles, viewport, texture, frame)
    });
}

/// Draws it on a native OpenGL ES 2.0 present path.
pub unsafe fn draw_es2(gles: &mut dyn GLES, viewport: (u32, u32, u32, u32), context_token: usize) {
    with_quads(gles, viewport, context_token, |gles, texture, frame| {
        crate::trainer_ui::draw_texture_es2(
            gles,
            viewport,
            context_token,
            texture,
            frame,
            (1.0, 1.0),
        )
    });
}

fn render(look: &Look, size: (f32, f32), scale: f32, pressed: Option<usize>) -> Picture {
    let is_pressed = pressed.is_some();
    let mut canvas = match look {
        Look::Background(false) => return stripes(size, scale),
        Look::Background(true) => return felt(size, scale),
        Look::Item(layout) => return items::render(layout, size, scale, pressed),
        Look::Shade => {
            return Picture {
                width: 1,
                height: 1,
                pixels: vec![0, 0, 0, 120],
            }
        }
        _ => Canvas::new(size, scale),
    };
    let everywhere = |_: f32, _: f32| -1.0;
    match look {
        Look::Bar { title, is_felt } => {
            canvas.fill(everywhere, |x, y| {
                let blue = [
                    [0.69, 0.745, 0.835],
                    [0.525, 0.606, 0.735],
                    [0.485, 0.572, 0.71],
                    [0.427, 0.518, 0.671],
                ];
                let leather = [
                    [0.647, 0.475, 0.306],
                    [0.522, 0.357, 0.204],
                    [0.478, 0.317, 0.173],
                    [0.373, 0.235, 0.114],
                ];
                let [a, b, c, d] = if *is_felt { leather } else { blue };
                let t = y / BAR * 2.0;
                let color = if y >= BAR {
                    mix(BLACK, d, 0.35)
                } else if y < 1.0 {
                    mix(a, WHITE, 0.4)
                } else if t < 1.0 {
                    mix(a, b, t)
                } else {
                    mix(c, d, t - 1.0)
                };
                // The seam of the leather.
                let is_seam = *is_felt && (40.0..41.0).contains(&y) && x % 6.0 < 3.5;
                let color = if is_seam {
                    mix(color, [1.0, 0.88, 0.73], 0.5)
                } else {
                    color
                };
                (color, 1.0)
            });
            let space = size.0 - 150.0;
            // As in "adjustsFontSizeToFitWidth".
            let full = text_width(title, 20.0, true);
            let font = (20.0 * space / full.max(1.0)).clamp(14.0, 20.0);
            let wide = text_width(title, font, true).min(space);
            let x = (size.0 - wide) / 2.0;
            let y = 10.5 + (20.0 - font) / 2.0;
            let shade = if *is_felt {
                [0.2, 0.11, 0.04]
            } else {
                [0.22, 0.28, 0.38]
            };
            canvas.text(title, (x, y - 1.0), font, space, shade);
            canvas.text(title, (x, y), font, space, WHITE);
        }
        Look::BarButton {
            label,
            icon,
            is_back,
            is_felt,
        } => {
            let (width, height) = (size.0, 30.0);
            let top = (BAR - height) / 2.0;
            let shape = |inset: f32| {
                move |x: f32, y: f32| {
                    let y = y - top;
                    let rect = rounded_rect((x, y), (width, height), inset, 5.0);
                    if !is_back {
                        return rect;
                    }
                    // The point on the left.
                    let slope = (height / 2.0 - inset - (y - height / 2.0).abs()) * 0.66;
                    rect.max((height / 2.0 * 0.66 - x + inset - slope) * 0.83)
                }
            };
            let (edge, from, to) = if *is_felt {
                ([0.18, 0.1, 0.04], [0.66, 0.5, 0.34], [0.4, 0.25, 0.12])
            } else {
                ([0.19, 0.26, 0.38], [0.55, 0.63, 0.75], [0.29, 0.4, 0.58])
            };
            canvas.fill(shape(0.0), |_, _| (edge, 1.0));
            canvas.fill(shape(1.0), |_, y| {
                let t = (y - top) / height;
                let color = if t < 0.5 {
                    mix(from, mix(from, to, 0.7), t * 2.0)
                } else {
                    mix(to, mix(to, WHITE, 0.03), t * 2.0 - 1.0)
                };
                let shown = if is_pressed {
                    mix(color, BLACK, 0.35)
                } else {
                    color
                };
                (shown, 1.0)
            });
            if let Some(icon) = icon {
                let at = ((width - 18.0) / 2.0, 13.0);
                icon.draw(&mut canvas, at, 18.0, false, |_| (WHITE, 1.0));
            } else {
                let more = if *is_back { 4.0 } else { 0.0 };
                let wide = text_width(label, 12.0, true).min(width - 10.0 - more);
                let x = (width - wide) / 2.0 + more;
                canvas.text(label, (x, 14.0), 12.0, wide + 1.0, mix(edge, BLACK, 0.3));
                canvas.text(label, (x, 15.0), 12.0, wide + 1.0, WHITE);
            }
        }
        Look::Tabs {
            labels,
            selected,
            badge,
        } => {
            canvas.fill(everywhere, |_, y| {
                let color = if y < 1.0 {
                    BLACK
                } else if y < 2.0 {
                    [0.37; 3]
                } else if y < TABS / 2.0 {
                    mix([0.26; 3], [0.15; 3], y / TABS * 2.0)
                } else {
                    mix([0.045; 3], BLACK, y / TABS * 2.0 - 1.0)
                };
                (color, 1.0)
            });
            let part = size.0 / labels.len().max(1) as f32;
            for (index, label) in labels.iter().enumerate() {
                let left = index as f32 * part;
                let center = left + part / 2.0;
                let is_on = *selected == Some(index);
                if is_on || pressed == Some(index) {
                    let area = (left + 2.0, 3.0, part - 4.0, TABS - 5.0);
                    canvas.fill_in(
                        area,
                        |x, y| rounded_rect((x - area.0, y - area.1), (area.2, area.3), 0.0, 4.0),
                        |_, _| (WHITE, 0.15),
                    );
                }
                let icon = pages::TAB_ICONS[index.min(pages::TAB_ICONS.len() - 1)];
                let at = (center - 14.0, 5.0);
                icon.draw(&mut canvas, at, 28.0, false, |t| {
                    let (from, to) = if is_on {
                        ([0.62, 0.84, 1.0], [0.11, 0.45, 0.9])
                    } else {
                        ([0.72; 3], [0.45; 3])
                    };
                    (mix(from, to, t), 1.0)
                });
                // Long words get smaller letters.
                let wide = text_width(label, 10.0, true);
                let letters = (10.0 * (part - 2.0) / wide.max(1.0)).clamp(7.5, 10.0);
                let wide = (wide * letters / 10.0).min(part - 2.0);
                let color = if is_on { WHITE } else { [0.59; 3] };
                let at = (center - wide / 2.0, 34.0 + (10.0 - letters) / 2.0);
                canvas.text(label, at, letters, part - 1.0, color);
            }
            if *badge > 0 {
                let center = size.0 - part / 2.0 + 15.0;
                let badge = items::badge(*badge, (center, 13.0));
                items::draw(&mut canvas, &badge, size, None);
            }
        }
        Look::Sheet(layout) => {
            canvas.fill(everywhere, |_, y| {
                let color = if y < 1.0 {
                    BLACK
                } else if y < 23.0 {
                    mix([0.51, 0.557, 0.627], [0.243, 0.282, 0.353], y / 23.0)
                } else {
                    [0.17, 0.2, 0.255]
                };
                (color, 0.96)
            });
            items::draw(&mut canvas, layout, size, pressed);
        }
        _ => (),
    }
    canvas.picture()
}

/// The cloth of a card table, as in Game Center.
fn felt(size: (f32, f32), scale: f32) -> Picture {
    let width = (size.0 * scale).round() as u32;
    let height = (size.1 * scale).round() as u32;
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    // The threads: a number for each place that is always the same.
    let mut state = 0x9e37_79b9u32;
    for y in 0..height {
        for x in 0..width {
            let across = (x as f32 / width as f32 - 0.5) * 2.0;
            let down = (y as f32 / height as f32 - 0.2) * 1.25;
            let far = across.hypot(down).min(1.0);
            let color = mix([0.24, 0.55, 0.295], [0.1, 0.31, 0.155], far);
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let grain = ((state >> 24) as f32 / 255.0 - 0.5) * 0.045;
            pixels.extend(color.map(|value| ((value + grain) * 255.0) as u8));
            pixels.push(255);
        }
    }
    Picture {
        width,
        height,
        pixels,
    }
}

/// `+[UIColor groupTableViewBackgroundColor]`. It's the largest picture, and
/// all of its lines are the same.
fn stripes(size: (f32, f32), scale: f32) -> Picture {
    let width = (size.0 * scale).round() as u32;
    let height = (size.1 * scale).round() as u32;
    let line: Vec<u8> = (0..width)
        .flat_map(|x| {
            let is_light = (x as f32 / scale) % 7.0 < 5.0;
            if is_light {
                [197, 204, 212, 255]
            } else {
                [203, 210, 216, 255]
            }
        })
        .collect();
    Picture {
        width,
        height,
        pixels: line.repeat(height as usize),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: (u32, u32, u32, u32) = (0, 0, 640, 960);

    /// Without an account, a page of the server offers to sign in. If there is
    /// nothing to sign in to, it says so and has no button for it.
    fn assert_signed_out(dashboard: &Dashboard, page: &Page) {
        if matches!(page, Page::Posts | Page::Rankings | Page::Post(_)) {
            let mut actions = dashboard.rows.iter().flat_map(|row| &row.hits);
            let expected = Action::Open(Page::Account);
            let is_offered = actions.any(|(_, action)| *action == expected);
            assert_eq!(is_offered, sync::server().is_some(), "{page:?}");
        }
    }

    /// The dashboard is there once, so there is one test for its behavior.
    #[test]
    fn it_opens_scrolls_and_closes() {
        // Apps of other tests would take its requests.
        let _lock = crate::environment::ENVIRONMENT_TEST_LOCK.lock().unwrap();
        super::super::with_store(|store| {
            for number in 0..30 {
                let context = super::super::Context {
                    game: format!("org.example.game{number}"),
                    version: "1.0".to_string(),
                    assisted: false,
                };
                store.begin_session(&context, &format!("Game {number}"))?;
            }
            Ok(())
        });
        assert!(!touch_down((20.0, 20.0), VIEWPORT));
        let owner = Owner::ViewController(7);
        open(Page::Games, Some(owner));
        {
            // Without a window there is no keyboard.
            dashboard().requests.push(Errand::Keyboard(true));
            let options = crate::options::Options {
                headless: true,
                popup_errors: false,
                ..Default::default()
            };
            let icon = crate::image::Image::from_pixels(1, 1, vec![0; 4]);
            tick(&mut Environment::new_without_app(options, icon).unwrap());
            dashboard().requests.clear();
        }
        dashboard().update(VIEWPORT);
        assert_eq!(dashboard().size, (320.0, 480.0));
        assert_eq!(dashboard().rows.len(), 31);
        assert!(dashboard().limit() > 500.0);

        // A row opens, unless the finger moves.
        assert!(touch_down((300.0, 400.0), VIEWPORT));
        touch_motion((300.0, 200.0), VIEWPORT);
        assert_eq!(dashboard().scroll, 100.0);
        std::thread::sleep(Duration::from_millis(100));
        touch_up((300.0, 200.0), VIEWPORT);
        assert_eq!(dashboard().stack.len(), 1);
        assert_eq!(dashboard().speed, 0.0);
        dashboard().update(VIEWPORT);
        // The parts "Mine" and "All" come first.
        let row = dashboard().rows[3].hits[0].1.clone();
        let y = (dashboard().rows[3].y - 100.0 + 5.0) * 2.0;
        assert!(touch_down((300.0, y), VIEWPORT));
        touch_up((300.0, y), VIEWPORT);
        let opened = dashboard().stack.last().cloned().unwrap();
        assert_eq!(row, Action::Open(opened));

        dashboard().update(VIEWPORT);
        let tap = |x: f32| {
            assert!(touch_down((x, 40.0), VIEWPORT));
            touch_up((x, 40.0), VIEWPORT);
            dashboard().update(VIEWPORT);
        };
        tap(40.0);
        assert_eq!(dashboard().stack.last(), Some(&Page::Games));
        assert!(take_finished().is_empty());
        // Search is on the right.
        tap(40.0);
        assert!(!dashboard().is_open);
        assert_eq!(take_finished(), vec![owner]);
        assert!(!touch_down((300.0, 300.0), VIEWPORT));

        // Every page can be shown, in every shape of screen.
        for viewport in [VIEWPORT, (0, 0, 1024, 768), (0, 0, 480, 320), (0, 0, 0, 0)] {
            for page in [
                Page::Home,
                Page::Posts,
                Page::Games,
                Page::Collection,
                Page::More,
                Page::Rankings,
                Page::Search,
                Page::Post(1),
                Page::Player(None),
                Page::Admin(admin::AdminPage::Overview),
                Page::Game("org.example.game1".to_string()),
                Page::Game("unknown".to_string()),
                Page::Leaderboards,
                Page::Achievements,
                Page::Board {
                    game: "org.example.game1".to_string(),
                    provider: super::super::Provider::GameCenter,
                    id: "unknown".to_string(),
                    period: Period::Week,
                },
                Page::History,
                Page::Profiles,
                Page::Account,
                Page::Settings,
                Page::Restore,
            ] {
                open(page.clone(), None);
                let mut dashboard = dashboard();
                dashboard.update(viewport);
                assert!(!dashboard.rows.is_empty(), "{page:?}");
                assert_signed_out(&dashboard, &page);
                let scale = dashboard.scale;
                for tile in dashboard.fixed.iter().chain(&dashboard.rows) {
                    let picture = render(&tile.look, tile.size, scale, None);
                    let bytes = picture.width as usize * picture.height as usize * 4;
                    assert_eq!(picture.pixels.len(), bytes);
                }
            }
        }

        // A field in a form takes keys until the page is left.
        open(Page::Account, None);
        let language = crate::environment::app_picker::localization::Language::English;
        let form = pages::code_form(language, Request::new("GET", "", Value::Null));
        dashboard().fill(form);
        dashboard().update(VIEWPORT);
        // The cursor is in the first field at once.
        assert!(is_editing());
        for text in ["12", "34"] {
            assert!(press_key(Key::Text(text.to_string())));
        }
        assert!(press_key(Key::Backspace));
        let value = |dashboard: &Dashboard| {
            let memory = dashboard.memory.as_ref().unwrap();
            memory
                .form
                .as_ref()
                .map(|form| form.fields[0].value.clone())
        };
        assert_eq!(value(&dashboard()).as_deref(), Some("123"));
        assert!(back() && !is_editing());
        assert!(dashboard().is_open);
        while dashboard().is_open {
            assert!(back());
        }

        // Nobody hears of it when the game itself closes it.
        open(Page::Home, Some(owner));
        close_for(owner);
        assert!(take_finished().is_empty());
        reset();
        assert!(!is_active() || DIRTY.load(Ordering::Relaxed));
    }
}
