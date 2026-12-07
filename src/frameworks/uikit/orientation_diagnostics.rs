/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Scripted device rotations for the CI game diagnostics.

use super::ui_device::*;
use crate::objc::{id, msg, msg_class};
use crate::Environment;
use std::time::{Duration, Instant};

const ROTATIONS: [UIDeviceOrientation; 4] = [
    UIDeviceOrientationLandscapeLeft,
    UIDeviceOrientationLandscapeRight,
    UIDeviceOrientationPortraitUpsideDown,
    UIDeviceOrientationPortrait,
];

#[derive(Default)]
pub(super) struct State {
    next_due: Option<Instant>,
    next_rotation: usize,
}

fn interval() -> Duration {
    Duration::from_secs(4)
}

pub(super) fn did_finish_launching(env: &mut Environment) {
    if crate::env_flag_cached!("TOUCHHLE_DIAG_ORIENTATION_SEQUENCE") {
        snapshot(env, "launch", UIDeviceOrientationUnknown);
        env.framework_state.uikit.orientation_diagnostics.next_due =
            Some(Instant::now() + interval());
    }
}

pub(super) fn handle_events(env: &mut Environment) -> Option<Instant> {
    let state = &mut env.framework_state.uikit.orientation_diagnostics;
    let due = state.next_due?;
    if Instant::now() < due {
        return Some(due);
    }
    let orientation = ROTATIONS[state.next_rotation];
    state.next_rotation += 1;
    state.next_due = (state.next_rotation < ROTATIONS.len())
        .then(|| Instant::now() + interval());

    let device: id = msg_class![env; UIDevice currentDevice];
    () = msg![env; device setOrientation:orientation];
    snapshot(env, "rotate", orientation);
    env.framework_state.uikit.orientation_diagnostics.next_due
}

fn snapshot(env: &mut Environment, phase: &str, input: UIDeviceOrientation) {
    let device: id = msg_class![env; UIDevice currentDevice];
    let device_orientation: UIDeviceOrientation = msg![env; device orientation];
    let app: id = msg_class![env; UIApplication sharedApplication];
    let status: UIDeviceOrientation = msg![env; app statusBarOrientation];
    let host = env.window.as_ref().map(|window| window.current_rotation());
    log!(
        "ORIENTATION-SAMPLE phase={phase} input={input} device={device_orientation} \
         status={status} host={host:?} transformed={}",
        env.framework_state.uikit.autorotation_transform_applied
    );
}
