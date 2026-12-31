/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The player's achievements, scores, profiles, account and settings, on top
//! of a game or of the launcher.
//!
//! It takes the place of the screens that Game Center, OpenFeint and Crystal
//! had: when a game opens one of those, this is shown. Like [super::banner]
//! it's drawn over the finished frame, so it works with every game. It takes
//! all touches while it's open. Each row is a texture that is only drawn when
//! it's first seen, so that scrolling is fast.

mod pages;

use super::canvas::{mix, rounded_rect, text_width, Canvas, Color, Picture};
use super::store::Provider;
use super::{banner, sync};
use crate::environment::app_picker::localization::Text;
use crate::gles::GLES;
use crate::Environment;
use pages::{Item, Style};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SLIDE: Duration = Duration::from_millis(350);
/// In points, as in iOS.
const BAR: f32 = 44.0;
const INSET: f32 = 10.0;
const PADDING: f32 = 10.0;
const RADIUS: f32 = 9.0;
/// A finger that moves further than this scrolls.
const SLOP: f32 = 8.0;
/// How much of the speed is left after a millisecond, as in UIScrollView.
/// <https://developer.apple.com/documentation/uikit/uiscrollview/decelerationrate>
const DECELERATION: f32 = 0.998;

const WHITE: Color = [1.0, 1.0, 1.0];
const BLACK: Color = [0.0, 0.0, 0.0];
const HEADER: Color = [0.298, 0.337, 0.424];
const VALUE: Color = [0.22, 0.329, 0.529];
const GRAY: Color = [0.42, 0.42, 0.44];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Period {
    Today,
    Week,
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Switch {
    Banners,
    Sound,
    Bottom,
    Posts,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    Open(Page),
    /// Instead of the page that is open.
    Replace(Page),
    Back,
    Done,
    Toggle(Switch),
    Seconds,
    SelectProfile(i64),
    NewProfile,
    SignIn,
    CancelSignIn,
    SignOut,
    Synchronize,
    PasteServer,
    /// Goes to a page of the server's website.
    Website(&'static str),
    Url(String),
    BackUp,
    Restore,
}

/// Something with a texture for each context that it's drawn in.
struct Tile {
    /// Where it is, in points.
    x: f32,
    y: f32,
    size: (f32, f32),
    look: Look,
    action: Option<Action>,
    /// For segments, one for each part.
    parts: Vec<Action>,
    /// Drawn for the state of being pressed or not.
    drawn: Option<(bool, Picture)>,
    textures: Vec<(usize, u32)>,
}

enum Look {
    Background,
    Bar { title: String },
    BarButton { label: String, back: bool },
    Item(Item, Edges),
}

/// Which corners of a cell are round.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Edges {
    first: bool,
    last: bool,
}

struct Touch {
    start: (f32, f32),
    last: (f32, Instant),
    scroll: f32,
    moved: bool,
    /// The index of the tile, and whether it's a fixed one.
    target: Option<(bool, usize)>,
}

struct Dashboard {
    is_open: bool,
    /// When it was opened or closed.
    since: Option<Instant>,
    stack: Vec<Page>,
    /// The view controllers that wait for it to close, as the game's pointers.
    owner: Option<Owner>,
    finished: Vec<Owner>,
    requests: Vec<Action>,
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
    /// What came from the server for a page.
    remote: Option<(Page, Option<Value>)>,
    message: Option<String>,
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
    remote: None,
    message: None,
});
/// Whether there is something to draw, or something changed.
static VISIBLE: AtomicBool = AtomicBool::new(false);
static DIRTY: AtomicBool = AtomicBool::new(false);

fn dashboard() -> std::sync::MutexGuard<'static, Dashboard> {
    DASHBOARD
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Shows a page. Under it, for the way back, is the first page.
pub fn open(page: Page, owner: Option<Owner>) {
    let mut dashboard = dashboard();
    dashboard.stack = match page {
        Page::Home => vec![Page::Home],
        page => vec![Page::Home, page],
    };
    let old = std::mem::replace(&mut dashboard.owner, owner);
    dashboard.finished.extend(old);
    if !dashboard.is_open {
        dashboard.is_open = true;
        dashboard.since = Some(Instant::now());
    }
    dashboard.message = None;
    dashboard.show_page();
    VISIBLE.store(true, Ordering::Relaxed);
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
    dashboard.owner = None;
    dashboard.finished.clear();
    dashboard.requests.clear();
    // Their contexts are gone.
    dashboard.garbage.clear();
    dashboard.rows.clear();
    dashboard.fixed.clear();
    dashboard.touch = None;
    dashboard.stale = true;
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
    if !VISIBLE.load(Ordering::Relaxed) {
        return;
    }
    let requests = std::mem::take(&mut dashboard().requests);
    for request in requests {
        match request {
            Action::Url(url) => {
                if let Err(error) = crate::window::open_url(env, &url) {
                    log!("Achievements: the website can't be opened: {error}");
                }
            }
            Action::PasteServer => {
                let text = env.on_parent_stack_in_coroutine(|_, _| clipboard());
                let message = sync::choose_server(&text)
                    .err()
                    .map(|error| error.to_string());
                let mut dashboard = dashboard();
                dashboard.message = message;
                dashboard.make_stale();
            }
            _ => (),
        }
    }
}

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
    let fixed = dashboard.fixed.iter().rposition(|tile| tile.contains(x, y));
    let scrolled = y + dashboard.scroll;
    let target = match fixed {
        // The background is the first one.
        Some(index) if index > 0 => Some((true, index)),
        // The first touch only stops a list that moves.
        _ if was_moving => None,
        _ => dashboard
            .rows
            .iter()
            .position(|tile| tile.contains(x, scrolled))
            .map(|index| (false, index)),
    };
    dashboard.touch = Some(Touch {
        start: (x, y),
        last: (y, Instant::now()),
        scroll: dashboard.scroll,
        moved: false,
        target,
    });
    DIRTY.store(true, Ordering::Relaxed);
    true
}

pub fn touch_motion(point: (f32, f32), viewport: (u32, u32, u32, u32)) {
    let mut dashboard = dashboard();
    let (x, y) = dashboard.to_points(point, viewport);
    let limit = dashboard.limit();
    let Some(touch) = &mut dashboard.touch else {
        return;
    };
    let is_fixed = matches!(touch.target, Some((true, _)));
    let distance = (x - touch.start.0).hypot(y - touch.start.1);
    touch.moved |= distance > if is_fixed { 4.0 * SLOP } else { SLOP };
    if !touch.moved || is_fixed {
        return;
    }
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
    let Some((is_fixed, index)) = touch.target else {
        return;
    };
    let scrolled = if is_fixed { y } else { y + dashboard.scroll };
    let tiles = if is_fixed {
        &dashboard.fixed
    } else {
        &dashboard.rows
    };
    let Some(tile) = tiles.get(index).filter(|tile| tile.contains(x, scrolled)) else {
        return;
    };
    let action = if tile.parts.is_empty() {
        tile.action.clone()
    } else {
        let part = (x - tile.x) / tile.size.0 * tile.parts.len() as f32;
        tile.parts.get(part as usize).cloned()
    };
    if let Some(action) = action {
        dashboard.act(action);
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
    dashboard.act(Action::Back);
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
    fn new(at: (f32, f32), size: (f32, f32), look: Look, action: Option<Action>) -> Self {
        Tile {
            x: at.0,
            y: at.1,
            size,
            look,
            action,
            parts: Vec::new(),
            drawn: None,
            textures: Vec::new(),
        }
    }
    fn contains(&self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.size.0).contains(&x) && (self.y..self.y + self.size.1).contains(&y)
    }
}

impl Dashboard {
    fn to_points(&self, point: (f32, f32), viewport: (u32, u32, u32, u32)) -> (f32, f32) {
        (
            (point.0 - viewport.0 as f32) / self.scale,
            (point.1 - viewport.1 as f32) / self.scale,
        )
    }
    fn limit(&self) -> f32 {
        (self.height - self.size.1).max(0.0)
    }
    fn is_beyond(&self) -> bool {
        self.scroll < 0.0 || self.scroll > self.limit()
    }
    fn make_stale(&mut self) {
        self.stale = true;
        DIRTY.store(true, Ordering::Relaxed);
    }

    fn close(&mut self) {
        self.is_open = false;
        self.since = Some(Instant::now());
        self.touch = None;
        self.finished.extend(self.owner.take());
        DIRTY.store(true, Ordering::Relaxed);
    }

    fn show_page(&mut self) {
        self.scroll = 0.0;
        self.speed = 0.0;
        self.make_stale();
        let Some(page) = self.stack.last().cloned() else {
            return;
        };
        let Some(path) = pages::remote_path(&page).filter(|_| sync::is_signed_in()) else {
            self.remote = None;
            return;
        };
        self.remote = Some((page.clone(), None));
        sync::fetch(path, move |result| {
            let mut dashboard = dashboard();
            // The player may be on another page already.
            if dashboard
                .remote
                .as_ref()
                .is_some_and(|(asked, _)| *asked == page)
            {
                let answer = result
                    .unwrap_or_else(|error| serde_json::json!({ "error": error.to_string() }));
                dashboard.remote = Some((page, Some(answer)));
                dashboard.make_stale();
            }
        });
    }

    fn act(&mut self, action: Action) {
        self.message = None;
        self.make_stale();
        match action {
            Action::Open(page) => {
                self.stack.push(page);
                self.show_page();
            }
            Action::Replace(page) => {
                self.stack.pop();
                self.stack.push(page);
                self.show_page();
            }
            Action::Back => {
                self.stack.pop();
                if self.stack.is_empty() {
                    self.stack.push(Page::Home);
                    self.close();
                }
                self.show_page();
            }
            Action::Done => self.close(),
            Action::Toggle(_) | Action::Seconds => {
                let changed = super::with_store(|store| {
                    let mut settings = banner::Settings::load(store)?;
                    let flag = match action {
                        Action::Toggle(Switch::Banners) => &mut settings.enabled,
                        Action::Toggle(Switch::Sound) => &mut settings.sound,
                        Action::Toggle(Switch::Bottom) => &mut settings.at_bottom,
                        Action::Toggle(Switch::Posts) => &mut settings.posts,
                        _ => {
                            settings.seconds = match settings.seconds {
                                0..=2 => 4,
                                3..=4 => 6,
                                5..=6 => 10,
                                _ => 2,
                            };
                            &mut false
                        }
                    };
                    *flag = !*flag;
                    settings.save(store)?;
                    Ok(settings)
                });
                if let Some(settings) = changed {
                    banner::change(settings);
                }
            }
            Action::SelectProfile(id) => {
                sync::cancel_sign_in();
                super::with_store(|store| store.select_profile(id));
                sync::start();
            }
            Action::NewProfile => {
                sync::cancel_sign_in();
                super::with_store(|store| {
                    let count = store.profiles()?.len();
                    let id = store.create_profile(&format!("Player {}", count + 1))?;
                    store.select_profile(id)
                });
            }
            Action::SignIn => sync::begin_sign_in(),
            Action::CancelSignIn => sync::cancel_sign_in(),
            Action::SignOut => {
                // It asks the server.
                std::thread::spawn(sync::sign_out);
            }
            Action::Synchronize => sync::start(),
            Action::Website(path) => {
                if let Some(account) = sync::account() {
                    self.requests
                        .push(Action::Url(format!("{}/#/{path}", account.server)));
                }
            }
            Action::Url(_) | Action::PasteServer => self.requests.push(action),
            Action::BackUp => {
                let result = super::with_store(|store| Ok(store.backup()));
                if let Some(Err(error)) = result {
                    self.message = Some(error);
                }
            }
            Action::Restore => {
                let backup = super::store::backup_path(&super::database_path());
                let result = super::with_store(|store| Ok(store.restore(&backup)));
                self.stack.pop();
                if let Some(Err(error)) = result {
                    self.message = Some(error);
                } else {
                    super::settings_changed();
                }
            }
        }
    }

    // Layout

    fn update(&mut self, viewport: (u32, u32, u32, u32)) {
        let (width, height) = (viewport.2 as f32, viewport.3 as f32);
        // As on an iPhone. On larger screens there is more to see, too.
        let least = width.min(height);
        let scale = (least / 320.0).min((least / 480.0).max(2.0)).max(0.5);
        let size = (width / scale, height / scale);
        let revision = sync::revision();
        if !self.stale && self.size == size && self.scale == scale && self.revision == revision {
            return;
        }
        let was_turned = self.size != size;
        self.stale = false;
        self.revision = revision;
        self.scale = scale;
        self.size = size;
        for tile in self.fixed.drain(..).chain(self.rows.drain(..)) {
            self.garbage.extend(tile.textures);
        }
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

    fn build(&mut self) {
        let language = super::language();
        let page = self.stack.last().cloned().unwrap_or(Page::Home);
        let remote = match &self.remote {
            Some((asked, answer)) if *asked == page => Some(answer.as_ref()),
            _ => None,
        };
        let (title, mut items) = pages::build(&page, language, remote);
        if let Some(message) = &self.message {
            items.insert(0, Item::Note(message.clone()));
        }
        let (width, height) = self.size;

        let mut fixed = |at, size, look, action| {
            self.fixed.push(Tile::new(at, size, look, action));
        };
        fixed((0.0, 0.0), (width, height), Look::Background, None);
        fixed((0.0, 0.0), (width, BAR + 1.0), Look::Bar { title }, None);
        let button = |key: Text| {
            let label = language.text(key).to_string();
            let width = (text_width(&label, 12.0, true) + 20.0).max(48.0);
            (label, width)
        };
        let (label, wide) = button(Text::Done);
        fixed(
            (width - wide - 5.0, 0.0),
            (wide, BAR),
            Look::BarButton { label, back: false },
            Some(Action::Done),
        );
        if self.stack.len() > 1 {
            let (label, wide) = button(Text::DashboardBack);
            fixed(
                (5.0, 0.0),
                (wide + 6.0, BAR),
                Look::BarButton { label, back: true },
                Some(Action::Back),
            );
        }

        let wide = width - 2.0 * INSET;
        let mut y = BAR + 12.0;
        let count = items.len();
        let is_cell: Vec<bool> = items
            .iter()
            .map(|item| matches!(item, Item::Cell(_)))
            .collect();
        for (index, item) in items.into_iter().enumerate() {
            let edges = Edges {
                first: index == 0 || !is_cell[index - 1],
                last: index + 1 == count || !is_cell[index + 1],
            };
            let height = pages::height(&item, wide);
            let action = match &item {
                Item::Cell(cell) => cell.action.clone(),
                Item::Button(_, _, action) => Some(action.clone()),
                _ => None,
            };
            let parts = match &item {
                Item::Segments(parts, _) => parts.iter().map(|part| part.1.clone()).collect(),
                _ => Vec::new(),
            };
            let gap = match &item {
                Item::Cell(_) if !edges.last => 0.0,
                Item::Header(_) => 4.0,
                Item::Note(_) => 10.0,
                _ => 12.0,
            };
            let mut tile = Tile::new((INSET, y), (wide, height), Look::Item(item, edges), action);
            tile.parts = parts;
            self.rows.push(tile);
            y += height + gap;
        }
        self.height = y + 8.0;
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
    let count = dashboard.fixed.len().min(1);
    let (background, bar) = dashboard.fixed.split_at_mut(count);
    let scroll = dashboard.scroll;
    let garbage = &mut dashboard.garbage;
    let mut draw = |gles: &mut dyn GLES, tile: &mut Tile, scroll: f32, is_pressed: bool| {
        let y = (tile.y - scroll) * scale;
        if y >= screen.1 || y + tile.size.1 * scale <= 0.0 {
            return;
        }
        let is_pressed = is_pressed && tile.action.is_some();
        if tile
            .drawn
            .as_ref()
            .is_some_and(|(drawn, _)| *drawn != is_pressed)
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
            .get_or_insert_with(|| (is_pressed, render(&tile.look, tile.size, scale, is_pressed)));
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
        let frame = (
            (tile.x * scale).round(),
            y.round() + slide,
            picture.width as f32,
            picture.height as f32,
        );
        f(gles, texture, frame);
    };
    for tile in background {
        draw(gles, tile, 0.0, false);
    }
    for (index, tile) in dashboard.rows.iter_mut().enumerate() {
        draw(gles, tile, scroll, pressed == Some((false, index)));
    }
    for (index, tile) in bar.iter_mut().enumerate() {
        draw(gles, tile, 0.0, pressed == Some((true, index + 1)));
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

fn render(look: &Look, size: (f32, f32), scale: f32, pressed: bool) -> Picture {
    if let Look::Background = look {
        return stripes(size, scale);
    }
    let mut canvas = Canvas::new(size, scale);
    let everywhere = |_: f32, _: f32| -1.0;
    match look {
        Look::Background => (),
        Look::Bar { title } => {
            canvas.fill(everywhere, |_, y| {
                if y >= BAR {
                    ([0.18, 0.22, 0.3], 1.0)
                } else if y < 1.0 {
                    ([0.8, 0.84, 0.9], 1.0)
                } else if y < BAR / 2.0 {
                    let t = y / (BAR / 2.0);
                    (mix([0.69, 0.745, 0.835], [0.525, 0.606, 0.735], t), 1.0)
                } else {
                    let t = (y - BAR / 2.0) / (BAR / 2.0);
                    (mix([0.485, 0.572, 0.71], [0.427, 0.518, 0.671], t), 1.0)
                }
            });
            let space = size.0 - 150.0;
            let wide = text_width(title, 20.0, true).min(space);
            let x = (size.0 - wide) / 2.0;
            canvas.text(title, (x, 9.5), 20.0, space, [0.22, 0.28, 0.38]);
            canvas.text(title, (x, 10.5), 20.0, space, WHITE);
        }
        Look::BarButton { label, back } => {
            let (width, height) = (size.0, 30.0);
            let top = (BAR - height) / 2.0;
            let shape = |inset: f32| {
                move |x: f32, y: f32| {
                    let y = y - top;
                    let rect = rounded_rect((x, y), (width, height), inset, 5.0);
                    if !back {
                        return rect;
                    }
                    // The point on the left.
                    let slope = (height / 2.0 - inset - (y - height / 2.0).abs()) * 0.66;
                    rect.max((height / 2.0 * 0.66 - x + inset - slope) * 0.83)
                }
            };
            canvas.fill(shape(0.0), |_, _| ([0.19, 0.26, 0.38], 1.0));
            canvas.fill(shape(1.0), |_, y| {
                let t = (y - top) / height;
                let color = if t < 0.5 {
                    mix([0.55, 0.63, 0.75], [0.36, 0.46, 0.62], t * 2.0)
                } else {
                    mix([0.29, 0.4, 0.58], [0.31, 0.43, 0.61], t * 2.0 - 1.0)
                };
                (
                    if pressed {
                        mix(color, BLACK, 0.35)
                    } else {
                        color
                    },
                    1.0,
                )
            });
            let wide = text_width(label, 12.0, true);
            let x = (width - wide) / 2.0 + if *back { 4.0 } else { 0.0 };
            canvas.text(label, (x, 14.0), 12.0, width, [0.15, 0.2, 0.3]);
            canvas.text(label, (x, 15.0), 12.0, width, WHITE);
        }
        Look::Item(item, edges) => pages::render(&mut canvas, item, size, *edges, pressed),
    }
    canvas.picture()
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

/// How a button looks.
fn button_colors(style: Style) -> (Color, Color, Color) {
    match style {
        Style::Plain => ([1.0, 1.0, 1.0], [0.91, 0.92, 0.94], VALUE),
        Style::Blue => ([0.42, 0.6, 0.9], [0.13, 0.36, 0.78], WHITE),
        Style::Red => ([0.92, 0.45, 0.45], [0.72, 0.09, 0.09], WHITE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: (u32, u32, u32, u32) = (0, 0, 640, 960);

    /// The dashboard is there once, so there is one test for its behavior.
    #[test]
    fn it_opens_scrolls_and_closes() {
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
        dashboard().update(VIEWPORT);
        assert_eq!(dashboard().size, (320.0, 480.0));
        assert_eq!(dashboard().rows.len(), 30);
        assert!(dashboard().limit() > 500.0);

        // A row opens, unless the finger moves.
        assert!(touch_down((300.0, 400.0), VIEWPORT));
        touch_motion((300.0, 200.0), VIEWPORT);
        assert_eq!(dashboard().scroll, 100.0);
        std::thread::sleep(Duration::from_millis(100));
        touch_up((300.0, 200.0), VIEWPORT);
        assert_eq!(dashboard().stack.len(), 2);
        assert_eq!(dashboard().speed, 0.0);
        let row = dashboard().rows[3].action.clone();
        let y = (dashboard().rows[3].y - 100.0 + 5.0) * 2.0;
        assert!(touch_down((300.0, y), VIEWPORT));
        touch_up((300.0, y), VIEWPORT);
        let opened = dashboard().stack.last().cloned().unwrap();
        assert_eq!(row, Some(Action::Open(opened)));

        dashboard().update(VIEWPORT);
        let tap = |x: f32| {
            assert!(touch_down((x, 40.0), VIEWPORT));
            touch_up((x, 40.0), VIEWPORT);
            dashboard().update(VIEWPORT);
        };
        tap(40.0);
        assert_eq!(dashboard().stack.last(), Some(&Page::Games));
        assert!(take_finished().is_empty());
        tap(600.0);
        assert!(!dashboard().is_open);
        assert_eq!(take_finished(), vec![owner]);
        assert!(!touch_down((300.0, 300.0), VIEWPORT));

        // Every page can be shown, in every shape of screen.
        for viewport in [VIEWPORT, (0, 0, 1024, 768), (0, 0, 480, 320), (0, 0, 0, 0)] {
            for page in [
                Page::Home,
                Page::Games,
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
                let scale = dashboard.scale;
                for tile in dashboard.fixed.iter().chain(&dashboard.rows) {
                    let picture = render(&tile.look, tile.size, scale, false);
                    let bytes = picture.width as usize * picture.height as usize * 4;
                    assert_eq!(picture.pixels.len(), bytes);
                }
            }
        }

        // Nobody hears of it when the game itself closes it.
        open(Page::Home, Some(owner));
        close_for(owner);
        assert!(take_finished().is_empty());
        reset();
        assert!(!is_active() || DIRTY.load(Ordering::Relaxed));
    }
}
