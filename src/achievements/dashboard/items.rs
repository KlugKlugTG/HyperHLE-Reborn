/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! What pages consist of, and how it looks: the grouped tables, buttons,
//! switches and glossy tiles that iOS had until version 6.
//!
//! [layout] says once where everything in an item is. Drawing, the height and
//! what can be tapped all come from that.

use super::super::banner::draw_medal;
use super::super::canvas::{mix, rounded_rect, text_width, wrap, Canvas, Color, Picture};
use super::form::{self, Field, Kind};
use super::icons::Icon;
use super::{pictures, Action, Sheet};
use std::ops::Range;

pub(super) const PADDING: f32 = 10.0;
const RADIUS: f32 = 9.0;

pub(super) const WHITE: Color = [1.0, 1.0, 1.0];
pub(super) const BLACK: Color = [0.0, 0.0, 0.0];
pub(super) const HEADER: Color = [0.298, 0.337, 0.424];
pub(super) const VALUE: Color = [0.22, 0.329, 0.529];
const GRAY: Color = [0.42, 0.42, 0.44];
const LINE: Color = [0.8, 0.81, 0.82];
const LINK: Color = [0.12, 0.37, 0.81];
const NAME: Color = [0.176, 0.29, 0.486];
const CARD: Color = [0.97, 0.97, 0.97];
const DARK_RED: Color = [0.7, 0.08, 0.06];

/// Left, top, width and height, in points.
pub(super) type Area = (f32, f32, f32, f32);

pub(super) fn contains(area: Area, (x, y): (f32, f32)) -> bool {
    (area.0..area.0 + area.2).contains(&x) && (area.1..area.1 + area.3).contains(&y)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Style {
    Plain,
    Blue,
    Red,
    Dark,
}

/// A player: their picture, or the first letter of their name.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Face {
    pub name: String,
    pub picture: Option<String>,
    pub online: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum Left {
    #[default]
    Nothing,
    Medal(bool),
    Icon(Icon),
    Face(Face),
    /// A place in a ranking, with a medal for the first three.
    Place(i64, Face),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Fill {
    #[default]
    Normal,
    /// Not seen before.
    New,
    /// The player's own one, between others.
    Mine,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Cell {
    pub title: String,
    pub detail: String,
    pub value: String,
    pub left: Left,
    /// In a red circle, if it isn't zero.
    pub badge: i64,
    pub switch: Option<bool>,
    /// From 0 to 1.
    pub progress: Option<f32>,
    pub is_checked: bool,
    pub is_red: bool,
    pub fill: Fill,
    pub action: Option<Action>,
}

/// One of the golden tiles.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Count {
    pub icon: Icon,
    pub number: String,
    pub label: String,
    pub action: Option<Action>,
}

/// The dark plate at the top of a profile.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Plate {
    pub face: Face,
    pub verified: bool,
    pub lines: Vec<String>,
    pub text: String,
    pub action: Option<Action>,
}

/// What posts and comments have in common.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Writing {
    pub face: Face,
    pub author: Option<Action>,
    /// When, and the like.
    pub about: String,
    pub text: String,
    pub score: i64,
    /// 1, 0 or -1.
    pub vote: i64,
    pub up: Option<Action>,
    pub down: Option<Action>,
    pub more: Option<Action>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Post {
    pub writing: Writing,
    pub title: String,
    pub game: Option<(String, Action)>,
    /// Its number, and its size.
    pub photo: Option<(String, f32, f32)>,
    pub comments: String,
    /// None on the page of the post itself.
    pub open: Option<Action>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Comment {
    pub writing: Writing,
    pub depth: usize,
    /// None if there is nothing below it.
    pub is_folded: Option<bool>,
    pub fold: Option<Action>,
    pub answer: Option<(String, Action)>,
    pub is_gone: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Item {
    Header(String),
    /// Text between groups, or a gap.
    Note(String),
    Cell(Cell),
    /// A title and a longer text, as a part of a group.
    Text(String, String),
    /// Large text, for a code.
    Code(String),
    Button(String, Style, Action),
    /// Labels, and which one is selected.
    Segments(Vec<(String, Action)>, usize),
    Plate(Plate),
    Counts(Vec<Count>),
    /// Texts with colors.
    Badges(Vec<(String, Color)>),
    Post(Box<Post>),
    Comment(Box<Comment>),
    /// An entry of a form, its index, and where the cursor is.
    Field(Field, usize, Option<usize>),
    /// Bars from 0 to 1, what the height is, and what is on the left and right.
    Chart(Vec<f32>, String, String, String),
    Logo(String),
    /// A photo of this size.
    Photo(String, f32, f32),
}

impl Item {
    /// Whether it's a part of a white area with others.
    pub(super) fn is_grouped(&self) -> bool {
        matches!(
            self,
            Item::Cell(_) | Item::Text(..) | Item::Comment(_) | Item::Field(..) | Item::Chart(..)
        )
    }
    /// How much space is below it.
    pub(super) fn gap(&self) -> f32 {
        match self {
            Item::Header(_) => 4.0,
            Item::Note(_) => 10.0,
            _ => 12.0,
        }
    }
}

/// Which corners of an item in a group are round.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Edges {
    pub first: bool,
    pub last: bool,
}

/// Round corners, a thin line around it, and glass over the upper half.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Panel {
    radius: f32,
    line: (Color, f32),
    /// The colors at the top, above the middle, below it and at the bottom.
    colors: [Color; 4],
    opacity: f32,
}

#[derive(Clone, Debug, PartialEq)]
enum Mark {
    /// The white area behind parts of a group.
    Group(Edges, Fill),
    Panel(Area, Panel),
    Box(Area, Color, f32),
    Text {
        text: String,
        at: (f32, f32),
        size: f32,
        width: f32,
        bold: bool,
        color: Color,
        /// A second one below, one point higher or lower.
        shade: Option<(Color, f32)>,
    },
    Icon(Icon, (f32, f32), f32, Color, bool),
    Medal((f32, f32), f32, Metal),
    Face(Face, (f32, f32), f32),
    Photo(String, Area),
    Progress(Area, f32, Color),
    Switch((f32, f32), bool),
    Chevron((f32, f32)),
    Check((f32, f32)),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Metal {
    Gold,
    Silver,
    Bronze,
}

/// An item with a place for everything in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Layout {
    pub height: f32,
    marks: Vec<Mark>,
    /// What can be tapped. The last one that fits is meant.
    pub hits: Vec<(Area, Action)>,
    /// Is it blue all over when it's pressed, like a cell, or darker?
    is_cell: bool,
}

impl Layout {
    pub(super) fn hit(&self, point: (f32, f32)) -> Option<usize> {
        self.hits
            .iter()
            .rposition(|(area, _)| contains(*area, point))
    }
    /// Whether it shows this photo.
    pub(super) fn needs(&self, id: &str) -> bool {
        self.marks.iter().any(|mark| match mark {
            Mark::Face(face, ..) => face.picture.as_deref() == Some(id),
            Mark::Photo(photo, _) => photo == id,
            _ => false,
        })
    }

    fn text(&mut self, text: &str, at: (f32, f32), size: f32, width: f32, color: Color) {
        self.write(text, at, size, width, color, false, None);
    }
    fn bold(&mut self, text: &str, at: (f32, f32), size: f32, width: f32, color: Color) {
        self.write(text, at, size, width, color, true, None);
    }
    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        text: &str,
        at: (f32, f32),
        size: f32,
        width: f32,
        color: Color,
        bold: bool,
        shade: Option<(Color, f32)>,
    ) {
        if !text.is_empty() {
            self.marks.push(Mark::Text {
                text: text.to_string(),
                at,
                size,
                width: width.max(1.0),
                bold,
                color,
                shade,
            });
        }
    }
    fn hit_if(&mut self, area: Area, action: &Option<Action>) {
        if let Some(action) = action {
            self.hits.push((area, action.clone()));
        }
    }
}

// Texts with several lines

/// Where the lines of a text begin and end. Unlike [wrap] it keeps all that
/// was typed.
pub(super) fn break_lines(text: &str, size: f32, width: f32) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    loop {
        let end = text[start..].find('\n').map_or(text.len(), |at| start + at);
        let mut from = start;
        while text_width(&text[from..end], size, false) > width {
            // The longest part that fits, up to a space if there is one.
            let ends: Vec<usize> = text[from..end]
                .char_indices()
                .map(|(at, letter)| from + at + letter.len_utf8())
                .collect();
            let count =
                ends.partition_point(|&to| text_width(&text[from..to], size, false) <= width);
            let Some(&longest) = ends.get(count.max(1) - 1) else {
                break;
            };
            let to = text[from..longest]
                .rfind(' ')
                .map_or(longest, |space| from + space + 1);
            lines.push(from..to);
            from = to;
        }
        lines.push(from..end);
        if end == text.len() {
            return lines;
        }
        start = end + 1;
    }
}

/// The address at the beginning of a word, without what ends the sentence.
fn address(word: &str) -> Option<&str> {
    let is_address = word.starts_with("https://") || word.starts_with("http://");
    let address = word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '"']);
    let host = address.split_once("://").map_or("", |(_, host)| host);
    (is_address && !host.is_empty() && !word.contains(['<', '>', '"'])).then_some(address)
}

/// Adds a text whose addresses can be tapped. Returns its height.
fn flow(
    layout: &mut Layout,
    text: &str,
    at: (f32, f32),
    size: f32,
    width: f32,
    most: usize,
) -> f32 {
    let step = size * 1.25;
    let lines = break_lines(text, size, width);
    let is_cut = lines.len() > most;
    for (index, line) in lines.iter().take(most).enumerate() {
        let y = at.1 + index as f32 * step;
        let shown = text[line.clone()].trim_end();
        if is_cut && index + 1 == most {
            layout.text(&format!("{shown}…"), (at.0, y), size, width, BLACK);
            break;
        }
        // Everything between spaces, also if it begins on the line before.
        let mut from = line.start;
        let mut run = line.start;
        let place = |to: usize| at.0 + text_width(&text[line.start..to], size, false);
        let end = line.start + shown.len();
        while from < end {
            let to = text[from..end].find(' ').map_or(end, |space| from + space);
            let begin = text[..from].rfind([' ', '\n']).map_or(0, |space| space + 1);
            let finish = text[from..]
                .find([' ', '\n'])
                .map_or(text.len(), |space| from + space);
            if let Some(address) = address(&text[begin..finish]) {
                let to = to.min(begin + address.len());
                if from < to {
                    layout.text(&text[run..from], (place(run), y), size, width, BLACK);
                    let (left, right) = (place(from), place(to));
                    layout.text(&text[from..to], (left, y), size, width, LINK);
                    let under = (left, y + size * 1.12, right - left, 1.0);
                    layout.marks.push(Mark::Box(under, LINK, 1.0));
                    let area = (left - 4.0, y - 3.0, right - left + 8.0, step + 6.0);
                    layout.hits.push((area, Action::Url(address.to_string())));
                    run = to;
                }
            }
            from = to + 1;
        }
        if run < end {
            layout.text(&text[run..end], (place(run), y), size, width, BLACK);
        }
    }
    lines.len().min(most) as f32 * step
}

// Where everything is

fn glass(from: Color, to: Color, shine: f32) -> [Color; 4] {
    let middle = mix(from, to, 0.5);
    [
        mix(from, WHITE, shine),
        mix(middle, WHITE, shine / 2.0),
        middle,
        to,
    ]
}

/// How a button looks, and its text.
fn button_panel(style: Style) -> (Panel, Color, Option<(Color, f32)>) {
    let (colors, ink) = match style {
        Style::Plain => (
            [WHITE, [0.95; 3], [0.9, 0.9, 0.91], [0.93, 0.93, 0.94]],
            [0.19, 0.28, 0.44],
        ),
        Style::Blue => (
            [
                [0.55, 0.69, 0.92],
                [0.24, 0.46, 0.84],
                [0.12, 0.37, 0.81],
                [0.18, 0.45, 0.87],
            ],
            WHITE,
        ),
        Style::Red => (
            [
                [0.92, 0.55, 0.55],
                [0.81, 0.18, 0.18],
                [0.73, 0.06, 0.06],
                [0.8, 0.14, 0.14],
            ],
            WHITE,
        ),
        Style::Dark => (
            [
                [0.49, 0.51, 0.55],
                [0.27, 0.29, 0.33],
                [0.17, 0.2, 0.23],
                [0.23, 0.26, 0.3],
            ],
            WHITE,
        ),
    };
    let is_plain = style == Style::Plain;
    let line = if is_plain {
        ([0.63, 0.64, 0.66], 1.0)
    } else {
        (BLACK, 0.55)
    };
    let panel = Panel {
        radius: RADIUS,
        line,
        colors,
        opacity: 1.0,
    };
    (panel, ink, (!is_plain).then_some((BLACK, -1.0)))
}

/// `felt` is whether the page is dark.
pub(super) fn layout(item: &Item, width: f32, edges: Edges, felt: bool) -> Layout {
    let mut layout = Layout::default();
    // Text that is directly on the page.
    let (ink, shade) = if felt {
        (WHITE, Some(([0.05, 0.15, 0.08], 1.0)))
    } else {
        (HEADER, Some((WHITE, 1.0)))
    };
    if item.is_grouped() {
        let fill = match item {
            Item::Cell(cell) => cell.fill,
            _ => Fill::Normal,
        };
        layout.marks.push(Mark::Group(edges, fill));
    }
    match item {
        Item::Header(text) => {
            layout.write(text, (9.0, 4.0), 17.0, width - 18.0, ink, true, shade);
            layout.height = 26.0;
        }
        Item::Note(text) if text.is_empty() => layout.height = 2.0,
        Item::Note(text) => {
            let lines = wrap(text, 14.0, width - 20.0, 40);
            for (index, line) in lines.iter().enumerate() {
                let x = ((width - text_width(line, 14.0, false)) / 2.0).max(0.0);
                let at = (x, index as f32 * 18.0);
                layout.write(line, at, 14.0, width, ink, false, shade);
            }
            layout.height = lines.len() as f32 * 18.0 + 2.0;
        }
        Item::Cell(cell) => lay_cell(&mut layout, cell, width),
        Item::Text(title, text) => {
            let space = width - 2.0 * PADDING;
            let mut y = 9.0;
            for line in wrap(title, 16.0, space / 1.1, 4) {
                if !title.is_empty() {
                    layout.bold(&line, (PADDING, y), 16.0, space, BLACK);
                    y += 21.0;
                }
            }
            if !text.is_empty() {
                y += flow(&mut layout, text, (PADDING, y), 15.0, space, 400);
            }
            layout.height = (y + 8.0).max(30.0);
        }
        Item::Code(code) => {
            layout.height = 64.0;
            let whole = Edges {
                first: true,
                last: true,
            };
            layout.marks.push(Mark::Group(whole, Fill::Normal));
            // Longer ones are smaller.
            let size = 34.0 * ((width - 24.0) / text_width(code, 34.0, true)).min(1.0);
            let x = ((width - text_width(code, size, true)) / 2.0).max(0.0);
            layout.bold(code, (x, 32.0 - size * 0.56), size, width, VALUE);
        }
        Item::Button(label, style, action) => {
            layout.height = 44.0;
            let area = (0.0, 0.0, width, 44.0);
            let (panel, ink, shade) = button_panel(*style);
            layout.marks.push(Mark::Panel(area, panel));
            let x = ((width - text_width(label, 17.0, true)) / 2.0).max(8.0);
            layout.write(label, (x, 12.0), 17.0, width - 16.0, ink, true, shade);
            layout.hits.push((area, action.clone()));
        }
        Item::Segments(parts, selected) => lay_segments(&mut layout, parts, *selected, width),
        Item::Plate(plate) => lay_plate(&mut layout, plate, width),
        Item::Counts(counts) => lay_counts(&mut layout, counts, width),
        Item::Badges(badges) => {
            let (mut x, mut y) = (0.0, 0.0);
            for (text, color) in badges {
                let wide = (text_width(text, 13.0, true) + 22.0).min(width);
                if x > 0.0 && x + wide > width {
                    x = 0.0;
                    y += 30.0;
                }
                let panel = Panel {
                    radius: 12.0,
                    line: (BLACK, 0.5),
                    colors: glass(*color, *color, 0.5),
                    opacity: 1.0,
                };
                layout.marks.push(Mark::Panel((x, y, wide, 24.0), panel));
                let shade = Some((BLACK, -1.0));
                layout.write(
                    text,
                    (x + 11.0, y + 4.0),
                    13.0,
                    wide - 20.0,
                    WHITE,
                    true,
                    shade,
                );
                x += wide + 8.0;
            }
            layout.height = y + 24.0;
        }
        Item::Post(post) => lay_post(&mut layout, post, width),
        Item::Comment(comment) => lay_comment(&mut layout, comment, width),
        Item::Field(field, index, cursor) => lay_field(&mut layout, field, *index, *cursor, width),
        Item::Chart(bars, top, from, to) => {
            layout.text(top, (PADDING, 6.0), 12.0, width - 20.0, GRAY);
            let plot = (PADDING, 24.0, width - 2.0 * PADDING, 96.0);
            let line = |y| Mark::Box((plot.0, y, plot.2, 1.0), LINE, 1.0);
            layout.marks.push(line(plot.1));
            let step = plot.2 / bars.len().max(1) as f32;
            for (index, bar) in bars.iter().enumerate() {
                let high = (plot.3 * bar.clamp(0.0, 1.0)).max(if *bar > 0.0 { 2.0 } else { 0.0 });
                let area = (
                    plot.0 + index as f32 * step + 1.0,
                    plot.1 + plot.3 - high,
                    step - 2.0,
                    high,
                );
                layout
                    .marks
                    .push(Mark::Box(area, [0.165, 0.424, 0.847], 1.0));
            }
            layout.marks.push(line(plot.1 + plot.3));
            layout.text(from, (PADDING, 124.0), 12.0, width / 2.0, GRAY);
            let wide = text_width(to, 12.0, false);
            let x = width - PADDING - wide;
            layout.text(to, (x, 124.0), 12.0, wide + 4.0, GRAY);
            layout.height = 144.0;
        }
        Item::Photo(id, wide, high) => {
            let zoom = (width / wide.max(1.0)).min(240.0 / high.max(1.0)).min(1.0);
            let size = (wide * zoom, high * zoom);
            let area = ((width - size.0) / 2.0, 0.0, size.0, size.1);
            layout.marks.push(Mark::Photo(id.clone(), area));
            layout.height = size.1;
        }
        Item::Logo(name) => {
            let medal = Mark::Medal((width / 2.0, 40.0), 34.0, Metal::Gold);
            layout.marks.push(medal);
            let x = (width - text_width(name, 24.0, true)) / 2.0;
            layout.write(name, (x, 82.0), 24.0, width, ink, true, shade);
            layout.height = 116.0;
        }
    }
    layout
}

/// The space that a cell needs on the right, besides its text.
fn right_space(cell: &Cell) -> f32 {
    let badge = if cell.badge > 0 { 32.0 } else { 0.0 };
    let own = if cell.switch.is_some() {
        87.0
    } else if cell.is_checked || opens_something(cell) {
        27.0
    } else {
        PADDING
    };
    badge + own
}
fn opens_something(cell: &Cell) -> bool {
    matches!(cell.action, Some(Action::Open(_)))
}

fn lay_cell(layout: &mut Layout, cell: &Cell, width: f32) {
    let left = match &cell.left {
        Left::Nothing => PADDING,
        Left::Medal(_) => 48.0,
        Left::Icon(_) => 46.0,
        Left::Face(_) => 56.0,
        Left::Place(_, _) => 100.0,
    };
    let right = right_space(cell);
    let space = width - left - right;
    let bold_value = matches!(cell.left, Left::Place(..));
    let size = 16.0;
    let value_width = if cell.value.is_empty() {
        0.0
    } else {
        (text_width(&cell.value, size, bold_value) + 9.0).min(space * 0.6)
    };
    let space = space - value_width;
    let titles = wrap(&cell.title, 17.0, space / 1.08, 2);
    let details = if cell.detail.is_empty() {
        Vec::new()
    } else {
        wrap(&cell.detail, 13.0, space, 6)
    };
    let mut content = titles.len() as f32 * 20.0 + details.len() as f32 * 16.0;
    if cell.progress.is_some() {
        content += 14.0;
    }
    let least = match cell.left {
        Left::Face(_) | Left::Place(..) => 51.0,
        _ => 44.0,
    };
    let height = (content + 16.0).max(least);
    layout.height = height;
    layout.is_cell = true;
    let middle = height / 2.0;

    match &cell.left {
        Left::Nothing => (),
        Left::Medal(golden) => {
            let metal = if *golden { Metal::Gold } else { Metal::Silver };
            layout.marks.push(Mark::Medal((26.0, middle), 15.0, metal));
        }
        Left::Icon(icon) => {
            let at = (13.0, middle - 12.0);
            layout
                .marks
                .push(Mark::Icon(*icon, at, 24.0, [0.37, 0.45, 0.565], false));
        }
        Left::Face(face) => {
            let at = (10.0, middle - 18.0);
            layout.marks.push(Mark::Face(face.clone(), at, 36.0));
        }
        Left::Place(place, face) => {
            let metal = match place {
                1 => Some(Metal::Gold),
                2 => Some(Metal::Silver),
                3 => Some(Metal::Bronze),
                _ => None,
            };
            if let Some(metal) = metal {
                layout.marks.push(Mark::Medal((27.0, middle), 16.0, metal));
            }
            let text = place.to_string();
            let wide = text_width(&text, 15.0, true);
            let color = if metal.is_some() {
                [0.25, 0.16, 0.04]
            } else {
                [0.33, 0.38, 0.435]
            };
            let at = (27.0 - wide / 2.0, middle - 9.0);
            let shade = metal.map(|_| (WHITE, 1.0));
            layout.write(&text, at, 15.0, 46.0, color, true, shade);
            let at = (54.0, middle - 18.0);
            layout.marks.push(Mark::Face(face.clone(), at, 36.0));
        }
    }

    // The bar is below the title only.
    let has_bar_only = cell.progress.is_some() && details.is_empty();
    let beside = middle - if has_bar_only { 7.0 } else { 0.0 };
    let ink = if cell.is_red { DARK_RED } else { BLACK };
    let mut y = ((height - content) / 2.0).max(8.0) - 1.0;
    for line in &titles {
        layout.bold(line, (left, y), 17.0, space, ink);
        y += 20.0;
    }
    for line in &details {
        layout.text(line, (left, y), 13.0, space, GRAY);
        y += 16.0;
    }
    if let Some(progress) = cell.progress {
        let area = (left, y + 5.0, width - left - right, 9.0);
        let blue = [0.17, 0.44, 0.85];
        layout.marks.push(Mark::Progress(area, progress, blue));
    }
    if value_width > 0.0 {
        let wide = text_width(&cell.value, size, bold_value).min(value_width);
        let at = (width - right - wide, beside - 10.0);
        layout.write(&cell.value, at, size, value_width, VALUE, bold_value, None);
    }
    if cell.badge > 0 {
        lay_badge(layout, cell.badge, (width - right + 14.0, middle));
    }
    if let Some(is_on) = cell.switch {
        let at = (width - 87.0, middle - 13.5);
        layout.marks.push(Mark::Switch(at, is_on));
    } else if cell.is_checked {
        layout.marks.push(Mark::Check((width - 15.0, middle)));
    } else if opens_something(cell) {
        layout.marks.push(Mark::Chevron((width - 15.0, middle)));
    }
    layout.hit_if((0.0, 0.0, width, height), &cell.action);
}

/// The same as [lay_badge], alone.
pub(super) fn badge(number: i64, center: (f32, f32)) -> Layout {
    let mut layout = Layout::default();
    lay_badge(&mut layout, number, center);
    layout
}
/// A number in a red circle.
fn lay_badge(layout: &mut Layout, number: i64, (x, y): (f32, f32)) {
    let text = if number > 99 {
        "99+".to_string()
    } else {
        number.to_string()
    };
    let wide = text_width(&text, 12.0, true);
    let size = (wide + 11.0).max(20.0);
    let at = (x - size / 2.0, y - 10.0);
    let round = |inset: f32| {
        (
            at.0 + inset,
            at.1 + inset,
            size - 2.0 * inset,
            20.0 - 2.0 * inset,
        )
    };
    let panel = |radius, color| Panel {
        radius,
        line: (color, 0.0),
        colors: glass(color, color, if color == WHITE { 0.0 } else { 0.55 }),
        opacity: 1.0,
    };
    layout
        .marks
        .push(Mark::Panel(round(0.0), panel(10.0, WHITE)));
    let red = [0.85, 0.05, 0.05];
    layout.marks.push(Mark::Panel(round(2.0), panel(8.0, red)));
    layout.bold(&text, (x - wide / 2.0, y - 7.0), 12.0, size, WHITE);
}

fn lay_segments(layout: &mut Layout, parts: &[(String, Action)], selected: usize, width: f32) {
    layout.height = 32.0;
    let part = width / parts.len().max(1) as f32;
    let line = ([0.37, 0.42, 0.48], 1.0);
    let plain = [
        WHITE,
        [0.9, 0.915, 0.93],
        [0.85, 0.865, 0.89],
        [0.8, 0.825, 0.855],
    ];
    let blue = [
        [0.42, 0.6, 0.89],
        [0.23, 0.455, 0.82],
        [0.145, 0.39, 0.79],
        [0.23, 0.475, 0.86],
    ];
    // The parts are cut out of a whole one, for the round corners.
    let whole = Panel {
        radius: 7.0,
        line,
        colors: plain,
        opacity: 1.0,
    };
    let area = (0.0, 0.0, width, 32.0);
    layout.marks.push(Mark::Panel(area, whole));
    for (index, (label, action)) in parts.iter().enumerate() {
        let x = part * index as f32;
        let area = (x, 0.0, part, 32.0);
        let is_selected = index == selected;
        if is_selected {
            let is_end = index == 0 || index + 1 == parts.len();
            let panel = Panel {
                radius: if is_end { 7.0 } else { 0.0 },
                line,
                colors: blue,
                opacity: 1.0,
            };
            layout.marks.push(Mark::Panel(area, panel));
        } else if index > 0 && index != selected + 1 {
            let area = (x, 1.0, 1.0, 30.0);
            layout.marks.push(Mark::Box(area, [0.55, 0.59, 0.65], 1.0));
        }
        let ink = if is_selected {
            WHITE
        } else {
            [0.29, 0.34, 0.41]
        };
        let shade = is_selected.then_some((BLACK, -1.0));
        // Five words are a lot for a small telephone.
        let wide = text_width(label, 13.0, true);
        let size = (13.0 * (part - 6.0) / wide).clamp(10.0, 13.0);
        let wide = text_width(label, size, true).min(part - 4.0);
        let at = (x + (part - wide) / 2.0, 16.0 - size * 0.58);
        layout.write(label, at, size, part - 4.0, ink, true, shade);
        layout.hits.push((area, action.clone()));
    }
}

fn lay_plate(layout: &mut Layout, plate: &Plate, width: f32) {
    const FACE: f32 = 74.0;
    let left = 14.0 + FACE + 14.0;
    let space = width - left - 12.0;
    let text = if plate.text.is_empty() {
        Vec::new()
    } else {
        wrap(&plate.text, 14.0, space, 12)
    };
    let lines = plate.lines.len() as f32 * 18.0 + text.len() as f32 * 18.0;
    let height = (lines + 28.0 + 26.0).max(FACE + 28.0);
    layout.height = height;
    let dark = [0.06, 0.1, 0.07];
    let panel = Panel {
        radius: 12.0,
        line: (BLACK, 1.0),
        colors: [[0.35, 0.41, 0.37], [0.13, 0.18, 0.15], dark, dark],
        opacity: 0.78,
    };
    let area = (0.0, 0.0, width, height);
    layout.marks.push(Mark::Panel(area, panel));
    // A white frame.
    let frame = Panel {
        radius: 9.0,
        line: (BLACK, 0.4),
        colors: [WHITE; 4],
        opacity: 1.0,
    };
    layout
        .marks
        .push(Mark::Panel((14.0, 14.0, FACE, FACE), frame));
    let at = (17.0, 17.0);
    layout
        .marks
        .push(Mark::Face(plate.face.clone(), at, FACE - 6.0));
    let shade = Some((BLACK, -1.0));
    let mut y = ((height - lines - 26.0) / 2.0).max(12.0);
    let name = &plate.face.name;
    layout.write(name, (left, y), 22.0, space - 26.0, WHITE, true, shade);
    if plate.verified {
        let x = left + text_width(name, 22.0, true).min(space - 26.0) + 7.0;
        let blue = [0.16, 0.47, 0.88];
        let round = Panel {
            radius: 9.0,
            line: (WHITE, 0.8),
            colors: [blue; 4],
            opacity: 1.0,
        };
        layout
            .marks
            .push(Mark::Panel((x, y + 4.0, 18.0, 18.0), round));
        let check = Mark::Text {
            text: "✓".to_string(),
            at: (x + 4.0, y + 5.0),
            size: 12.0,
            width: 18.0,
            bold: true,
            color: WHITE,
            shade: None,
        };
        layout.marks.push(check);
    }
    y += 27.0;
    for line in plate.lines.iter().chain(&text) {
        layout.text(line, (left, y), 14.0, space, [0.82, 0.86, 0.83]);
        y += 18.0;
    }
    layout.hit_if(area, &plate.action);
}

fn lay_counts(layout: &mut Layout, counts: &[Count], width: f32) {
    let columns = if width < 420.0 {
        2
    } else {
        counts.len().max(1)
    };
    let gap = 9.0;
    let wide = (width - gap * (columns - 1) as f32) / columns as f32;
    const HIGH: f32 = 83.0;
    for (index, count) in counts.iter().enumerate() {
        let (column, row) = (index % columns, index / columns);
        let area = (
            column as f32 * (wide + gap),
            row as f32 * (HIGH + gap),
            wide,
            HIGH,
        );
        let panel = Panel {
            radius: RADIUS,
            line: ([0.43, 0.325, 0.11], 1.0),
            colors: [
                [1.0, 0.965, 0.84],
                [0.94, 0.843, 0.57],
                [0.9, 0.773, 0.424],
                [0.94, 0.843, 0.56],
            ],
            opacity: 1.0,
        };
        layout.marks.push(Mark::Panel(area, panel));
        let center = area.0 + wide / 2.0;
        let brown = [0.35, 0.27, 0.12];
        let at = (center - 11.0, area.1 + 9.0);
        layout
            .marks
            .push(Mark::Icon(count.icon, at, 22.0, brown, false));
        let ink = [0.227, 0.165, 0.04];
        let mut centered = |text: &str, y: f32, size: f32, bold: bool| {
            let space = wide - 6.0;
            let long = text_width(text, size, bold).min(space);
            let at = (center - long / 2.0, area.1 + y);
            layout.write(text, at, size, space + 1.0, ink, bold, None);
        };
        centered(&count.number, 34.0, 19.0, true);
        centered(&count.label, 60.0, 12.0, false);
        layout.hit_if(area, &count.action);
    }
    let rows = counts.len().div_ceil(columns).max(1) as f32;
    layout.height = rows * (HIGH + gap) - gap;
}

/// The arrows and the number between them. Returns the width.
fn lay_votes(layout: &mut Layout, writing: &Writing, at: (f32, f32), with_line: bool) -> f32 {
    let text = writing.score.to_string();
    let number = text_width(&text, 14.0, true).max(18.0);
    let wide = 34.0 + number + 34.0;
    if with_line {
        let panel = Panel {
            radius: 14.0,
            line: ([0.66, 0.69, 0.73], 1.0),
            colors: [
                WHITE,
                [0.914, 0.92, 0.933],
                [0.867, 0.88, 0.9],
                [0.914, 0.92, 0.933],
            ],
            opacity: 1.0,
        };
        layout
            .marks
            .push(Mark::Panel((at.0, at.1, wide, 28.0), panel));
    }
    let gray = [0.54, 0.58, 0.64];
    let up = if writing.vote > 0 {
        [0.88, 0.35, 0.04]
    } else {
        gray
    };
    let down = if writing.vote < 0 {
        [0.23, 0.385, 0.85]
    } else {
        gray
    };
    let y = at.1 + 5.0;
    let right = at.0 + 34.0 + number;
    layout
        .marks
        .push(Mark::Icon(Icon::Arrow, (at.0 + 9.0, y), 18.0, up, false));
    layout
        .marks
        .push(Mark::Icon(Icon::Arrow, (right + 7.0, y), 18.0, down, true));
    let x = at.0 + 34.0 + (number - text_width(&text, 14.0, true)) / 2.0;
    layout.bold(
        &text,
        (x, at.1 + 6.0),
        14.0,
        number + 4.0,
        [0.22, 0.275, 0.353],
    );
    // Fingers are larger than arrows.
    let area = |x: f32| (x, at.1 - 6.0, 34.0 + number / 2.0, 40.0);
    layout.hit_if(area(at.0), &writing.up);
    layout.hit_if(area(at.0 + 34.0 + number / 2.0), &writing.down);
    wide
}

fn lay_dots(layout: &mut Layout, writing: &Writing, center: (f32, f32)) {
    if writing.more.is_some() {
        let at = (center.0 - 11.0, center.1 - 11.0);
        let gray = [0.545, 0.58, 0.63];
        layout
            .marks
            .push(Mark::Icon(Icon::More, at, 22.0, gray, false));
        let area = (center.0 - 24.0, center.1 - 20.0, 48.0, 40.0);
        layout.hit_if(area, &writing.more);
    }
}

fn lay_post(layout: &mut Layout, post: &Post, width: f32) {
    let whole = Edges {
        first: true,
        last: true,
    };
    layout.marks.push(Mark::Group(whole, Fill::Normal));
    let writing = &post.writing;
    // Everything opens the post, except for what has an own meaning.
    layout.hit_if((0.0, 0.0, width, 1e6), &post.open);
    layout
        .marks
        .push(Mark::Face(writing.face.clone(), (10.0, 10.0), 36.0));
    let space = width - 56.0 - 50.0;
    let name = &writing.face.name;
    layout.bold(name, (56.0, 10.0), 15.0, space, NAME);
    let wide = text_width(name, 15.0, true).min(space);
    layout.hit_if((4.0, 4.0, 52.0 + wide + 8.0, 27.0), &writing.author);
    let mut x = 56.0;
    if let Some((game, action)) = &post.game {
        let most = space - text_width(&writing.about, 12.0, false) - 16.0;
        layout.bold(game, (x, 30.0), 12.0, most, NAME);
        let wide = text_width(game, 12.0, true).min(most);
        layout
            .hits
            .push(((x - 4.0, 28.0, wide + 8.0, 22.0), action.clone()));
        x += wide;
        layout.text(" · ", (x, 30.0), 12.0, 20.0, GRAY);
        x += text_width(" · ", 12.0, false);
    }
    layout.text(&writing.about, (x, 30.0), 12.0, width - x - 50.0, GRAY);
    lay_dots(layout, writing, (width - 27.0, 28.0));

    let left = 12.0;
    let space = width - 2.0 * left;
    let mut y = 53.0;
    let most = if post.open.is_some() { 3 } else { 20 };
    for line in wrap(&post.title, 19.0, space / 1.08, most) {
        layout.bold(&line, (left, y), 19.0, space, BLACK);
        y += 23.0;
    }
    y += 3.0;
    if let Some((id, wide, high)) = &post.photo {
        let zoom = (space / wide.max(1.0)).min(380.0 / high.max(1.0)).min(1.5);
        let size = (wide * zoom, high * zoom);
        let area = ((width - size.0) / 2.0, y + 2.0, size.0, size.1);
        layout.marks.push(Mark::Photo(id.clone(), area));
        y += size.1 + 10.0;
    }
    if !writing.text.is_empty() {
        let most = if post.open.is_some() { 6 } else { 2000 };
        y += flow(layout, &writing.text, (left, y), 16.0, space, most) + 6.0;
    }
    y += 3.0;
    // The gray part at the bottom.
    layout
        .marks
        .push(Mark::Box((1.0, y, width - 2.0, 1.0), LINE, 1.0));
    let foot = (1.0, y + 1.0, width - 2.0, 39.0);
    let panel = Panel {
        radius: RADIUS - 1.0,
        line: (WHITE, 0.0),
        colors: [
            [0.96, 0.963, 0.97],
            [0.92, 0.93, 0.945],
            [0.92, 0.93, 0.945],
            [0.89, 0.9, 0.92],
        ],
        opacity: 1.0,
    };
    layout.marks.push(Mark::Panel(foot, panel));
    let wide = lay_votes(layout, writing, (10.0, y + 7.0), true);
    let x = 10.0 + wide + 14.0;
    let color = [0.33, 0.39, 0.48];
    layout
        .marks
        .push(Mark::Icon(Icon::Posts, (x, y + 11.0), 20.0, color, false));
    layout.bold(
        &post.comments,
        (x + 26.0, y + 13.0),
        14.0,
        width - x - 36.0,
        color,
    );
    layout.height = y + 41.0;
    for (area, _) in &mut layout.hits {
        area.3 = area.3.min(layout.height);
    }
}

fn lay_comment(layout: &mut Layout, comment: &Comment, width: f32) {
    const STEP: f32 = 11.0;
    let writing = &comment.writing;
    let depth = comment.depth.min(8);
    let left = 10.0 + depth as f32 * STEP;
    let gray = [0.545, 0.58, 0.63];
    let mut x = left;
    if let Some(is_folded) = comment.is_folded {
        let sign = if is_folded { "+" } else { "–" };
        layout.bold(sign, (x, 9.0), 15.0, 14.0, gray);
    }
    x += 14.0;
    let space = width - x - PADDING;
    if comment.is_gone {
        layout.text(&writing.about, (x, 10.0), 13.0, space, GRAY);
        layout.height = 34.0;
    } else {
        let name = &writing.face.name;
        layout
            .marks
            .push(Mark::Face(writing.face.clone(), (x, 8.0), 22.0));
        layout.bold(name, (x + 29.0, 9.0), 14.0, space - 80.0, NAME);
        let wide = text_width(name, 14.0, true).min(space - 80.0);
        let at = (x + 29.0 + wide + 7.0, 11.0);
        layout.text(&writing.about, at, 12.0, width - at.0 - 6.0, GRAY);
        let mut y = 34.0;
        if comment.is_folded != Some(true) {
            y += flow(layout, &writing.text, (x, y), 15.0, space, 2000) + 3.0;
            let wide = lay_votes(layout, writing, (x - 9.0, y), false);
            let mut at = x - 9.0 + wide + 8.0;
            if let Some((label, action)) = &comment.answer {
                let color = [0.33, 0.39, 0.48];
                layout.bold(label, (at, y + 6.0), 14.0, 120.0, color);
                let long = text_width(label, 14.0, true);
                let area = (at - 8.0, y - 4.0, long + 16.0, 36.0);
                layout.hits.push((area, action.clone()));
                at += long + 26.0;
            }
            lay_dots(layout, writing, (at, y + 14.0));
            y += 32.0;
        }
        layout.height = y;
        // The name opens the profile, the rest of the line folds.
        let end = x + 29.0 + wide + 4.0;
        layout.hit_if((end, 0.0, width - end, 32.0), &comment.fold);
        layout.hit_if((0.0, 0.0, x, 32.0), &comment.fold);
        layout.hit_if((x, 2.0, 29.0 + wide + 4.0, 30.0), &writing.author);
    }
    for index in 0..depth {
        let area = (12.0 + index as f32 * STEP, 0.0, 2.0, layout.height - 1.0);
        layout.marks.push(Mark::Box(area, [0.79, 0.82, 0.875], 1.0));
    }
}

/// `UIActionSheet`. Its buttons are in two columns if it's too high.
pub(super) fn lay_sheet(sheet: &Sheet, width: f32, most: f32) -> Layout {
    let mut layout = Layout::default();
    let space = width - 32.0;
    let shade = Some((BLACK, -1.0));
    let mut y = 14.0;
    for (text, size) in [(&sheet.title, 17.0), (&sheet.text, 14.0)] {
        if text.is_empty() {
            continue;
        }
        for line in wrap(text, size, space / 1.05, 14) {
            let wide = text_width(&line, size, size > 15.0).min(space);
            let at = ((width - wide) / 2.0, y);
            layout.write(&line, at, size, space, WHITE, size > 15.0, shade);
            y += size * 1.3;
        }
        y += 6.0;
    }
    y += 2.0;
    const STEP: f32 = 52.0;
    let count = sheet.buttons.len();
    let columns = if y + count as f32 * STEP + 6.0 > most {
        2
    } else {
        1
    };
    let wide = (space - 10.0 * (columns - 1) as f32) / columns as f32;
    for (index, (label, style, action)) in sheet.buttons.iter().enumerate() {
        let x = 16.0 + (index % columns) as f32 * (wide + 10.0);
        let top = y + (index / columns) as f32 * STEP;
        let area = (x, top, wide, 43.0);
        let (panel, ink, shade) = button_panel(*style);
        layout.marks.push(Mark::Panel(area, panel));
        let size = (17.0 * (wide - 16.0) / text_width(label, 17.0, true)).clamp(11.0, 17.0);
        let long = text_width(label, size, true).min(wide - 12.0);
        let at = (x + (wide - long) / 2.0, top + 21.0 - size * 0.57);
        layout.write(label, at, size, wide - 10.0, ink, true, shade);
        layout.hits.push((area, action.clone()));
    }
    layout.height = y + count.div_ceil(columns) as f32 * STEP + 4.0;
    layout
}

/// Where the text of a field is, relative to the field, and its size.
fn field_text(field: &Field, width: f32) -> (f32, f32, f32, f32) {
    if field.kind == Kind::Area {
        let top = if field.label.is_empty() { 10.0 } else { 32.0 };
        return (PADDING, top, width - 2.0 * PADDING, 16.0);
    }
    let label = text_width(&field.label, 16.0, true);
    let left = if field.label.is_empty() {
        PADDING
    } else {
        (label + 22.0).clamp(width * 0.34, width * 0.55)
    };
    (left, 12.0, width - left - PADDING, 16.0)
}

/// Which letter is meant by a tap on a field.
pub(super) fn letter_at(field: &Field, width: f32, (x, y): (f32, f32)) -> usize {
    let (left, top, wide, size) = field_text(field, width);
    let shown = form::shown(field);
    let line = if field.kind == Kind::Area {
        let lines = break_lines(&shown, size, wide);
        let index = ((y - top) / 20.0).max(0.0) as usize;
        lines[index.min(lines.len() - 1)].clone()
    } else {
        0..shown.len()
    };
    let nearest = shown[line.clone()]
        .char_indices()
        .map(|(at, _)| line.start + at)
        .chain([line.end])
        .min_by(|a, b| {
            let distance =
                |at: usize| (left + text_width(&shown[line.start..at], size, false) - x).abs();
            distance(*a).total_cmp(&distance(*b))
        });
    form::from_shown(field, nearest.unwrap_or(line.end))
}

fn lay_field(layout: &mut Layout, field: &Field, index: usize, cursor: Option<usize>, width: f32) {
    let (left, top, space, size) = field_text(field, width);
    let shown = form::shown(field);
    let blue = [0.26, 0.42, 0.95];
    match &field.kind {
        Kind::Area => {
            layout.bold(&field.label, (PADDING, 9.0), 16.0, space, BLACK);
            let lines = break_lines(&shown, size, space);
            for (row, line) in lines.iter().enumerate() {
                let y = top + row as f32 * 20.0;
                layout.text(&shown[line.clone()], (left, y), size, space + 6.0, VALUE);
            }
            if let Some(cursor) = cursor {
                let row = lines
                    .iter()
                    .rposition(|line| line.start <= cursor)
                    .unwrap_or(0);
                let end = cursor.min(lines[row].end);
                let x = left + text_width(&shown[lines[row].start..end], size, false);
                let area = (x, top + row as f32 * 20.0 - 1.0, 2.0, 20.0);
                layout.marks.push(Mark::Box(area, blue, 1.0));
            }
            if shown.is_empty() {
                layout.text(&field.hint, (left, top), size, space, [0.6, 0.6, 0.62]);
            }
            layout.height = top + lines.len().max(4) as f32 * 20.0 + 10.0;
            let area = (0.0, 0.0, width, layout.height);
            layout.hits.push((area, Action::Edit(index)));
        }
        Kind::Text | Kind::Password | Kind::Number => {
            layout.height = 44.0;
            layout.bold(&field.label, (PADDING, 12.0), 16.0, left - PADDING, BLACK);
            // The part around the cursor, if it's too long.
            let end = cursor.map_or(0, |cursor| form::to_shown(field, cursor));
            let mut from = 0;
            while text_width(&shown[from..end], size, false) > space - 4.0 {
                from += shown[from..].chars().next().map_or(1, char::len_utf8);
            }
            layout.text(&shown[from..], (left, top), size, space, VALUE);
            if cursor.is_some() {
                let x = left + text_width(&shown[from..end], size, false);
                layout
                    .marks
                    .push(Mark::Box((x, 11.0, 2.0, 21.0), blue, 1.0));
            }
            if shown.is_empty() {
                layout.text(&field.hint, (left, top), size, space, [0.6, 0.6, 0.62]);
            }
            let area = (0.0, 0.0, width, 44.0);
            layout.hits.push((area, Action::Edit(index)));
        }
        Kind::Switch | Kind::Choice(_) | Kind::Photo => {
            let (value, action) = match &field.kind {
                Kind::Switch => (String::new(), Action::Flip(index)),
                Kind::Photo => (shown, Action::ChoosePhoto),
                _ => (shown, Action::Open(super::Page::Choose(index))),
            };
            let cell = Cell {
                title: field.label.clone(),
                value,
                switch: (field.kind == Kind::Switch).then(|| !field.value.is_empty()),
                action: Some(action),
                ..Cell::default()
            };
            lay_cell(layout, &cell, width);
        }
    }
}

// Drawing

fn draw_panel(canvas: &mut Canvas, area: Area, panel: &Panel) {
    let (at, size) = ((area.0, area.1), (area.2, area.3));
    let shape = |inset: f32| {
        move |x: f32, y: f32| rounded_rect((x - at.0, y - at.1), size, inset, panel.radius)
    };
    let (color, opacity) = panel.line;
    let inset = if opacity > 0.0 { 1.0 } else { 0.0 };
    canvas.fill_in(area, shape(inset), |_, y| {
        let t = (y - at.1) / size.1 * 2.0;
        let [a, b, c, d] = panel.colors;
        let color = if t < 1.0 {
            mix(a, b, t)
        } else {
            mix(c, d, t - 1.0)
        };
        (color, panel.opacity)
    });
    if opacity > 0.0 {
        let (outer, inner) = (shape(0.0), shape(1.0));
        canvas.fill_in(
            area,
            |x, y| outer(x, y).max(-inner(x, y)),
            |_, _| (color, opacity),
        );
    }
}

/// The part of a white area that this item has. The others go on above and
/// below it.
fn draw_group(
    canvas: &mut Canvas,
    (width, height): (f32, f32),
    edges: Edges,
    color: impl Fn(f32) -> Color,
) {
    let above = if edges.first { 0.0 } else { 20.0 };
    let below = if edges.last { 0.0 } else { 20.0 };
    let whole = (width, height + above + below);
    canvas.fill(
        |x, y| rounded_rect((x, y + above), whole, 0.0, RADIUS),
        |_, _| ([0.67, 0.68, 0.7], 1.0),
    );
    canvas.fill(
        |x, y| rounded_rect((x, y + above), whole, 1.0, RADIUS),
        |_, y| {
            let is_line = !edges.last && y >= height - 1.0;
            (if is_line { LINE } else { color(y / height) }, 1.0)
        },
    );
}

fn draw_face(canvas: &mut Canvas, face: &Face, at: (f32, f32), size: f32) {
    let radius = size / 6.0;
    let area = (at.0, at.1, size, size);
    let picture = face.picture.as_deref().and_then(pictures::get);
    if let Some(picture) = picture {
        canvas.image(&picture, at, (size, size), radius);
        let around = |x: f32, y: f32| rounded_rect((x - at.0, y - at.1), (size, size), 0.0, radius);
        let inside = |x: f32, y: f32| rounded_rect((x - at.0, y - at.1), (size, size), 1.0, radius);
        canvas.fill_in(
            area,
            |x, y| around(x, y).max(-inside(x, y)),
            |_, _| (BLACK, 0.45),
        );
    } else {
        let (from, to) = ([0.65, 0.7, 0.77], [0.39, 0.45, 0.54]);
        let panel = Panel {
            radius,
            line: (BLACK, 0.5),
            colors: [from, mix(from, to, 0.5), mix(from, to, 0.5), to],
            opacity: 1.0,
        };
        draw_panel(canvas, area, &panel);
        let letter: String = face
            .name
            .chars()
            .next()
            .map(|letter| letter.to_uppercase().collect())
            .unwrap_or_default();
        let text = size * 0.5;
        let wide = text_width(&letter, text, true);
        let x = at.0 + (size - wide) / 2.0;
        let y = at.1 + size / 2.0 - text * 0.58;
        canvas.text(&letter, (x, y - 1.0), text, size, [0.2, 0.24, 0.3]);
        canvas.text(&letter, (x, y), text, size, WHITE);
    }
    if face.online {
        let radius = (size * 0.18).clamp(4.0, 8.5);
        let center = (at.0 + size - radius * 0.35, at.1 + size - radius * 0.35);
        let circle =
            |radius: f32| move |x: f32, y: f32| (x - center.0).hypot(y - center.1) - radius;
        let near = (
            center.0 - radius,
            center.1 - radius,
            2.0 * radius,
            2.0 * radius,
        );
        canvas.fill_in(near, circle(radius), |_, _| (WHITE, 1.0));
        canvas.fill_in(near, circle(radius * 0.76), |_, y| {
            let t = (y - near.1) / near.3;
            (mix([0.56, 0.89, 0.49], [0.145, 0.6, 0.09], t), 1.0)
        });
    }
}

fn draw_metal(canvas: &mut Canvas, center: (f32, f32), radius: f32, metal: Metal) {
    let size = (2.0 * radius + 2.0) * canvas.scale;
    // It's drawn apart, to give it another color.
    let mut medal = Canvas::new((size, size), 1.0);
    let middle = (size / 2.0, size / 2.0);
    draw_medal(
        &mut medal,
        middle,
        radius * canvas.scale,
        metal != Metal::Silver,
    );
    if metal == Metal::Bronze {
        for pixel in &mut medal.pixels {
            *pixel = [pixel[0] * 0.84, pixel[1] * 0.6, pixel[2] * 0.55, pixel[3]];
        }
    }
    let half = size / 2.0 / canvas.scale;
    let at = (center.0 - half, center.1 - half);
    canvas.image(&medal.picture(), at, (2.0 * half, 2.0 * half), 0.0);
}

/// `UIProgressView`
fn draw_progress(canvas: &mut Canvas, area: Area, progress: f32, color: Color) {
    let (at, size) = ((area.0, area.1), (area.2, area.3));
    let done = size.0 * progress.clamp(0.0, 1.0);
    let radius = size.1 / 2.0;
    let shape =
        |inset: f32| move |x: f32, y: f32| rounded_rect((x - at.0, y - at.1), size, inset, radius);
    canvas.fill_in(area, shape(0.0), |_, _| ([0.48, 0.52, 0.58], 1.0));
    canvas.fill_in(area, shape(1.0), |x, y| {
        let t = (y - at.1) / size.1;
        let color = if x - at.0 < done {
            mix(mix(color, WHITE, 0.6), color, (t * 1.6).min(1.0))
        } else {
            mix([0.77, 0.79, 0.82], WHITE, t)
        };
        (color, 1.0)
    });
}

/// `UISwitch` as it was in iOS 5 and 6.
fn draw_switch(canvas: &mut Canvas, at: (f32, f32), is_on: bool) {
    let size = (77.0, 27.0);
    let area = (at.0, at.1, size.0, size.1);
    let shape =
        |inset: f32| move |x: f32, y: f32| rounded_rect((x - at.0, y - at.1), size, inset, 13.5);
    canvas.fill_in(area, shape(0.0), |_, _| ([0.5, 0.52, 0.55], 1.0));
    canvas.fill_in(area, shape(1.0), |_, y| {
        let t = (y - at.1) / size.1;
        let color = if is_on {
            mix([0.0, 0.32, 0.78], [0.35, 0.62, 0.95], t)
        } else {
            mix([0.8, 0.8, 0.81], [0.98, 0.98, 0.98], t)
        };
        (color, 1.0)
    });
    let knob = (at.0 + if is_on { size.0 - 13.5 } else { 13.5 }, at.1 + 13.5);
    // The signs that switches have for people who want labels.
    let sign = (at.0 + if is_on { 24.0 } else { 53.0 }, knob.1);
    canvas.fill_in(
        area,
        |x, y| {
            let (x, y) = (x - sign.0, y - sign.1);
            if is_on {
                (x.abs() - 1.0).max(y.abs() - 6.0)
            } else {
                (x.hypot(y) - 5.0).abs() - 1.0
            }
        },
        |_, _| (if is_on { WHITE } else { [0.45, 0.45, 0.47] }, 1.0),
    );
    let circle = |radius: f32| move |x: f32, y: f32| (x - knob.0).hypot(y - knob.1) - radius;
    canvas.fill_in(area, circle(13.5), |_, _| ([0.52, 0.54, 0.57], 1.0));
    canvas.fill_in(area, circle(12.5), |_, y| {
        (mix([0.85, 0.85, 0.86], WHITE, (y - at.1) / size.1), 1.0)
    });
}

/// Two lines that meet, `lines` from the center.
fn draw_strokes(canvas: &mut Canvas, center: (f32, f32), lines: [[f32; 4]; 2], color: Color) {
    let area = (center.0 - 9.0, center.1 - 9.0, 18.0, 18.0);
    canvas.fill_in(
        area,
        |x, y| {
            let (x, y) = (x - center.0, y - center.1);
            let distance = |[ax, ay, bx, by]: [f32; 4]| {
                let (dx, dy) = (bx - ax, by - ay);
                let t = ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy);
                let t = t.clamp(0.0, 1.0);
                (x - ax - t * dx).hypot(y - ay - t * dy)
            };
            distance(lines[0]).min(distance(lines[1])) - 1.5
        },
        |_, _| (color, 1.0),
    );
}

/// Draws an item. `pressed` is which of its hits a finger is on.
pub(super) fn render(
    layout: &Layout,
    size: (f32, f32),
    scale: f32,
    pressed: Option<usize>,
) -> Picture {
    let mut canvas = Canvas::new(size, scale);
    draw(&mut canvas, layout, size, pressed);
    canvas.picture()
}
pub(super) fn draw(canvas: &mut Canvas, layout: &Layout, size: (f32, f32), pressed: Option<usize>) {
    let is_blue = layout.is_cell && pressed.is_some();
    let ink = |color: Color| if is_blue { WHITE } else { color };
    for mark in &layout.marks {
        match mark {
            Mark::Group(edges, fill) => {
                draw_group(canvas, size, *edges, |t| match (is_blue, fill) {
                    (true, _) => mix([0.02, 0.55, 0.96], [0.0, 0.36, 0.9], t),
                    (_, Fill::Normal) => CARD,
                    (_, Fill::New) => [0.875, 0.918, 0.984],
                    (_, Fill::Mine) => mix([0.99, 0.96, 0.81], [0.965, 0.89, 0.61], t),
                })
            }
            Mark::Panel(area, panel) => draw_panel(canvas, *area, panel),
            Mark::Box(area, color, opacity) => canvas.fill_in(
                *area,
                |x, y| rounded_rect((x - area.0, y - area.1), (area.2, area.3), 0.0, 0.0),
                |_, _| (*color, *opacity),
            ),
            Mark::Text {
                text,
                at,
                size,
                width,
                bold,
                color,
                shade,
            } => {
                let mut write = |at: (f32, f32), color: Color| {
                    if *bold {
                        canvas.text(text, at, *size, *width, color);
                    } else {
                        canvas.plain_text(text, at, *size, *width, color);
                    }
                };
                if let (Some((shade, down)), false) = (shade, is_blue) {
                    write((at.0, at.1 + down), *shade);
                }
                write(*at, ink(*color));
            }
            Mark::Icon(icon, at, size, color, is_turned) => {
                let color = ink(*color);
                icon.draw(canvas, *at, *size, *is_turned, |_| (color, 1.0));
            }
            Mark::Medal(center, radius, metal) => {
                draw_metal(canvas, *center, *radius, *metal);
            }
            Mark::Face(face, at, size) => draw_face(canvas, face, *at, *size),
            Mark::Photo(id, area) => {
                let place = ((area.0, area.1), (area.2, area.3));
                match pictures::get(id) {
                    Some(picture) => canvas.image(&picture, place.0, place.1, 3.0),
                    None => canvas.fill_in(
                        *area,
                        |x, y| rounded_rect((x - area.0, y - area.1), place.1, 0.0, 3.0),
                        |_, _| ([0.88, 0.89, 0.9], 1.0),
                    ),
                }
            }
            Mark::Progress(area, progress, color) => {
                draw_progress(canvas, *area, *progress, *color);
            }
            Mark::Switch(at, is_on) => draw_switch(canvas, *at, *is_on),
            Mark::Chevron(center) => {
                let lines = [[-2.5, -5.0, 2.5, 0.0], [2.5, 0.0, -2.5, 5.0]];
                draw_strokes(canvas, *center, lines, ink([0.5, 0.5, 0.52]));
            }
            Mark::Check(center) => {
                let lines = [[-6.0, 0.0, -2.0, 4.5], [-2.0, 4.5, 6.0, -5.5]];
                draw_strokes(canvas, *center, lines, ink(VALUE));
            }
        }
    }
    if let (Some(index), false) = (pressed, layout.is_cell) {
        if let Some((area, _)) = layout.hits.get(index) {
            canvas.darken(*area, 0.78);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_get_more_lines() {
        let edges = Edges::default();
        let height =
            |cell: &Cell, width| layout(&Item::Cell(cell.clone()), width, edges, false).height;
        let mut row = Cell {
            title: "Title".to_string(),
            ..Cell::default()
        };
        assert_eq!(height(&row, 300.0), 44.0);
        row.detail = "Collect all of the coins ".repeat(6);
        assert!(height(&row, 300.0) > height(&row, 900.0));
        assert!(height(&row, 900.0) > 44.0);
    }

    #[test]
    fn lines_keep_every_letter() {
        let text = "One two  three\n\nééééééééééééééééééééééé four ";
        for width in [0.0, 30.0, 60.0, 500.0] {
            let lines = break_lines(text, 16.0, width);
            assert_eq!(lines[0].start, 0);
            assert_eq!(lines.last().unwrap().end, text.len());
            for pair in lines.windows(2) {
                let between = &text[pair[0].end..pair[1].start];
                assert!(between.is_empty() || between == "\n");
            }
        }
        assert_eq!(break_lines("", 16.0, 50.0), [0..0]);
        assert_eq!(break_lines("a\n", 16.0, 50.0), [0..1, 2..2]);
    }

    #[test]
    fn addresses_can_be_tapped() {
        for (word, expected) in [
            (
                "https://example.org/a?b=1.",
                Some("https://example.org/a?b=1"),
            ),
            ("http://example.org", Some("http://example.org")),
            ("https://", None),
            ("https://a\"onclick", None),
            ("javascript:alert(1)", None),
            ("example.org", None),
        ] {
            assert_eq!(address(word), expected, "{word}");
        }
        let mut shown = Layout::default();
        let text = "Look at https://example.org/a/very/long/address/that/needs/lines, now";
        flow(&mut shown, text, (0.0, 0.0), 16.0, 150.0, 100);
        let target =
            Action::Url("https://example.org/a/very/long/address/that/needs/lines".to_string());
        assert!(shown.hits.len() > 1);
        assert!(shown.hits.iter().all(|(_, action)| *action == target));
    }
}
