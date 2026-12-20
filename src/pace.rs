//! Weekly pace: compares 7-day usage against an even spread of the quota
//! across the week (100% / 7 days ≈ 14.3% per day).
//!
//! Two views of the same budget:
//! - continuous: what you'd have used by *now* at an even pace;
//! - daily: what you may have used by the end of the current day. Days
//!   start at the weekly reset's time of day (e.g. 02:00 for a Sunday 02:00
//!   reset), so the last "day" ends exactly at the reset.
//!
//! Only applies to a 7-day window whose reset time Codex reports: Codex
//! weekly windows roll per account, so there is no safe default reset.

use chrono::{DateTime, Duration, Utc};

const DAY_SECS: f64 = 24.0 * 3600.0;
const WEEK_SECS: f64 = 7.0 * DAY_SECS;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    /// Percent of the weekly quota you'd have used by now at an even pace.
    pub expected: f64,
    /// `used - expected`, in percentage points (positive = above pace).
    pub diff: f64,
    /// Percent of the weekly quota allowed by the end of the current day.
    pub today_target: f64,
    /// `today_target - used`: points still free today (negative = over).
    pub today_left: f64,
    /// When the current day ends.
    #[allow(dead_code)]
    pub day_ends: DateTime<Utc>,
}

/// Summary used for the icon's weekly pace marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// At or below the continuous pace.
    OnPace,
    /// Above the continuous pace, but still within today's target.
    Ahead,
    /// Past today's target.
    Over,
}

impl Pace {
    pub fn level(&self) -> Level {
        if self.diff < 1.0 {
            Level::OnPace
        } else if self.today_left > -0.5 {
            Level::Ahead
        } else {
            Level::Over
        }
    }
}

/// `reset` is the weekly reset reported by Codex. Returns `None` when it
/// is not in the future (stale data).
pub fn compute(used: f64, reset: DateTime<Utc>, now: DateTime<Utc>) -> Option<Pace> {
    if reset <= now {
        return None;
    }
    let left_secs = (reset - now).num_seconds().clamp(0, WEEK_SECS as i64) as f64;
    let elapsed = WEEK_SECS - left_secs;
    let expected = elapsed / WEEK_SECS * 100.0;
    // Day index 0..=6 since the week started; the day ends at the next
    // multiple of 24h after the week start.
    let day = (elapsed / DAY_SECS).floor().min(6.0);
    let today_target = (day + 1.0) / 7.0 * 100.0;
    let week_start = reset - Duration::days(7);
    Some(Pace {
        expected,
        diff: used - expected,
        today_target,
        today_left: today_target - used,
        day_ends: week_start + Duration::days(day as i64 + 1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(d: u32, h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, d, h, 0, 0).unwrap()
    }

    #[test]
    fn halfway_through_week_expects_half() {
        // Reset Sun 13th 02:00 → week started Sun 6th 02:00; now Wed 9th 14:00 = 3.5 days.
        let p = compute(40.0, at(13, 2), at(9, 14)).unwrap();
        assert!((p.expected - 50.0).abs() < 1e-9, "{p:?}");
        assert!((p.diff + 10.0).abs() < 1e-9);
        // 4th day → 4/7 by Thu 10th 02:00.
        assert!((p.today_target - 400.0 / 7.0).abs() < 1e-9);
        assert!((p.today_left - (400.0 / 7.0 - 40.0)).abs() < 1e-9);
        assert_eq!(p.day_ends, at(10, 2));
    }

    #[test]
    fn above_pace_is_positive() {
        let p = compute(30.0, at(13, 2), at(7, 3)).unwrap(); // 1 day + 1h in
        assert!(p.diff > 15.0);
        // Second day: target 2/7 ≈ 28.6 → already over.
        assert!(p.today_left < 0.0);
        assert_eq!(p.level(), Level::Over);
    }

    #[test]
    fn levels() {
        // Wed 08:30, 47% expected now, 57% target today.
        let now = at(9, 8) + Duration::minutes(30);
        let lv = |used| compute(used, at(13, 2), now).unwrap().level();
        assert_eq!(lv(44.0), Level::OnPace);
        assert_eq!(lv(52.0), Level::Ahead);
        assert_eq!(lv(60.0), Level::Over);
    }

    #[test]
    fn day_boundary_starts_new_day() {
        let p = compute(0.0, at(13, 2), at(7, 2)).unwrap(); // exactly 1 day in
        assert!((p.today_target - 200.0 / 7.0).abs() < 1e-9);
        assert_eq!(p.day_ends, at(8, 2));
    }

    #[test]
    fn last_day_targets_100() {
        let now = at(13, 1) + Duration::minutes(30);
        let p = compute(90.0, at(13, 2), now).unwrap();
        assert!((p.today_target - 100.0).abs() < 1e-9);
        assert_eq!(p.day_ends, at(13, 2));
        assert!(p.expected > 99.0);
    }

    #[test]
    fn stale_reset_has_no_pace() {
        assert!(compute(10.0, at(9, 14), at(9, 14)).is_none());
        assert!(compute(10.0, at(9, 13), at(9, 14)).is_none());
    }
}
