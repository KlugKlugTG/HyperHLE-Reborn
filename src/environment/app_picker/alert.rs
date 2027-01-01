/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Alerts with a message and one or two buttons.

use super::home_screen::FolderContext;
use super::*;

/// Show an alert until one of its buttons is tapped, and return which one.
pub(super) fn run_alert(
    env: &mut Environment,
    context: &FolderContext,
    title: &str,
    message: &str,
    buttons: &[&str],
) -> usize {
    let size = context.screen_size;
    let screen = rect(0.0, 0.0, size.width, size.height);
    let dim_color = ui_color(env, 0.0, 0.0, 0.0, 0.4);
    let root = new_view(env, screen, dim_color);
    () = msg![env; (context.main_view) addSubview:root];

    let (width, height) = (DELETE_DIALOG_WIDTH, DELETE_DIALOG_HEIGHT);
    let origin = ((size.width - width) / 2.0, (size.height - height) / 2.0);
    let panel = classic::alert_panel(env, rect(origin.0, origin.1, width, height));
    () = msg![env; root addSubview:panel];
    let white: id = msg_class![env; UIColor whiteColor];
    for (text, y, height, font_size, lines) in
        [(title, 14.0, 24.0, 17.0, 1), (message, 40.0, 70.0, 14.0, 4)]
    {
        let frame = rect(12.0, y, width - 24.0, height);
        let label = new_label(env, frame, text, font_size, lines == 1, white);
        classic::etch(env, label, false);
        () = msg![env; label setTextAlignment:UITextAlignmentCenter];
        () = msg![env; label setNumberOfLines:(lines as NSInteger)];
        () = msg![env; panel addSubview:label];
    }

    let step = (width - 8.0) / buttons.len() as CGFloat;
    let y = height - DELETE_DIALOG_BUTTON_HEIGHT - 6.0;
    for (i, title) in buttons.iter().enumerate() {
        let frame = rect(
            7.0 + i as CGFloat * step,
            y,
            step - 6.0,
            DELETE_DIALOG_BUTTON_HEIGHT,
        );
        let last = i + 1 == buttons.len();
        let finish = if last {
            classic::Finish::Selected
        } else {
            classic::Finish::BarButton
        };
        let delegate = context.delegate;
        let button = make_alert_button(env, delegate, frame, title, finish, last, "alertButton:");
        () = msg![env; button setTag:(i as NSInteger)];
        () = msg![env; panel addSubview:button];
    }

    env.objc
        .borrow_mut::<AppPickerDelegateHostObject>(context.delegate)
        .alert_button = None;
    let button = loop {
        run_run_loop_single_iteration(env, context.run_loop);
        let host = env
            .objc
            .borrow_mut::<AppPickerDelegateHostObject>(context.delegate);
        if let Some(button) = host.alert_button.take() {
            break button;
        }
    };
    () = msg![env; root removeFromSuperview];
    home_screen::forget_touches(env, context.delegate);
    button
}
