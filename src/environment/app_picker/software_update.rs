/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! iOS 6-style "Software Update" screen inside Settings (Android).
//! Checks the `trunk` branch of `KlugKlugTG/HyperHLE-Reborn` for a newer commit,
//! displays the update card with release notes and a glossy progress bar,
//! downloads the trunk APK (or extracts it from the Android release archive),
//! and launches the Android package installer.

use super::classic;
use super::localization::{Language, Text};
use super::{
    animate_for, make_settings_app_icon, new_label, new_view, rect, set_picker_button_title, set_view_x,
    AppPickerDelegateHostObject, SETTINGS_GROUP_INSET, SETTINGS_NAV_BAR_HEIGHT,
};
use crate::frameworks::core_graphics::{CGFloat, CGRect, CGSize};
use crate::frameworks::foundation::ns_run_loop::run_run_loop_single_iteration;
use crate::frameworks::foundation::ns_string;
use crate::frameworks::uikit::ui_font::{UITextAlignmentCenter, UITextAlignmentLeft};
use crate::frameworks::uikit::ui_view::ui_control::ui_button::UIButtonTypeCustom;
use crate::frameworks::uikit::ui_view::ui_control::{
    UIControlEventTouchUpInside, UIControlStateNormal,
};
use crate::objc::{id, msg, msg_class, nil, release};
use crate::paths;
use crate::Environment;
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_GITHUB_REPO: &str = "KlugKlugTG/HyperHLE-Reborn";
const MAX_JSON_RESPONSE_SIZE: usize = 4 * 1024 * 1024;
const PROGRESS_BAR_HEIGHT: CGFloat = 9.0;
const CARD_SIDE_PADDING: CGFloat = 12.0;
const ICON_BADGE_SIZE: CGFloat = 60.0;
const HEADER_TEXT_X: CGFloat = 84.0;
const LEARN_MORE_ROW_HEIGHT: CGFloat = 42.0;
const ACTION_BUTTON_HEIGHT: CGFloat = 44.0;
const SLIDE_DURATION: Duration = Duration::from_millis(260);

#[derive(Clone, Debug)]
struct UpdateInfo {
    title: String,
    subtitle: String,
    size_bytes: Option<u64>,
    notes: String,
    download_url: String,
    asset_name: String,
    learn_more_url: String,
}

enum CheckOutcome {
    UpToDate { current_build: String },
    Available(UpdateInfo),
}

enum WorkerMessage {
    Checked(Result<CheckOutcome, String>),
    DownloadProgress {
        downloaded: u64,
        total: Option<u64>,
    },
    DownloadFinished(Result<PathBuf, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScreenPhase {
    Checking,
    UpToDate,
    ReadyToDownload,
    Downloading,
    ReadyToInstall,
    Error,
}

/// Runs the iOS 6-style "Software Update" sub-screen on top of Settings.
pub(super) fn run_software_update(
    env: &mut Environment,
    run_loop: id,
    delegate: id,
    super_view: id,
    app_frame: CGRect,
    language: Language,
) {
    let width = app_frame.size.width;
    let height = app_frame.size.height;
    let status_offset = app_frame.origin.y;
    let full_height = height + status_offset;
    let full_frame = rect(width, -status_offset, width, full_height);

    let grouped_bg = classic::rgb(env, [211, 215, 224]);
    let root_view = new_view(env, full_frame, grouped_bg);
    () = msg![env; super_view addSubview:root_view];
    classic::stripes(env, root_view, full_frame.size);

    let clear: id = msg_class![env; UIColor clearColor];
    let black: id = msg_class![env; UIColor blackColor];
    let white: id = msg_class![env; UIColor whiteColor];
    let header_color = classic::rgb(env, classic::HEADER);
    let value_color = classic::rgb(env, classic::VALUE);
    let grey_sub = classic::rgb(env, [112, 116, 124]);
    let disabled_grey = classic::rgb(env, [142, 145, 152]);
    let cell_fill = classic::rgb(env, classic::CELL);
    let outline_color = classic::rgb(env, classic::RULE);

    // Navigation bar with a pointed Back button and the Software Update title.
    let status_color = classic::rgb(env, [70, 97, 131]);
    let nav_bar = new_view(
        env,
        rect(0.0, 0.0, width, status_offset + SETTINGS_NAV_BAR_HEIGHT),
        status_color,
    );
    classic::bar(
        env,
        nav_bar,
        rect(0.0, status_offset, width, SETTINGS_NAV_BAR_HEIGHT),
        classic::Finish::Navigation,
    );
    () = msg![env; root_view addSubview:nav_bar];

    let back_btn: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; back_btn setFrame:(rect(6.0, status_offset + 7.0, 68.0, 30.0))];
    set_picker_button_title(env, back_btn, &format!("  {}", language.text(Text::General)));
    () = msg![env; back_btn layoutSubviews];
    () = msg![env; back_btn setTitleColor:white forState:UIControlStateNormal];
    let back_label: id = msg![env; back_btn titleLabel];
    let back_font: id = msg_class![env; UIFont boldSystemFontOfSize:(12.0 as CGFloat)];
    classic::back_button(env, back_btn, classic::Finish::BarButton, 5.0);
    classic::etch(env, back_label, false);
    () = msg![env; back_label setFont:back_font];
    let back_sel = env.objc.lookup_selector_or_register("softwareUpdateBack", &mut env.mem);
    () = msg![env; back_btn addTarget:delegate
                               action:back_sel
                     forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; root_view addSubview:back_btn];

    let nav_title = new_label(
        env,
        rect(78.0, status_offset, width - 96.0, SETTINGS_NAV_BAR_HEIGHT),
        language.text(Text::SoftwareUpdate),
        19.5,
        true,
        white,
    );
    () = msg![env; nav_title setTextAlignment:UITextAlignmentCenter];
    classic::etch(env, nav_title, false);
    () = msg![env; root_view addSubview:nav_title];

    // Centered status label used while checking, up to date, or on error.
    let center_status_label = new_label(
        env,
        rect(
            20.0,
            status_offset + SETTINGS_NAV_BAR_HEIGHT + (height - SETTINGS_NAV_BAR_HEIGHT) * 0.36,
            width - 40.0,
            72.0,
        ),
        language.text(Text::CheckingForUpdate),
        16.0,
        true,
        header_color,
    );
    () = msg![env; center_status_label setTextAlignment:UITextAlignmentCenter];
    () = msg![env; center_status_label setNumberOfLines:3];
    classic::etch(env, center_status_label, true);
    () = msg![env; root_view addSubview:center_status_label];

    // Scrollable container for the iOS 6 update card + action button.
    let scroll: id = msg_class![env; UIScrollView alloc];
    let scroll: id = msg![env; scroll initWithFrame:(rect(
        0.0,
        status_offset + SETTINGS_NAV_BAR_HEIGHT,
        width,
        height - SETTINGS_NAV_BAR_HEIGHT,
    ))];
    () = msg![env; scroll setBackgroundColor:clear];
    () = msg![env; scroll setClipsToBounds:true];
    () = msg![env; scroll setHidden:true];
    () = msg![env; root_view addSubview:scroll];

    // Keep the navigation bar on top of scrolled content.
    () = msg![env; root_view bringSubviewToFront:nav_bar];
    () = msg![env; root_view bringSubviewToFront:back_btn];
    () = msg![env; root_view bringSubviewToFront:nav_title];

    let card_width = width - 2.0 * SETTINGS_GROUP_INSET;
    let card_y: CGFloat = 14.0;
    let notes_height: CGFloat = 132.0;
    let divider_y = 82.0 + notes_height + 10.0;
    let card_height = divider_y + 1.0 + LEARN_MORE_ROW_HEIGHT;

    let card_outline = new_view(
        env,
        rect(
            SETTINGS_GROUP_INSET - 1.0,
            card_y - 1.0,
            card_width + 2.0,
            card_height + 2.0,
        ),
        outline_color,
    );
    let card_outline_layer: id = msg![env; card_outline layer];
    () = msg![env; card_outline_layer setCornerRadius:(11.0 as CGFloat)];
    () = msg![env; scroll addSubview:card_outline];

    let card = new_view(
        env,
        rect(SETTINGS_GROUP_INSET, card_y, card_width, card_height),
        cell_fill,
    );
    let card_layer: id = msg![env; card layer];
    () = msg![env; card_layer setCornerRadius:(10.0 as CGFloat)];
    () = msg![env; scroll addSubview:card];

    // Framed Settings gear icon in the top-left of the card (matching iOS 6 Software Update).
    let badge_border_color = classic::rgb(env, [186, 190, 197]);
    let badge_border = new_view(
        env,
        rect(
            CARD_SIDE_PADDING - 1.0,
            CARD_SIDE_PADDING - 1.0,
            ICON_BADGE_SIZE + 2.0,
            ICON_BADGE_SIZE + 2.0,
        ),
        badge_border_color,
    );
    let badge_border_layer: id = msg![env; badge_border layer];
    () = msg![env; badge_border_layer setCornerRadius:(12.0 as CGFloat)];
    () = msg![env; card addSubview:badge_border];

    let badge_bg_color = classic::rgb(env, [252, 252, 252]);
    let badge_bg = new_view(
        env,
        rect(
            CARD_SIDE_PADDING,
            CARD_SIDE_PADDING,
            ICON_BADGE_SIZE,
            ICON_BADGE_SIZE,
        ),
        badge_bg_color,
    );
    let badge_bg_layer: id = msg![env; badge_bg layer];
    () = msg![env; badge_bg_layer setCornerRadius:(11.0 as CGFloat)];
    () = msg![env; card addSubview:badge_bg];

    let gear_icon = make_settings_app_icon(env);
    classic::picture(
        env,
        badge_bg,
        rect(3.0, 3.0, ICON_BADGE_SIZE - 6.0, ICON_BADGE_SIZE - 6.0),
        gear_icon,
    );

    let header_width = (card_width - HEADER_TEXT_X - CARD_SIDE_PADDING).max(60.0);
    let title_label = new_label(
        env,
        rect(HEADER_TEXT_X, 13.0, header_width, 21.0),
        "HyperHLE",
        17.5,
        true,
        black,
    );
    () = msg![env; title_label setTextAlignment:UITextAlignmentLeft];
    () = msg![env; card addSubview:title_label];

    let subtitle_label = new_label(
        env,
        rect(HEADER_TEXT_X, 34.0, header_width, 17.0),
        "KlugKlugTG",
        13.5,
        false,
        grey_sub,
    );
    () = msg![env; subtitle_label setTextAlignment:UITextAlignmentLeft];
    () = msg![env; card addSubview:subtitle_label];

    let size_label = new_label(
        env,
        rect(HEADER_TEXT_X, 52.0, header_width, 17.0),
        "",
        13.5,
        false,
        grey_sub,
    );
    () = msg![env; size_label setTextAlignment:UITextAlignmentLeft];
    () = msg![env; card addSubview:size_label];

    // Glossy iOS 6 progress bar + status line (hidden until downloading starts).
    let bar_track_image = classic::plate(
        env,
        CGSize {
            width: header_width,
            height: PROGRESS_BAR_HEIGHT,
        },
        PROGRESS_BAR_HEIGHT * 0.5,
        classic::Finish::Track,
    );
    let progress_track_view = classic::picture(
        env,
        card,
        rect(HEADER_TEXT_X, 50.0, header_width, PROGRESS_BAR_HEIGHT),
        bar_track_image,
    );
    () = msg![env; progress_track_view setHidden:true];

    let bar_fill_image = classic::plate(
        env,
        CGSize {
            width: header_width,
            height: PROGRESS_BAR_HEIGHT,
        },
        PROGRESS_BAR_HEIGHT * 0.5,
        classic::Finish::BlueTrack,
    );
    let progress_fill_view = classic::picture(
        env,
        card,
        rect(HEADER_TEXT_X, 50.0, PROGRESS_BAR_HEIGHT, PROGRESS_BAR_HEIGHT),
        bar_fill_image,
    );
    () = msg![env; progress_fill_view setHidden:true];

    let progress_status_label = new_label(
        env,
        rect(HEADER_TEXT_X, 61.0, header_width, 16.0),
        language.text(Text::EstimatingDownload),
        12.0,
        false,
        grey_sub,
    );
    () = msg![env; progress_status_label setTextAlignment:UITextAlignmentLeft];
    () = msg![env; progress_status_label setHidden:true];
    () = msg![env; card addSubview:progress_status_label];

    // Multi-line release notes / trunk commit changelog inside the card.
    let notes_label = new_label(
        env,
        rect(
            CARD_SIDE_PADDING,
            82.0,
            card_width - 2.0 * CARD_SIDE_PADDING,
            notes_height,
        ),
        "",
        13.0,
        false,
        black,
    );
    () = msg![env; notes_label setTextAlignment:UITextAlignmentLeft];
    () = msg![env; notes_label setNumberOfLines:9];
    () = msg![env; card addSubview:notes_label];

    // Divider + "Learn More >" row at the bottom of the card.
    let divider_color = classic::rgb(env, [196, 199, 205]);
    let divider = new_view(
        env,
        rect(0.0, divider_y, card_width, 1.0),
        divider_color,
    );
    () = msg![env; card addSubview:divider];

    let learn_more_label = new_label(
        env,
        rect(
            CARD_SIDE_PADDING,
            divider_y + 1.0,
            card_width - 44.0,
            LEARN_MORE_ROW_HEIGHT,
        ),
        language.text(Text::LearnMore),
        16.0,
        true,
        black,
    );
    () = msg![env; learn_more_label setTextAlignment:UITextAlignmentLeft];
    () = msg![env; card addSubview:learn_more_label];

    let learn_more_chevron = new_label(
        env,
        rect(
            card_width - 28.0,
            divider_y + 1.0,
            16.0,
            LEARN_MORE_ROW_HEIGHT,
        ),
        "›",
        22.0,
        true,
        grey_sub,
    );
    () = msg![env; learn_more_chevron setTextAlignment:UITextAlignmentCenter];
    () = msg![env; card addSubview:learn_more_chevron];

    let learn_more_btn: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; learn_more_btn setFrame:(rect(0.0, divider_y + 1.0, card_width, LEARN_MORE_ROW_HEIGHT))];
    let learn_more_sel = env
        .objc
        .lookup_selector_or_register("softwareUpdateLearnMore", &mut env.mem);
    () = msg![env; learn_more_btn addTarget:delegate
                                     action:learn_more_sel
                           forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; card addSubview:learn_more_btn];

    // Note below the card ("This update requires a network connection to download.").
    let note_y = card_y + card_height + 12.0;
    let note_label = new_label(
        env,
        rect(22.0, note_y, width - 44.0, 36.0),
        language.text(Text::UpdateNote),
        13.5,
        false,
        header_color,
    );
    () = msg![env; note_label setTextAlignment:UITextAlignmentCenter];
    () = msg![env; note_label setNumberOfLines:2];
    classic::etch(env, note_label, true);
    () = msg![env; scroll addSubview:note_label];

    // Grouped action button for downloading and installing an update.
    let action_y = note_y + 44.0;
    let action_outline = new_view(
        env,
        rect(
            SETTINGS_GROUP_INSET - 1.0,
            action_y - 1.0,
            card_width + 2.0,
            ACTION_BUTTON_HEIGHT + 2.0,
        ),
        outline_color,
    );
    let action_outline_layer: id = msg![env; action_outline layer];
    () = msg![env; action_outline_layer setCornerRadius:(11.0 as CGFloat)];
    () = msg![env; scroll addSubview:action_outline];

    let action_btn: id = msg_class![env; UIButton buttonWithType:UIButtonTypeCustom];
    () = msg![env; action_btn setFrame:(rect(
        SETTINGS_GROUP_INSET,
        action_y,
        card_width,
        ACTION_BUTTON_HEIGHT,
    ))];
    set_picker_button_title(env, action_btn, language.text(Text::DownloadAndInstall));
    () = msg![env; action_btn layoutSubviews];
    () = msg![env; action_btn setTitleColor:header_color forState:UIControlStateNormal];
    let action_label: id = msg![env; action_btn titleLabel];
    let action_font: id = msg_class![env; UIFont boldSystemFontOfSize:(17.0 as CGFloat)];
    classic::button(env, action_btn, classic::Finish::Silver, 10.0);
    classic::etch(env, action_label, true);
    () = msg![env; action_label setFont:action_font];
    let action_sel = env.objc.lookup_selector_or_register("softwareUpdateAction", &mut env.mem);
    () = msg![env; action_btn addTarget:delegate
                                 action:action_sel
                       forControlEvents:UIControlEventTouchUpInside];
    () = msg![env; scroll addSubview:action_btn];

    () = msg![env; scroll setContentSize:(CGSize {
        width,
        height: action_y + ACTION_BUTTON_HEIGHT + 24.0,
    })];

    // Slide the Software Update screen in from the right (iOS UINavigationController style).
    animate_for(env, run_loop, delegate, SLIDE_DURATION, |env, t| {
        let ease = classic::spring(t) as CGFloat;
        set_view_x(env, root_view, width * (1.0 - ease));
    });
    set_view_x(env, root_view, 0.0);
    clear_update_flags(env, delegate);

    let (tx, rx): (mpsc::Sender<WorkerMessage>, Receiver<WorkerMessage>) = mpsc::channel();
    spawn_update_check(tx.clone(), language);

    let mut phase = ScreenPhase::Checking;
    let mut update_info: Option<UpdateInfo> = None;
    let mut downloaded_apk: Option<PathBuf> = None;
    let mut download_started_at: Option<Instant> = None;
    let mut cancel_flag = Arc::new(AtomicBool::new(false));

    loop {
        run_run_loop_single_iteration(env, run_loop);

        while let Ok(message) = rx.try_recv() {
            match message {
                WorkerMessage::Checked(Ok(CheckOutcome::UpToDate { current_build })) => {
                    phase = ScreenPhase::UpToDate;
                    set_label_str(
                        env,
                        center_status_label,
                        &language.format(Text::UpToDate, &[&current_build]),
                    );
                    () = msg![env; center_status_label setHidden:false];
                    () = msg![env; scroll setHidden:true];
                }
                WorkerMessage::Checked(Ok(CheckOutcome::Available(info))) => {
                    phase = ScreenPhase::ReadyToDownload;
                    set_label_str(env, title_label, &info.title);
                    set_label_str(env, subtitle_label, &info.subtitle);
                    let size_str = info
                        .size_bytes
                        .map(format_megabytes)
                        .unwrap_or_else(|| language.text(Text::AndroidApk).to_string());
                    set_label_str(env, size_label, &size_str);
                    set_label_str(env, notes_label, &info.notes);
                    set_label_str(
                        env,
                        note_label,
                        language.text(Text::UpdateNote),
                    );
                    () = msg![env; size_label setHidden:false];
                    () = msg![env; progress_track_view setHidden:true];
                    () = msg![env; progress_fill_view setHidden:true];
                    () = msg![env; progress_status_label setHidden:true];
                    set_action_button(
                        env,
                        action_btn,
                        language.text(Text::DownloadAndInstall),
                        header_color,
                        true,
                    );
                    () = msg![env; center_status_label setHidden:true];
                    () = msg![env; scroll setHidden:false];
                    update_info = Some(info);
                }
                WorkerMessage::Checked(Err(error)) => {
                    phase = ScreenPhase::Error;
                    set_label_str(
                        env,
                        center_status_label,
                        &language.format(Text::UpdateFailed, &[&error]),
                    );
                    () = msg![env; center_status_label setHidden:false];
                    () = msg![env; scroll setHidden:true];
                }
                WorkerMessage::DownloadProgress { downloaded, total } => {
                    if phase == ScreenPhase::Downloading {
                        let fraction = total
                            .filter(|&t| t > 0)
                            .map(|t| (downloaded as f32 / t as f32).clamp(0.0, 1.0))
                            .unwrap_or(0.08);
                        let fill_w = (header_width * fraction as CGFloat)
                            .max(PROGRESS_BAR_HEIGHT)
                            .min(header_width);
                        let mut frame: CGRect = msg![env; progress_fill_view frame];
                        frame.size.width = fill_w;
                        () = msg![env; progress_fill_view setFrame:frame];

                        let status = format_download_status(
                            language,
                            downloaded,
                            total,
                            download_started_at,
                        );
                        set_label_str(env, progress_status_label, &status);
                    }
                }
                WorkerMessage::DownloadFinished(Ok(apk_path)) => {
                    phase = ScreenPhase::ReadyToInstall;
                    let mut frame: CGRect = msg![env; progress_fill_view frame];
                    frame.size.width = header_width;
                    () = msg![env; progress_fill_view setFrame:frame];
                    set_label_str(env, progress_status_label, language.text(Text::ReadyToInstall));
                    set_label_str(
                        env,
                        note_label,
                        language.text(Text::UpdateDownloaded),
                    );
                    set_action_button(env, action_btn, language.text(Text::InstallNow), value_color, true);
                    launch_android_apk_installer(env, &apk_path);
                    downloaded_apk = Some(apk_path);
                }
                WorkerMessage::DownloadFinished(Err(error)) => {
                    phase = ScreenPhase::ReadyToDownload;
                    () = msg![env; progress_track_view setHidden:true];
                    () = msg![env; progress_fill_view setHidden:true];
                    () = msg![env; progress_status_label setHidden:true];
                    () = msg![env; size_label setHidden:false];
                    set_label_str(env, note_label, &language.format(Text::DownloadFailed, &[&error]));
                    set_action_button(
                        env,
                        action_btn,
                        language.text(Text::DownloadAndInstall),
                        header_color,
                        true,
                    );
                }
            }
        }

        let (back, action, learn_more) = {
            let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
            (
                std::mem::take(&mut host.software_update_back),
                std::mem::take(&mut host.software_update_action),
                std::mem::take(&mut host.software_update_learn_more),
            )
        };

        if back {
            cancel_flag.store(true, Ordering::Release);
            break;
        }

        if learn_more {
            if let Some(ref info) = update_info {
                let url = info.learn_more_url.clone();
                if env.window.is_some() {
                    env.on_parent_stack_in_coroutine(|_, _| {
                        let _ = crate::android_web_view::open_url_external(&url);
                    });
                }
            }
        }

        if action {
            match phase {
                ScreenPhase::ReadyToDownload => {
                    if let Some(ref info) = update_info {
                        phase = ScreenPhase::Downloading;
                        download_started_at = Some(Instant::now());
                        () = msg![env; size_label setHidden:true];
                        let mut fill_frame: CGRect = msg![env; progress_fill_view frame];
                        fill_frame.size.width = PROGRESS_BAR_HEIGHT;
                        () = msg![env; progress_fill_view setFrame:fill_frame];
                        () = msg![env; progress_track_view setHidden:false];
                        () = msg![env; progress_fill_view setHidden:false];
                        set_label_str(
                            env,
                            progress_status_label,
                            language.text(Text::EstimatingDownload),
                        );
                        () = msg![env; progress_status_label setHidden:false];
                        set_action_button(
                            env,
                            action_btn,
                            language.text(Text::Downloading),
                            disabled_grey,
                            false,
                        );
                        cancel_flag = Arc::new(AtomicBool::new(false));
                        spawn_update_download(
                            tx.clone(),
                            info.clone(),
                            Arc::clone(&cancel_flag),
                        );
                    }
                }
                ScreenPhase::ReadyToInstall => {
                    if let Some(ref apk_path) = downloaded_apk {
                        launch_android_apk_installer(env, apk_path);
                    }
                }
                ScreenPhase::Error => {
                    phase = ScreenPhase::Checking;
                    set_label_str(env, center_status_label, language.text(Text::CheckingForUpdate));
                    spawn_update_check(tx.clone(), language);
                }
                ScreenPhase::Checking | ScreenPhase::UpToDate | ScreenPhase::Downloading => {}
            }
        }
    }

    // Slide back out to the right when returning to Settings.
    animate_for(env, run_loop, delegate, SLIDE_DURATION, |env, t| {
        let ease = classic::spring(t) as CGFloat;
        set_view_x(env, root_view, width * ease);
    });
    () = msg![env; root_view removeFromSuperview];
    clear_update_flags(env, delegate);
}

fn clear_update_flags(env: &mut Environment, delegate: id) {
    let host = env.objc.borrow_mut::<AppPickerDelegateHostObject>(delegate);
    host.software_update_show = false;
    host.software_update_back = false;
    host.software_update_action = false;
    host.software_update_learn_more = false;
    host.icon_tapped = nil;
    host.icon_touch_down = nil;
    host.icon_touch_cancelled = false;
    host.swipe_left = false;
    host.swipe_right = false;
}

fn set_label_str(env: &mut Environment, label: id, value: &str) {
    let ns = ns_string::from_rust_string(env, value.to_string());
    () = msg![env; label setText:ns];
    release(env, ns);
}

fn set_action_button(
    env: &mut Environment,
    button: id,
    title: &str,
    color: id,
    enabled: bool,
) {
    set_picker_button_title(env, button, title);
    () = msg![env; button setTitleColor:color forState:UIControlStateNormal];
    () = msg![env; button setEnabled:enabled];
}

fn launch_android_apk_installer(env: &mut Environment, apk_path: &Path) {
    let Some(path_str) = apk_path.to_str().map(str::to_owned) else {
        return;
    };
    if env.window.is_some() {
        env.on_parent_stack_in_coroutine(|_, _| {
            if !crate::android_web_view::install_apk(&path_str) {
                log!("Warning: MainActivity.installApk failed for {}", path_str);
            }
        });
    }
}

fn spawn_update_check(sender: mpsc::Sender<WorkerMessage>, language: Language) {
    std::thread::spawn(move || {
        let result = check_for_trunk_update(language);
        let _ = sender.send(WorkerMessage::Checked(result));
    });
}

fn spawn_update_download(
    sender: mpsc::Sender<WorkerMessage>,
    info: UpdateInfo,
    cancel: Arc<AtomicBool>,
) {
    std::thread::spawn(move || {
        let base_dir = paths::user_data_base_path().into_owned();
        let result = download_and_prepare_apk(&base_dir, &info, &cancel, |downloaded, total| {
            let _ = sender.send(WorkerMessage::DownloadProgress { downloaded, total });
        });
        let _ = sender.send(WorkerMessage::DownloadFinished(result));
    });
}

fn github_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .timeout_write(Duration::from_secs(20))
        .redirects(10)
        .build()
}

fn fetch_github_json(url: &str) -> Result<Value, String> {
    let response = github_agent()
        .get(url)
        .set("Accept", "application/vnd.github+json")
        .set(
            "User-Agent",
            concat!("HyperHLE-Reborn/", env!("CARGO_PKG_VERSION")),
        )
        .call();
    let response = match response {
        Ok(res) => res,
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("GitHub returned HTTP {code}."));
        }
        Err(ureq::Error::Transport(err)) => {
            return Err(format!(
                "Could not reach GitHub ({})",
                err.message().unwrap_or("network error")
            ));
        }
    };
    let mut body = Vec::new();
    response
        .into_reader()
        .take((MAX_JSON_RESPONSE_SIZE + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|e| format!("Could not read response from GitHub: {e}"))?;
    if body.is_empty() || body.len() > MAX_JSON_RESPONSE_SIZE {
        return Err("Unexpected response size from GitHub.".to_string());
    }
    serde_json::from_slice(&body).map_err(|e| format!("Invalid JSON from GitHub: {e}"))
}

fn normalized_local_commit() -> &'static str {
    let raw = crate::COMMIT_HASH.trim();
    raw.strip_suffix("-dirty").unwrap_or(raw)
}

fn check_for_trunk_update(language: Language) -> Result<CheckOutcome, String> {
    let repo = touchHLE_version::GITHUB_REPOSITORY.unwrap_or(DEFAULT_GITHUB_REPO);
    let commits_url = format!("https://api.github.com/repos/{repo}/commits?sha=trunk&per_page=6");
    let commits_json = fetch_github_json(&commits_url)?;
    let commits = commits_json
        .as_array()
        .filter(|list| !list.is_empty())
        .ok_or_else(|| "No commits found on the trunk branch.".to_string())?;

    let head = &commits[0];
    let full_sha = head
        .get("sha")
        .and_then(Value::as_str)
        .ok_or_else(|| "Missing commit SHA on trunk.".to_string())?;
    let short_sha: String = full_sha.chars().take(7).collect();

    let local_sha = normalized_local_commit();
    if local_sha != "git rev. unknown"
        && !local_sha.is_empty()
        && (full_sha.starts_with(local_sha) || local_sha.starts_with(&short_sha))
    {
        return Ok(CheckOutcome::UpToDate {
            current_build: format!("{} ({})", crate::DISPLAY_NAME, short_sha),
        });
    }

    // Build a readable changelog from the recent trunk commits.
    let mut notes = language.text(Text::UpdateChanges).to_owned();
    for commit_entry in commits.iter().take(5) {
        let sha = commit_entry
            .get("sha")
            .and_then(Value::as_str)
            .map(|s| s.chars().take(7).collect::<String>())
            .unwrap_or_default();
        let subject = commit_entry
            .get("commit")
            .and_then(|c| c.get("message"))
            .and_then(Value::as_str)
            .and_then(|m| m.lines().next())
            .unwrap_or(language.text(Text::Update))
            .trim();
        if !sha.is_empty() && !subject.is_empty() {
            notes.push_str(&format!("\n• {sha}: {subject}"));
        }
    }

    // Look for the rolling `trunk-latest` Android APK release first, then fall
    // back to `releases/latest` (which packages `HyperHLE_Android_AArch64.zip`).
    let trunk_release_url =
        format!("https://api.github.com/repos/{repo}/releases/tags/trunk-latest");
    let latest_release_url = format!("https://api.github.com/repos/{repo}/releases/latest");

    let release_json = fetch_github_json(&trunk_release_url)
        .or_else(|_| fetch_github_json(&latest_release_url))?;

    let (asset_name, download_url, size_bytes) = find_android_asset(&release_json)
        .ok_or_else(|| "No Android APK package found in the trunk release.".to_string())?;

    let learn_more_url = format!("https://github.com/{repo}/commits/trunk");

    Ok(CheckOutcome::Available(UpdateInfo {
        title: format!("HyperHLE {} ({})", env!("CARGO_PKG_VERSION"), short_sha),
        subtitle: "HyperHLE-Reborn · trunk".to_string(),
        size_bytes,
        notes,
        download_url,
        asset_name,
        learn_more_url,
    }))
}

fn find_android_asset(release_json: &Value) -> Option<(String, String, Option<u64>)> {
    let assets = release_json.get("assets")?.as_array()?;
    // Prefer a direct `.apk` asset if present, otherwise `HyperHLE_Android_AArch64.zip`.
    for prefer_apk in [true, false] {
        for asset in assets {
            let Some(name) = asset.get("name").and_then(Value::as_str) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            // Experimental ARMv7 builds use their own artifact. Never
            // offer an APK containing only an incompatible Android ABI.
            if cfg!(target_arch = "arm") != lower.contains("armv7") {
                continue;
            }
            let matches = if prefer_apk {
                lower.ends_with(".apk")
            } else {
                lower.contains("android") && lower.ends_with(".zip")
            };
            if matches {
                let url = asset
                    .get("browser_download_url")
                    .and_then(Value::as_str)?
                    .to_string();
                let size = asset.get("size").and_then(Value::as_u64);
                return Some((name.to_string(), url, size));
            }
        }
    }
    None
}

fn download_and_prepare_apk(
    base_dir: &Path,
    info: &UpdateInfo,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(base_dir)
        .map_err(|e| format!("Could not create download directory: {e}"))?;

    let temp_download = base_dir.join("HyperHLE-Reborn-update.download.part");
    let final_apk = base_dir.join("HyperHLE-Reborn-update.apk");
    let _ = std::fs::remove_file(&temp_download);

    let result = (|| -> Result<PathBuf, String> {
        if cancel.load(Ordering::Acquire) {
            return Err("Download cancelled.".to_string());
        }
        let response = github_agent()
            .get(&info.download_url)
            .set(
                "User-Agent",
                concat!("HyperHLE-Reborn/", env!("CARGO_PKG_VERSION")),
            )
            .call()
            .map_err(|e| format!("Could not start download: {e}"))?;

        let total = response
            .header("Content-Length")
            .and_then(|v| v.parse::<u64>().ok())
            .or(info.size_bytes);

        let mut reader = response.into_reader();
        let mut output = std::fs::File::create(&temp_download)
            .map_err(|e| format!("Could not create temporary file: {e}"))?;

        let mut buffer = [0u8; 64 * 1024];
        let mut downloaded = 0u64;
        let mut last_report = Instant::now();
        let mut last_reported_bytes = 0u64;

        loop {
            if cancel.load(Ordering::Acquire) {
                return Err("Download cancelled.".to_string());
            }
            let count = reader
                .read(&mut buffer)
                .map_err(|e| format!("Download interrupted: {e}"))?;
            if count == 0 {
                break;
            }
            output
                .write_all(&buffer[..count])
                .map_err(|e| format!("Could not write update file: {e}"))?;
            downloaded += count as u64;
            if downloaded - last_reported_bytes >= 512 * 1024
                || last_report.elapsed() >= Duration::from_millis(120)
            {
                progress(downloaded, total);
                last_report = Instant::now();
                last_reported_bytes = downloaded;
            }
        }
        output
            .sync_all()
            .map_err(|e| format!("Could not flush update file: {e}"))?;
        drop(output);
        progress(downloaded, Some(downloaded));

        if cancel.load(Ordering::Acquire) {
            return Err("Download cancelled.".to_string());
        }

        if info.asset_name.to_ascii_lowercase().ends_with(".zip") {
            extract_apk_from_zip(&temp_download, &final_apk)?;
            let _ = std::fs::remove_file(&temp_download);
        } else {
            // Verify that the downloaded APK is a valid ZIP container.
            let verify_file = std::fs::File::open(&temp_download)
                .map_err(|e| format!("Could not verify downloaded APK: {e}"))?;
            drop(
                zip::ZipArchive::new(verify_file)
                    .map_err(|e| format!("Downloaded file is not a valid APK: {e}"))?,
            );
            let _ = std::fs::remove_file(&final_apk);
            std::fs::rename(&temp_download, &final_apk)
                .map_err(|e| format!("Could not finalize APK file: {e}"))?;
        }

        Ok(final_apk)
    })();

    if result.is_err() {
        let _ = std::fs::remove_file(&temp_download);
    }
    result
}

fn extract_apk_from_zip(zip_path: &Path, destination_apk: &Path) -> Result<(), String> {
    let file =
        std::fs::File::open(zip_path).map_err(|e| format!("Could not open update archive: {e}"))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("Update archive is not a valid ZIP: {e}"))?;
    let mut apk_index = None;
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            if entry.name().to_ascii_lowercase().ends_with(".apk") {
                apk_index = Some(i);
                break;
            }
        }
    }
    let idx = apk_index.ok_or_else(|| "No .apk found inside update archive.".to_string())?;
    let mut entry = archive
        .by_index(idx)
        .map_err(|e| format!("Could not read .apk from archive: {e}"))?;
    let temp_apk = destination_apk.with_extension("apk.extracting");
    let _ = std::fs::remove_file(&temp_apk);
    let mut out = std::fs::File::create(&temp_apk)
        .map_err(|e| format!("Could not create extracted APK: {e}"))?;
    std::io::copy(&mut entry, &mut out)
        .map_err(|e| format!("Could not extract APK from archive: {e}"))?;
    out.sync_all()
        .map_err(|e| format!("Could not flush extracted APK: {e}"))?;
    drop(out);
    let _ = std::fs::remove_file(destination_apk);
    std::fs::rename(&temp_apk, destination_apk)
        .map_err(|e| format!("Could not save extracted APK: {e}"))?;
    Ok(())
}

fn format_megabytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 100.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

fn format_download_status(
    language: Language,
    downloaded: u64,
    total: Option<u64>,
    started_at: Option<Instant>,
) -> String {
    let Some(total) = total.filter(|&t| t > 0) else {
        return language.format(Text::BytesDownloaded, &[&format_megabytes(downloaded)]);
    };
    let elapsed = started_at
        .map(|t| t.elapsed().as_secs_f64())
        .unwrap_or(0.0);
    if elapsed < 0.8 || downloaded == 0 {
        return language.text(Text::EstimatingDownload).to_owned();
    }
    let speed = downloaded as f64 / elapsed;
    let remaining_bytes = total.saturating_sub(downloaded) as f64;
    let remaining_secs = (remaining_bytes / speed.max(1.0)).ceil() as u64;
    let downloaded = format_megabytes(downloaded);
    let total = format_megabytes(total);
    if remaining_secs <= 1 {
        language.format(Text::DownloadOneSecond, &[&downloaded, &total])
    } else if remaining_secs < 60 {
        language.format(
            Text::DownloadSeconds,
            &[&downloaded, &total, &remaining_secs.to_string()],
        )
    } else {
        let mins = (remaining_secs + 30) / 60;
        language.format(Text::DownloadMinutes, &[&downloaded, &total, &mins.to_string()])
    }
}
