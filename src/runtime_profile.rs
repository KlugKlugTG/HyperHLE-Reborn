/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Opt-in wall-time accounting for guest execution, HLE calls and presentation.
//! Tracks a separate scope stack for every guest coroutine: a suspended HLE
//! call must not be charged for work executed on another guest thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Counter {
    calls: u64,
    elapsed: Duration,
}

struct Profile {
    stacks: HashMap<usize, Vec<&'static str>>,
    current: usize,
    counters: HashMap<&'static str, Counter>,
    last: Instant,
    reported: Instant,
}

impl Profile {
    fn new(now: Instant) -> Self {
        Self {
            stacks: HashMap::new(),
            current: 0,
            counters: HashMap::new(),
            last: now,
            reported: now,
        }
    }

    fn charge(&mut self, now: Instant) {
        let category = self
            .stacks
            .get(&self.current)
            .and_then(|stack| stack.last())
            .copied()
            .unwrap_or("scheduler");
        self.counters.entry(category).or_default().elapsed += now.duration_since(self.last);
        self.last = now;
    }

    fn push(&mut self, thread: usize, name: &'static str, now: Instant) {
        self.charge(now);
        self.current = thread;
        self.stacks.entry(thread).or_default().push(name);
        self.counters.entry(name).or_default().calls += 1;
    }

    fn pop(&mut self, thread: usize, now: Instant) {
        self.charge(now);
        self.stacks.get_mut(&thread).unwrap().pop();
    }
}

thread_local! {
    static PROFILE: RefCell<Option<Profile>> = const { RefCell::new(None) };
}

fn enabled() -> bool {
    crate::env_flag_cached!("TOUCHHLE_PROFILE_RUNTIME")
}

fn with_profile(f: impl FnOnce(&mut Profile, Instant)) {
    let now = Instant::now();
    PROFILE.with(|profile| {
        let mut profile = profile.borrow_mut();
        f(profile.get_or_insert_with(|| Profile::new(now)), now);
    });
}

pub(crate) struct Scope {
    thread: usize,
    enabled: bool,
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.enabled {
            with_profile(|profile, now| profile.pop(self.thread, now));
        }
    }
}

pub(crate) fn scope(thread: usize, name: &'static str) -> Scope {
    let enabled = enabled();
    if enabled {
        with_profile(|profile, now| profile.push(thread, name, now));
    }
    Scope { thread, enabled }
}

pub(crate) fn switch_thread(thread: usize) {
    if enabled() {
        with_profile(|profile, now| {
            profile.charge(now);
            profile.current = thread;
        });
    }
}

pub(crate) fn report() {
    if !enabled() {
        return;
    }
    with_profile(|profile, now| {
        let interval = now.duration_since(profile.reported);
        if interval < Duration::from_secs(2) {
            return;
        }
        profile.charge(now);
        let mut counters: Vec<_> = profile.counters.drain().collect();
        counters.sort_by_key(|(_, counter)| std::cmp::Reverse(counter.elapsed));
        log!(
            "RUNTIME-PROFILE interval_ms={:.3}",
            interval.as_secs_f64() * 1000.0
        );
        for (name, counter) in counters {
            log!(
                "RUNTIME-PROFILE category={} calls={} self_ms={:.3}",
                name,
                counter.calls,
                counter.elapsed.as_secs_f64() * 1000.0
            );
        }
        profile.reported = now;
    });
    FRAME_STATS.with(|s| report_frame_histogram_locked(&s.borrow()));
}


#[derive(Default)]
struct FrameStats {
    launch_start: Option<Instant>,
    first_frame_logged: bool,
    last_frame_instant: Option<Instant>,
    frame_index: u64,
    frame_times_ms: Vec<f64>,
    worst_frames: Vec<(u64, f64)>,
}

thread_local! {
    static FRAME_STATS: RefCell<FrameStats> = RefCell::new(FrameStats::default());
}

/// Record the start of app launch (called before IPA/bundle opening).
pub(crate) fn mark_launch_start() {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    FRAME_STATS.with(|s| {
        let mut s = s.borrow_mut();
        s.launch_start = Some(now);
        s.first_frame_logged = false;
        s.last_frame_instant = None;
        s.frame_index = 0;
        s.frame_times_ms.clear();
        s.worst_frames.clear();
    });
}

/// Log a named startup phase duration when `TOUCHHLE_PROFILE_RUNTIME` is enabled.
pub(crate) fn log_phase(phase: &str, started: Instant) {
    if !enabled() {
        return;
    }
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let since_launch_ms = FRAME_STATS.with(|s| {
        s.borrow()
            .launch_start
            .map(|t| t.elapsed().as_secs_f64() * 1000.0)
            .unwrap_or(elapsed_ms)
    });
    log!(
        "STARTUP-PHASE phase={} duration_ms={:.3} since_launch_ms={:.3}",
        phase,
        elapsed_ms,
        since_launch_ms
    );
}

/// Record a presented frame for frame-time histogram and freeze tracking.
pub(crate) fn record_frame_presented() {
    if !enabled() {
        return;
    }
    let now = Instant::now();
    FRAME_STATS.with(|s| {
        let mut s = s.borrow_mut();
        s.frame_index += 1;
        let idx = s.frame_index;
        if !s.first_frame_logged {
            s.first_frame_logged = true;
            let since_launch_ms = s
                .launch_start
                .map(|t| now.duration_since(t).as_secs_f64() * 1000.0)
                .unwrap_or(0.0);
            log!(
                "STARTUP-PHASE phase=first_frame duration_ms={:.3} since_launch_ms={:.3}",
                since_launch_ms,
                since_launch_ms
            );
        }
        if let Some(prev) = s.last_frame_instant {
            let dt_ms = now.duration_since(prev).as_secs_f64() * 1000.0;
            s.frame_times_ms.push(dt_ms);
            if dt_ms >= 50.0 {
                log!(
                    "FRAME-FREEZE frame={} dt_ms={:.3}",
                    idx,
                    dt_ms
                );
            }
            if s.worst_frames.len() < 10 || dt_ms > s.worst_frames.last().map(|x| x.1).unwrap_or(0.0) {
                s.worst_frames.push((idx, dt_ms));
                s.worst_frames.sort_by(|a, b| b.1.total_cmp(&a.1));
                s.worst_frames.truncate(10);
            }
        }
        s.last_frame_instant = Some(now);
    });
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn report_frame_histogram_locked(s: &FrameStats) {
    if s.frame_times_ms.is_empty() {
        return;
    }
    let mut sorted = s.frame_times_ms.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let sum: f64 = sorted.iter().sum();
    let avg = sum / n as f64;
    let fps = if avg > 0.0 { 1000.0 / avg } else { 0.0 };
    let p50 = percentile_sorted(&sorted, 0.50);
    let p95 = percentile_sorted(&sorted, 0.95);
    let p99 = percentile_sorted(&sorted, 0.99);
    let max_ms = *sorted.last().unwrap_or(&0.0);
    let freezes_50 = sorted.iter().filter(|&&x| x >= 50.0).count();
    let freezes_100 = sorted.iter().filter(|&&x| x >= 100.0).count();
    log!(
        "FRAME-HISTOGRAM frames={} avg_fps={:.2} avg_ms={:.3} p50_ms={:.3} p95_ms={:.3} p99_ms={:.3} max_ms={:.3} freezes_ge_50ms={} freezes_ge_100ms={}",
        n,
        fps,
        avg,
        p50,
        p95,
        p99,
        max_ms,
        freezes_50,
        freezes_100
    );
    if !s.worst_frames.is_empty() {
        let worst_str: Vec<String> = s
            .worst_frames
            .iter()
            .map(|(f, ms)| format!("f{}={:.1}ms", f, ms))
            .collect();
        log!("FRAME-WORST {}", worst_str.join(" "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suspended_coroutine_does_not_own_other_threads_work() {
        let now = Instant::now();
        let mut profile = Profile::new(now);
        profile.push(0, "waiter", now);
        profile.charge(now + Duration::from_millis(1));
        profile.current = 1;
        profile.push(1, "worker", now + Duration::from_millis(1));
        profile.pop(1, now + Duration::from_millis(11));
        profile.current = 0;
        profile.pop(0, now + Duration::from_millis(12));
        assert_eq!(
            profile.counters["worker"].elapsed,
            Duration::from_millis(10)
        );
        assert_eq!(profile.counters["waiter"].elapsed, Duration::from_millis(2));
    }
}
