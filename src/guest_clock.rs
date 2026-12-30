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

/// A calendar date chosen by the user for `--date=`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuestDate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl GuestDate {
    /// Dates that fit the 32-bit `time_t` of iPhone OS, starting with the
    /// first year of the iPhone.
    const YEARS: std::ops::RangeInclusive<u16> = 2007..=2037;

    pub fn new(year: u16, month: u8, day: u8) -> Option<Self> {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let days = match month {
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            1..=12 => 31,
            _ => return None,
        };
        (Self::YEARS.contains(&year) && (1..=days).contains(&day))
            .then_some(Self { year, month, day })
    }

    /// Parse `YYYY-MM-DD`, or the same digits without separators.
    pub fn parse(text: &str) -> Option<Self> {
        let digits: String = match text.len() {
            8 => text.to_owned(),
            10 => {
                let mut parts = text.split('-');
                let parts = [parts.next()?, parts.next()?, parts.next()?];
                if [parts[0].len(), parts[1].len(), parts[2].len()] != [4, 2, 2] {
                    return None;
                }
                parts.concat()
            }
            _ => return None,
        };
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Self::new(
            digits[..4].parse().ok()?,
            digits[4..6].parse().ok()?,
            digits[6..].parse().ok()?,
        )
    }

    /// Days since 1970-01-01 in the proleptic Gregorian calendar.
    /// <https://howardhinnant.github.io/date_algorithms.html#days_from_civil>
    fn days_since_epoch(self) -> i64 {
        let (month, day) = (i64::from(self.month), i64::from(self.day));
        let year = i64::from(self.year) - i64::from(month <= 2);
        let era = year.div_euclid(400);
        let year_of_era = year.rem_euclid(400);
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// This date with the local time of day of `now`. `utc_offset` is the
    /// number of seconds local time is ahead of UTC.
    pub fn at_time_of_day(self, now: SystemTime, utc_offset: i64) -> SystemTime {
        const DAY: i64 = 24 * 60 * 60;
        let since_epoch = now.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
        let time_of_day = (since_epoch.as_secs() as i64 + utc_offset).rem_euclid(DAY);
        let seconds = self.days_since_epoch() * DAY + time_of_day - utc_offset;
        SystemTime::UNIX_EPOCH
            + Duration::new(seconds.max(0) as u64, since_epoch.subsec_nanos())
    }
}

impl std::fmt::Display for GuestDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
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

    /// Move the wall clock, like changing the date in the iOS settings. The
    /// monotonic clock that timers and deadlines use is not affected.
    pub fn set_system_time(&mut self, wall: SystemTime) {
        self.wall_anchor = wall;
        self.wall_anchor -= self.elapsed_at(Instant::now());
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

    #[test]
    fn dates_are_validated_and_keep_the_local_time_of_day() {
        let date = GuestDate::parse("2012-02-29").unwrap();
        assert_eq!(GuestDate::parse("20120229"), Some(date));
        assert_eq!(date.to_string(), "2012-02-29");
        for invalid in ["", "2011-02-29", "2012-13-01", "2012-00-10", "2012-2-29",
                        "1999-01-01", "2038-01-19", "2012/02/29", "+2012229"] {
            assert_eq!(GuestDate::parse(invalid), None, "{invalid}");
        }

        // 2012-02-29T00:00:00Z
        const MIDNIGHT: u64 = 1_330_473_600;
        let at = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        let noon = at(5 * 86400 + 43200);
        assert_eq!(date.at_time_of_day(noon, 0), at(MIDNIGHT + 43200));
        // 23:30 UTC is already 01:30 of the next day two hours further east.
        let late = at(5 * 86400 + 84600);
        assert_eq!(date.at_time_of_day(late, 7200), at(MIDNIGHT + 5400 - 7200));
    }

    #[test]
    fn changing_the_date_does_not_move_deadlines() {
        let mut clock = GuestClock::new();
        let before = clock.now();
        let date = SystemTime::UNIX_EPOCH + Duration::from_secs(1_330_473_600);
        clock.set_system_time(date);
        assert!(clock.now().duration_since(before) < Duration::from_secs(5));
        let moved = clock.system_time().duration_since(date).unwrap();
        assert!(moved < Duration::from_secs(5));
    }
}
