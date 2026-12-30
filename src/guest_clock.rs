/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! Per-environment game time. Host UI, audio and diagnostics keep real time.
//! Rebase at each speed change so guest clocks never jump backwards.

use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Speed {
    Quarter,
    Half,
    #[default]
    Normal,
    OneAndHalf,
    Double,
    Quadruple,
}

impl Speed {
    pub(crate) const ALL: [Self; 6] = [
        Self::Quarter,
        Self::Half,
        Self::Normal,
        Self::OneAndHalf,
        Self::Double,
        Self::Quadruple,
    ];

    pub fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|speed| speed.label() == label)
    }

    pub fn multiplier(self) -> f64 {
        match self {
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::Normal => 1.0,
            Self::OneAndHalf => 1.5,
            Self::Double => 2.0,
            Self::Quadruple => 4.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Quarter => "0.25x",
            Self::Half => "0.5x",
            Self::Normal => "1x",
            Self::OneAndHalf => "1.5x",
            Self::Double => "2x",
            Self::Quadruple => "4x",
        }
    }

    pub fn step(self, faster: bool) -> Self {
        let i = Self::ALL.iter().position(|&s| s == self).unwrap();
        Self::ALL[if faster {
            (i + 1).min(Self::ALL.len() - 1)
        } else {
            i.saturating_sub(1)
        }]
    }
}

pub struct GuestClock {
    host_anchor: Instant,
    guest_anchor: Instant,
    wall_anchor: SystemTime,
    speed: Speed,
}

impl Default for GuestClock {
    fn default() -> Self {
        Self::new()
    }
}

impl GuestClock {
    pub fn new() -> Self {
        Self::at(Instant::now(), SystemTime::now())
    }

    fn at(host: Instant, wall: SystemTime) -> Self {
        Self { host_anchor: host, guest_anchor: host, wall_anchor: wall, speed: Speed::Normal }
    }

    fn elapsed_at(&self, host: Instant) -> Duration {
        let elapsed = host.saturating_duration_since(self.host_anchor);
        if self.speed == Speed::Normal {
            elapsed
        } else {
            elapsed.mul_f64(self.speed.multiplier())
        }
    }

    pub fn now(&self) -> Instant {
        self.guest_anchor + self.elapsed_at(Instant::now())
    }

    pub fn system_time(&self) -> SystemTime {
        self.wall_anchor + self.elapsed_at(Instant::now())
    }

    /// Same as [now], against a host timestamp the caller already took.
    /// Lets scheduler passes that need one timestamp per thread reuse it
    /// instead of making one VDSO `clock_gettime` call per sleeping thread.
    pub(crate) fn now_at(&self, host: Instant) -> Instant {
        self.guest_anchor + self.elapsed_at(host)
    }

    /// Same as [system_time], against a host timestamp the caller already took.
    pub(crate) fn system_time_at(&self, host: Instant) -> SystemTime {
        self.wall_anchor + self.elapsed_at(host)
    }

    pub fn speed(&self) -> Speed {
        self.speed
    }

    pub fn set_speed(&mut self, speed: Speed) {
        self.set_speed_at(speed, Instant::now());
    }

    fn set_speed_at(&mut self, speed: Speed, host: Instant) {
        let elapsed = self.elapsed_at(host);
        self.guest_anchor += elapsed;
        self.wall_anchor += elapsed;
        self.host_anchor = host;
        self.speed = speed;
    }

    /// Convert a guest deadline to host time before comparing with audio,
    /// composition or scheduler deadlines. Recompute after a speed change.
    pub fn host_deadline(&self, guest: Instant) -> Instant {
        self.host_deadline_at(guest, Instant::now())
    }

    pub(crate) fn host_deadline_at(&self, guest: Instant, host: Instant) -> Instant {
        let remaining = guest.saturating_duration_since(self.guest_anchor + self.elapsed_at(host));
        host + remaining.div_f64(self.speed.multiplier())
    }

    /// Like [Self::host_deadline_at], for a deadline on the guest wall clock
    /// (time since the Unix epoch).
    pub(crate) fn host_deadline_for_system_time_at(&self, due: Duration, host: Instant) -> Instant {
        let now = self
            .system_time_at(host)
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        host + due.saturating_sub(now).div_f64(self.speed.multiplier())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_frame_deadline_tracks_wall_and_monotonic_clocks() {
        let start = Instant::now();
        let wall = SystemTime::UNIX_EPOCH;
        let mut clock = GuestClock::at(start, wall);
        let frame = Duration::from_millis(66);
        assert_eq!(clock.host_deadline_at(start + frame, start), start + frame);
        clock.set_speed_at(Speed::Double, start);
        let due = clock.host_deadline_at(start + frame, start);
        assert_eq!(due, start + frame / 2);
        assert_eq!(clock.now_at(due), start + frame);
        assert_eq!(clock.system_time_at(due), wall + frame);
    }

    #[test]
    fn rates_and_speed_changes_preserve_continuity() {
        let start = Instant::now();
        let wall = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let mut clock = GuestClock::at(start, wall);
        for speed in Speed::ALL {
            clock.set_speed_at(speed, start);
            assert_eq!(clock.guest_anchor, start);
            assert_eq!(clock.wall_anchor, wall);
            assert_eq!(clock.elapsed_at(start + Duration::from_secs(4)),
                       Duration::from_secs_f64(4.0 * speed.multiplier()));
        }
        clock.set_speed_at(Speed::Double, start);
        clock.set_speed_at(Speed::Half, start + Duration::from_secs(10));
        assert_eq!(clock.guest_anchor, start + Duration::from_secs(20));
        assert_eq!(clock.wall_anchor, wall + Duration::from_secs(20));
        clock.set_speed_at(Speed::Normal, start + Duration::from_secs(14));
        assert_eq!(clock.guest_anchor, start + Duration::from_secs(22));
        assert_eq!(clock.wall_anchor, wall + Duration::from_secs(22));
    }

    #[test]
    fn pending_deadlines_follow_new_speed() {
        let start = Instant::now();
        let mut clock = GuestClock::at(start, SystemTime::UNIX_EPOCH);
        let due = start + Duration::from_secs(10);
        clock.set_speed_at(Speed::Double, start + Duration::from_secs(2));
        assert_eq!(clock.host_deadline_at(due, start + Duration::from_secs(2)),
                   start + Duration::from_secs(6));
        clock.set_speed_at(Speed::Half, start + Duration::from_secs(4));
        assert_eq!(clock.host_deadline_at(due, start + Duration::from_secs(4)),
                   start + Duration::from_secs(12));
        assert_eq!(clock.host_deadline_at(due, start + Duration::from_secs(13)),
                   start + Duration::from_secs(13));
    }

    #[test]
    fn speed_buttons_are_bounded_and_new_clock_is_normal() {
        assert_eq!(Speed::Quarter.step(false), Speed::Quarter);
        assert_eq!(Speed::Quadruple.step(true), Speed::Quadruple);
        assert_eq!(Speed::Normal.step(false), Speed::Half);
        assert_eq!(Speed::Normal.step(true), Speed::OneAndHalf);
        assert_eq!(Speed::OneAndHalf.step(true), Speed::Double);
        assert_eq!(GuestClock::new().speed(), Speed::Normal);
    }
}
