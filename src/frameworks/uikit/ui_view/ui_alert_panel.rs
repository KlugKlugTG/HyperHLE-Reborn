/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! What `UIAlertView`, `UIActionSheet` and `UIAlertController` have in common:
//! a card with a title, a message and buttons, in a window of its own above
//! those of the app.
//!
//! Showing one returns immediately and the app keeps running, as on iOS. Apps
//! rely on that: they draw behind the alert, or show one without any buttons
//! while they load something and dismiss it themselves.
//!
//! Resources:
//! - Apple's [UIAlertView](https://developer.apple.com/documentation/uikit/uialertview)
//!   and [UIActionSheet](https://developer.apple.com/documentation/uikit/uiactionsheet)

use super::ui_control::{
    UIControlEventTouchUpInside, UIControlStateDisabled, UIControlStateHighlighted,
    UIControlStateNormal,
};
use super::UIViewHostObject;
use crate::frameworks::core_graphics::{CGFloat, CGPoint, CGRect, CGSize};
use crate::frameworks::foundation::{ns_string, NSInteger, NSUInteger};
use crate::frameworks::uikit::legacy::{self, Surface};
use crate::frameworks::uikit::ui_font::UITextAlignmentCenter;
use crate::frameworks::uikit::ui_orientation;
use crate::objc::{id, msg, msg_class, nil, release, Class};
use crate::window::DeviceOrientation;
use crate::Environment;

/// `UIWindowLevelAlert`
const WINDOW_LEVEL: f32 = 2000.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::frameworks::uikit) enum Kind {
    Alert,
    Sheet,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::frameworks::uikit) enum ButtonStyle {
    Normal,
    Cancel,
    Destructive,
}

pub(in crate::frameworks::uikit) struct Button {
    pub title: String,
    pub style: ButtonStyle,
    pub enabled: bool,
}

pub(in crate::frameworks::uikit) struct Contents {
    pub kind: Kind,
    pub title: String,
    pub message: String,
    /// Text fields to put below the message.
    pub fields: Vec<id>,
    /// Their tags are their indices.
    pub buttons: Vec<Button>,
    /// Receives `action` with the button that was tapped.
    pub target: id,
    pub action: &'static str,
}

struct Panel {
    window: id,
    container: id,
    card: id,
    kind: Kind,
}

#[derive(Default)]
pub struct State {
    /// The panels on screen, the topmost last. The windows are retained.
    panels: Vec<Panel>,
}

/// Whether this window belongs to an alert instead of to the app. UIKit hides
/// those from apps, and they don't take part in choosing the orientation.
pub(crate) fn is_alert_window(env: &Environment, window: id) -> bool {
    let panels = &env.framework_state.uikit.ui_alert_panel.panels;
    panels.iter().any(|panel| panel.window == window)
}

/// Rows from top to bottom, with one or two button indices each.
fn button_rows(styles: &[ButtonStyle], kind: Kind, side_by_side: bool) -> Vec<Vec<usize>> {
    if side_by_side {
        return vec![(0..styles.len()).collect()];
    }
    // Stacked buttons end with the cancel button, whatever its index is.
    let mut order: Vec<usize> = (0..styles.len()).collect();
    order.sort_by_key(|&index| match (styles[index], kind) {
        (ButtonStyle::Cancel, _) => 2,
        (ButtonStyle::Destructive, Kind::Sheet) => 0,
        _ => 1,
    });
    order.into_iter().map(|index| vec![index]).collect()
}

/// The height of a button and of a row, so that all rows fit.
fn row_metrics(kind: Kind, classic: bool, rows: usize, available: CGFloat) -> (CGFloat, CGFloat) {
    let (height, row) = match (kind, classic) {
        (Kind::Alert, true) => (43.0, 51.0),
        (Kind::Sheet, true) => (46.0, 53.0),
        (_, false) => (44.0, 44.5),
    };
    let fitting = (available / rows.max(1) as CGFloat).max(24.0);
    if fitting >= row {
        (height, row)
    } else {
        (height * fitting / row, fitting)
    }
}

/// The space the app's interface has, and how it is placed in the window. The
/// screen's coordinates stay in portrait when the interface is in landscape.
fn interface_geometry(
    env: &mut Environment,
) -> (
    CGRect,
    CGPoint,
    crate::frameworks::core_graphics::cg_affine_transform::CGAffineTransform,
) {
    let screen: id = msg_class![env; UIScreen mainScreen];
    let bounds: CGRect = msg![env; screen bounds];
    let pose = env
        .window
        .as_ref()
        .map_or(DeviceOrientation::Portrait, |window| window.current_rotation());
    let upright = env.options.interface_oriented_screen
        || (pose.is_landscape() && bounds.size.width > bounds.size.height);
    let pose = if upright { DeviceOrientation::Portrait } else { pose };
    ui_orientation::oriented_view_geometry(bounds, pose)
}

fn label(env: &mut Environment, text: &str, font: id, color: id, width: CGFloat) -> (id, CGFloat) {
    let label: id = msg_class![env; UILabel new];
    let string = ns_string::from_rust_string(env, text.to_owned());
    let clear: id = msg_class![env; UIColor clearColor];
    () = msg![env; label setText:string];
    release(env, string);
    () = msg![env; label setFont:font];
    () = msg![env; label setTextColor:color];
    () = msg![env; label setBackgroundColor:clear];
    () = msg![env; label setTextAlignment:UITextAlignmentCenter];
    () = msg![env; label setNumberOfLines:(0 as NSInteger)];
    let fitted: CGSize = msg![env; label sizeThatFits:(CGSize { width, height: 10000.0 })];
    // Apps reserve space for their own views with empty lines.
    let line: CGFloat = msg![env; font lineHeight];
    let lines = text.split('\n').count() as CGFloat;
    (label, fitted.height.max(line * lines).ceil())
}

/// Put the contents on the card, behind the views the app may have added, and
/// give the card its size. Returns the views that were added.
pub(in crate::frameworks::uikit) fn lay_out(
    env: &mut Environment,
    card: id,
    contents: &Contents,
) -> Vec<id> {
    let classic = legacy::enabled(env);
    let (interface, _, _) = interface_geometry(env);
    let interface = interface.size;
    let sheet = contents.kind == Kind::Sheet;
    let (width, margin) = match (contents.kind, classic) {
        (Kind::Alert, true) => (284.0, 11.0),
        (Kind::Alert, false) => (270.0, 0.0),
        // An iPad shows a sheet in a popover.
        (Kind::Sheet, _) => {
            let width = if interface.width > 600.0 { 320.0 } else { interface.width };
            (width, if classic { 20.0 } else { 8.0 })
        }
    };
    let text_width: CGFloat = width - 24.0;
    let color = |env: &mut Environment, rgb: u32| -> id {
        let part = |shift: u32| ((rgb >> shift) & 255) as CGFloat / 255.0;
        let (r, g, b) = (part(16), part(8), part(0));
        msg_class![env; UIColor colorWithRed:r green:g blue:b alpha:(1.0 as CGFloat)]
    };
    let ink = color(env, match (sheet, classic) {
        (_, true) => 0xffffff,
        (true, false) => 0x8f8f8f,
        (false, false) => 0x000000,
    });
    let mut views = Vec::new();

    let rows = {
        let styles: Vec<_> = contents.buttons.iter().map(|button| button.style).collect();
        let font: id = msg_class![env; UIFont boldSystemFontOfSize:(18.0 as CGFloat)];
        let fits = |env: &mut Environment, title: &str| {
            let title = ns_string::from_rust_string(env, title.to_owned());
            let size: CGSize = msg![env; title sizeWithFont:font];
            release(env, title);
            size.width <= 115.0
        };
        let side_by_side = !sheet
            && styles.len() == 2
            && contents.buttons.iter().all(|button| fits(env, &button.title));
        button_rows(&styles, contents.kind, side_by_side)
    };

    // Text, from the top.
    let mut y: CGFloat = if sheet { 10.0 } else { 15.0 };
    let (title_size, message_size): (CGFloat, CGFloat) = match (sheet, classic) {
        (true, _) => (13.0, 13.0),
        (false, true) => (18.0, 16.0),
        (false, false) => (17.0, 14.0),
    };
    let title_font: id = if sheet {
        msg_class![env; UIFont systemFontOfSize:title_size]
    } else {
        msg_class![env; UIFont boldSystemFontOfSize:title_size]
    };
    let message_font: id = msg_class![env; UIFont systemFontOfSize:message_size];
    let buttons_height = rows.len() as CGFloat * 28.0;
    let fields_height = contents.fields.len() as CGFloat * 36.0;
    for (text, font) in [(&contents.title, title_font), (&contents.message, message_font)] {
        if text.is_empty() {
            continue;
        }
        let (label, height) = label(env, text, font, ink, text_width);
        if classic {
            legacy::shadow(env, label, false);
        }
        let room = interface.height - y - buttons_height - fields_height - 30.0;
        let frame = |height| CGRect {
            origin: CGPoint { x: 12.0, y },
            size: CGSize { width: text_width, height },
        };
        if height <= room.max(40.0) {
            () = msg![env; label setFrame:(frame(height))];
            views.push(label);
            y += height + 6.0;
        } else {
            // Too long for the screen: the user can scroll it.
            let room = room.max(40.0);
            let scroll: id = msg_class![env; UIScrollView alloc];
            let scroll: id = msg![env; scroll initWithFrame:(frame(room))];
            let size = CGSize { width: text_width, height };
            let origin = CGPoint { x: 0.0, y: 0.0 };
            () = msg![env; label setFrame:(CGRect { origin, size })];
            () = msg![env; scroll setContentSize:size];
            () = msg![env; scroll addSubview:label];
            release(env, label);
            views.push(scroll);
            y += room + 6.0;
        }
    }
    y += 4.0;

    for &field in &contents.fields {
        let frame = CGRect {
            origin: CGPoint { x: 12.0, y },
            size: CGSize { width: text_width, height: 30.0 },
        };
        () = msg![env; field setFrame:frame];
        () = msg![env; field layoutSubviews];
        crate::objc::retain(env, field);
        views.push(field);
        y += 36.0;
    }

    let action = env
        .objc
        .register_host_selector(contents.action.to_string(), &mut env.mem);
    let (height, row_height) =
        row_metrics(contents.kind, classic, rows.len(), interface.height - y - 14.0);
    if classic && !rows.is_empty() {
        y += 4.0;
    }
    let gap = if classic { 8.0 } else { 0.5 };
    let line = color(env, 0xc4c4c8);
    for row in &rows {
        let columns = row.len() as CGFloat;
        let button_width = (width - 2.0 * margin - gap * (columns - 1.0)) / columns;
        for (column, &index) in row.iter().enumerate() {
            let button = &contents.buttons[index];
            let size = CGSize { width: button_width.floor(), height: height.floor() };
            let x = margin + column as CGFloat * (button_width + gap);
            let frame = CGRect { origin: CGPoint { x: x.ceil(), y: y.ceil() }, size };
            let view: id = msg_class![env; UIButton alloc];
            let view: id = msg![env; view initWithFrame:frame];
            let title = ns_string::from_rust_string(env, button.title.clone());
            () = msg![env; view setTitle:title forState:UIControlStateNormal];
            release(env, title);
            let bold = classic || button.style == ButtonStyle::Cancel;
            let font_size: CGFloat = (if classic { 18.0f32 } else { 17.0 }).min(height * 0.5);
            let font: id = if bold {
                msg_class![env; UIFont boldSystemFontOfSize:font_size]
            } else {
                msg_class![env; UIFont systemFontOfSize:font_size]
            };
            () = msg![env; view setFont:font];
            let title_label: id = msg![env; view titleLabel];
            () = msg![env; title_label setAdjustsFontSizeToFitWidth:true];
            let light = sheet && button.style == ButtonStyle::Normal;
            let title_color = color(env, match (classic, button.style) {
                (true, _) if light => 0x101010,
                (true, _) => 0xffffff,
                (false, ButtonStyle::Destructive) => 0xff3b30,
                (false, _) => 0x007aff,
            });
            let gray = color(env, 0x9a9a9a);
            () = msg![env; view setTitleColor:title_color forState:UIControlStateNormal];
            () = msg![env; view setTitleColor:gray forState:UIControlStateDisabled];
            for (state, pressed) in [
                (UIControlStateNormal, false),
                (UIControlStateHighlighted, true),
            ] {
                let surface = if classic {
                    let cancel = button.style == ButtonStyle::Cancel;
                    let red = button.style == ButtonStyle::Destructive;
                    Surface::AlertButton { sheet, cancel, red, pressed }
                } else {
                    Surface::Flat { pressed }
                };
                let image = legacy::image(env, size, surface);
                () = msg![env; view setBackgroundImage:image forState:state];
            }
            if classic && light {
                let white: id = msg_class![env; UIColor whiteColor];
                () = msg![env; view setTitleColor:white forState:UIControlStateHighlighted];
            } else if classic {
                legacy::shadow(env, title_label, false);
            }
            () = msg![env; view setTag:(index as NSInteger)];
            () = msg![env; view setEnabled:(button.enabled)];
            let target = contents.target;
            () = msg![env; view addTarget:target
                                   action:action
                         forControlEvents:UIControlEventTouchUpInside];
            views.push(view);

            if !classic {
                // Hairlines above each button and between two of them.
                let above = CGRect {
                    origin: CGPoint { x: frame.origin.x, y: frame.origin.y - 1.0 },
                    size: CGSize { width: button_width, height: 1.0 },
                };
                let beside = CGRect {
                    origin: CGPoint { x: frame.origin.x - 1.0, y: frame.origin.y },
                    size: CGSize { width: 1.0, height },
                };
                for frame in [Some(above), (column > 0).then_some(beside)].into_iter().flatten() {
                    let view: id = msg_class![env; UIView alloc];
                    let view: id = msg![env; view initWithFrame:frame];
                    () = msg![env; view setBackgroundColor:line];
                    views.push(view);
                }
            }
        }
        y += row_height;
    }
    y += match (rows.is_empty(), classic) {
        (true, _) => 10.0,
        (false, true) => 7.0,
        (false, false) => 0.0,
    };

    let bounds = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize { width, height: y.ceil() },
    };
    () = msg![env; card setBounds:bounds];
    if classic {
        let background = Surface::AlertCard { sheet: sheet && width == interface.width };
        legacy::paint(env, card, background);
    } else {
        let white: id = msg_class![env; UIColor colorWithWhite:(0.97 as CGFloat)
                                                         alpha:(1.0 as CGFloat)];
        () = msg![env; card setBackgroundColor:white];
        let layer: id = msg![env; card layer];
        let radius: CGFloat = if sheet { 0.0 } else { 7.0 };
        () = msg![env; layer setCornerRadius:radius];
    }
    for (index, &view) in views.iter().enumerate() {
        () = msg![env; card insertSubview:view atIndex:(index as NSInteger)];
        // The card retains it.
        release(env, view);
    }
    views
}

/// Whether the user can type into a view.
fn accepts_text(env: &mut Environment, view: id) -> bool {
    let class: Class = msg![env; view class];
    ["UITextField", "UITextView"].into_iter().any(|name| {
        let known = env.objc.get_known_class(name, &mut env.mem);
        env.objc.class_is_subclass_of(class, known)
    })
}

/// The first view on a card that the user can type into, or nil.
pub(super) fn first_text_input(env: &mut Environment, card: id) -> id {
    let subviews = env.objc.borrow::<UIViewHostObject>(card).subviews.clone();
    subviews
        .into_iter()
        .find(|&view| accepts_text(env, view))
        .unwrap_or(nil)
}

/// Fit the panel to the current orientation of the interface.
fn place(env: &mut Environment, index: usize) {
    let &Panel { window, container, card, kind } =
        &env.framework_state.uikit.ui_alert_panel.panels[index];
    let (bounds, center, transform) = interface_geometry(env);
    let screen: id = msg_class![env; UIScreen mainScreen];
    let screen_bounds: CGRect = msg![env; screen bounds];
    () = msg![env; window setFrame:screen_bounds];
    () = msg![env; container setTransform:transform];
    () = msg![env; container setBounds:bounds];
    () = msg![env; container setCenter:center];

    let card_bounds: CGRect = msg![env; card bounds];
    let size = bounds.size;
    let mut visible = size.height;
    if kind == Kind::Alert && first_text_input(env, card) != nil {
        // Leave space for the keyboard.
        visible -= match (size.width > size.height, size.width.min(size.height) > 600.0) {
            (false, false) => 216.0,
            (true, false) => 162.0,
            (false, true) => 264.0,
            (true, true) => 352.0,
        };
    }
    let bottom = kind == Kind::Sheet && card_bounds.size.width == size.width;
    let y = if bottom {
        size.height - card_bounds.size.height
    } else {
        ((visible - card_bounds.size.height) / 2.0).max(0.0).round()
    };
    let card_center = CGPoint {
        x: (size.width / 2.0).round(),
        y: y + card_bounds.size.height / 2.0,
    };
    () = msg![env; card setCenter:card_center];

    // Apps written for iPhone OS 3 move an alert with a text field out of the
    // keyboard's way with a transform. Together with the space left above, that
    // would push it off the screen.
    let frame: CGRect = msg![env; card frame];
    if frame.origin.y < 0.0 {
        let card_center = CGPoint {
            y: card_center.y - frame.origin.y,
            ..card_center
        };
        () = msg![env; card setCenter:card_center];
    }
}

/// The app changed something about the card. Does nothing if it is not on
/// screen.
pub(super) fn card_moved(env: &mut Environment, card: id) {
    let panels = &env.framework_state.uikit.ui_alert_panel.panels;
    if let Some(index) = panels.iter().position(|panel| panel.card == card) {
        place(env, index);
    }
}

/// The interface was rotated.
pub(in crate::frameworks::uikit) fn orientation_changed(env: &mut Environment) {
    for index in 0..env.framework_state.uikit.ui_alert_panel.panels.len() {
        place(env, index);
    }
}

/// Show a card in a window of its own. The window retains it.
pub(in crate::frameworks::uikit) fn open(env: &mut Environment, card: id, kind: Kind) {
    let empty = CGRect::default();
    let window: id = msg_class![env; UIWindow alloc];
    let container: id = msg_class![env; UIView alloc];
    let container: id = msg![env; container initWithFrame:empty];
    let window: id = msg![env; window initWithFrame:empty];
    env.framework_state.uikit.ui_alert_panel.panels.push(Panel {
        window,
        container,
        card,
        kind,
    });
    () = msg![env; window setWindowLevel:WINDOW_LEVEL];
    let dim: id = msg_class![env; UIColor colorWithWhite:(0.0 as CGFloat)
                                                   alpha:(0.4 as CGFloat)];
    () = msg![env; window setBackgroundColor:dim];
    () = msg![env; container addSubview:card];
    let index = env.framework_state.uikit.ui_alert_panel.panels.len() - 1;
    place(env, index);
    () = msg![env; window addSubview:container];
    release(env, container);
    () = msg![env; window setHidden:false];
}

/// Remove the card's window. Does nothing if the card is not on screen.
pub(in crate::frameworks::uikit) fn close(env: &mut Environment, card: id) {
    let panels = &mut env.framework_state.uikit.ui_alert_panel.panels;
    let Some(index) = panels.iter().position(|panel| panel.card == card) else {
        return;
    };
    let window = panels[index].window;
    let first_responder = env.framework_state.uikit.ui_responder.first_responder;
    if first_responder != nil && contains(env, card, first_responder) {
        let _: bool = msg![env; first_responder resignFirstResponder];
    }
    () = msg![env; window setHidden:true];
    () = msg![env; card removeFromSuperview];
    // Only now, so that it was never one of the app's windows.
    env.framework_state
        .uikit
        .ui_alert_panel
        .panels
        .retain(|panel| panel.window != window);
    release(env, window);
}

/// Whether `view` is a view inside `card`.
pub(super) fn contains(env: &mut Environment, card: id, view: id) -> bool {
    let class: Class = msg![env; view class];
    let view_class = env.objc.get_known_class("UIView", &mut env.mem);
    env.objc.class_is_subclass_of(class, view_class) && msg![env; view isDescendantOfView:card]
}

/// The titles in an array of `NSString`s.
pub(in crate::frameworks::uikit) fn titles(env: &mut Environment, array: id) -> Vec<String> {
    let count: NSUInteger = msg![env; array count];
    (0..count)
        .map(|index| {
            let title: id = msg![env; array objectAtIndex:index];
            text(env, title)
        })
        .collect()
}

pub(in crate::frameworks::uikit) fn text(env: &mut Environment, string: id) -> String {
    if string == nil {
        String::new()
    } else {
        ns_string::to_rust_string(env, string).into_owned()
    }
}

/// Tell a delegate which button was used, if it wants to know.
pub(in crate::frameworks::uikit) fn notify(
    env: &mut Environment,
    delegate: id,
    selector: &str,
    sender: id,
    index: NSInteger,
) {
    // It isn't retained, so it can be gone already.
    if delegate == nil || env.mem.read(delegate.cast::<u32>()) == 0 {
        return;
    }
    let selector = env
        .objc
        .register_host_selector(selector.to_string(), &mut env.mem);
    if msg![env; delegate respondsToSelector:selector] {
        () = crate::objc::msg_send(env, (delegate, selector, sender, index));
    }
}

/// The same for the methods without an index.
pub(in crate::frameworks::uikit) fn notify_shown(
    env: &mut Environment,
    delegate: id,
    selector: &str,
    sender: id,
) {
    // The extra argument is not looked at.
    notify(env, delegate, selector, sender, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacked_buttons_end_with_the_cancel_button() {
        use ButtonStyle::*;
        let rows = |styles: &[_], kind| button_rows(styles, kind, false).concat();
        assert_eq!(rows(&[Cancel, Normal, Normal], Kind::Alert), [1, 2, 0]);
        assert_eq!(rows(&[Normal, Destructive, Cancel], Kind::Sheet), [1, 0, 2]);
        assert_eq!(button_rows(&[Cancel, Normal], Kind::Alert, true), [[0, 1]]);
    }

    #[test]
    fn rows_shrink_to_fit_a_small_screen() {
        assert_eq!(row_metrics(Kind::Alert, true, 3, 400.0), (43.0, 51.0));
        let (height, row) = row_metrics(Kind::Alert, true, 5, 200.0);
        assert_eq!(row, 40.0);
        assert!(height < row);
    }
}
