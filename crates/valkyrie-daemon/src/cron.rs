//! Cron lines for scheduled jobs (backlog #451): five fields (minute, hour,
//! day of month, month, day of week) with `*`, lists, ranges, steps and
//! names, or `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly`, read in the
//! daemon's local time. As in Vixie cron, a line that restricts both the day of
//! month and the day of week fires on a day matching either. A step from `*`
//! (`*/5`) isn't such a restriction: with it, a day has to match both.
//!
//! Across a clock change it follows the wall clock: a time the change skips
//! doesn't fire, and one it repeats fires twice.

use anyhow::{Context, Result, bail, ensure};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    /// Bits 1..=31.
    days: u32,
    /// Bits 1..=12.
    months: u16,
    /// Bits 0..=6, Sunday 0.
    weekdays: u8,
    /// The day field starts with `*`: every day, or a step through them (`*/5`).
    star_day: bool,
    star_weekday: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl Cron {
    pub fn parse(line: &str) -> Result<Cron> {
        let line = line.trim();
        let line = match line {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other if other.starts_with('@') => bail!("unknown cron shorthand {other}"),
            other => other,
        };
        let fields: Vec<&str> = line.split_whitespace().collect();
        ensure!(
            fields.len() == 5,
            "a cron line has five fields (minute hour day month weekday), not {}",
            fields.len()
        );
        let minutes = field(fields[0], 0, 59, &[]).context("minute")?;
        let hours = field(fields[1], 0, 23, &[]).context("hour")?;
        let days = field(fields[2], 1, 31, &[]).context("day of month")?;
        let months = field(fields[3], 1, 12, &MONTHS).context("month")?;
        // 7 is Sunday too.
        let weekdays = field(fields[4], 0, 7, &WEEKDAYS).context("day of week")?;
        let weekdays = (weekdays | (weekdays >> 7)) & 0x7f;
        Ok(Cron {
            minutes,
            hours: hours as u32,
            days: days as u32,
            months: months as u16,
            weekdays: weekdays as u8,
            star_day: fields[2].starts_with('*'),
            star_weekday: fields[4].starts_with('*'),
        })
    }

    fn day_matches(&self, z: &ZonedDateTime) -> bool {
        let day = self.days & (1 << z.day()) != 0;
        let weekday = self.weekdays & (1 << z.weekday().to_sunday_zero_offset()) != 0;
        if self.star_day || self.star_weekday {
            day && weekday
        } else {
            day || weekday
        }
    }

    /// The first fire strictly after `after_ms` (ms since the epoch), in `tz`;
    /// `None` if the line never fires (`0 0 31 2 *`) within a few years.
    pub fn next_after(&self, after_ms: u64, tz: &TimeZone) -> Option<u64> {
        let minute = SignedDuration::from_secs(60);
        let start =
            Timestamp::from_millisecond(after_ms as i64 - (after_ms % 60_000) as i64).ok()?;
        let mut z = start
            .checked_add(minute)
            .ok()?
            .to_zoned_datetime(tz.clone());
        let limit = start
            .checked_add(SignedDuration::from_hours(24 * 366 * 5))
            .ok()?;
        while z.timestamp() < limit {
            if self.months & (1 << z.month()) == 0 || !self.day_matches(&z) {
                // The next local midnight, after this moment.
                let next = z
                    .date()
                    .tomorrow()
                    .ok()?
                    .to_zoned_datetime(tz.clone())
                    .ok()?;
                z = if next.timestamp() > z.timestamp() {
                    next
                } else {
                    z.checked_add(minute).ok()?
                };
                continue;
            }
            if self.hours & (1 << z.hour()) == 0 {
                let left = 60 - i64::from(z.minute());
                z = z.checked_add(SignedDuration::from_mins(left)).ok()?;
                continue;
            }
            if self.minutes & (1 << z.minute()) == 0 {
                z = z.checked_add(minute).ok()?;
                continue;
            }
            return Some(z.timestamp().as_millisecond() as u64);
        }
        None
    }
}

/// One field's values as bits.
fn field(text: &str, lo: u32, hi: u32, names: &[&str]) -> Result<u64> {
    let mut bits = 0u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => {
                let step: u32 = s.parse().with_context(|| format!("bad step {s:?}"))?;
                ensure!(step > 0, "a step of 0");
                (r, step)
            }
            None => (part, 1),
        };
        let (from, to) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (value(a, lo, names)?, value(b, lo, names)?)
        } else {
            let v = value(range, lo, names)?;
            // `5/15` runs from 5 to the end.
            (v, if part.contains('/') { hi } else { v })
        };
        ensure!(
            (lo..=hi).contains(&from) && (lo..=hi).contains(&to) && from <= to,
            "{range:?} is outside {lo}-{hi}"
        );
        let mut v = from;
        while v <= to {
            bits |= 1 << v;
            v += step;
        }
    }
    Ok(bits)
}

fn value(text: &str, lo: u32, names: &[&str]) -> Result<u32> {
    if let Ok(n) = text.parse() {
        return Ok(n);
    }
    let lower = text.to_ascii_lowercase();
    match names.iter().position(|n| *n == lower) {
        // Months count from 1, weekdays from 0.
        Some(i) => Ok(i as u32 + lo),
        None => bail!("bad value {text:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(s: &str, tz: &TimeZone) -> u64 {
        s.parse::<jiff::civil::DateTime>()
            .unwrap()
            .to_zoned_datetime(tz.clone())
            .unwrap()
            .timestamp()
            .as_millisecond() as u64
    }

    fn next(line: &str, after: &str) -> String {
        let tz = TimeZone::UTC;
        let at = Cron::parse(line)
            .unwrap()
            .next_after(ms(after, &tz), &tz)
            .unwrap();
        Timestamp::from_millisecond(at as i64)
            .unwrap()
            .to_zoned_datetime(tz)
            .datetime()
            .to_string()
    }

    #[test]
    fn finds_the_next_fire() {
        assert_eq!(
            next("0 7 * * *", "2026-12-18T06:59:30"),
            "2026-12-18T07:00:00"
        );
        // Strictly after: a fire at the very minute is the next day's.
        assert_eq!(
            next("0 7 * * *", "2026-12-18T07:00:00"),
            "2026-12-19T07:00:00"
        );
        assert_eq!(
            next("*/15 * * * *", "2026-12-18T10:16:00"),
            "2026-12-18T10:30:00"
        );
        assert_eq!(
            next("30 9 * * mon-fri", "2026-12-18T10:00:00"),
            "2026-12-21T09:30:00"
        );
        assert_eq!(
            next("@monthly", "2026-12-18T10:00:00"),
            "2027-01-01T00:00:00"
        );
        assert_eq!(
            next("0 0 29 feb *", "2026-12-18T00:00:00"),
            "2028-02-29T00:00:00"
        );
        // Sunday is 0 or 7.
        assert_eq!(
            next("0 12 * * 7", "2026-12-18T00:00:00"),
            "2026-12-20T12:00:00"
        );
    }

    #[test]
    fn a_day_and_a_weekday_fire_on_either() {
        // The 1st, or any Monday: Monday the 21st comes first.
        assert_eq!(
            next("0 8 1 * 1", "2026-12-18T00:00:00"),
            "2026-12-21T08:00:00"
        );
    }

    /// A step on a day field keeps to its days (#700), and with the other day
    /// field it fires on a day matching both, as in Vixie cron.
    #[test]
    fn a_day_step_fires_only_on_its_days() {
        for (line, at) in [
            // The 1st, 6th, 11th and so on to the 31st.
            ("0 9 */5 * *", "2026-12-31T09:00:00"),
            // Sunday, Tuesday, Thursday, Saturday.
            ("0 9 * * */2", "2026-12-27T09:00:00"),
            // An odd day that's a Monday: not the 28th.
            ("0 9 */2 * 1", "2027-01-11T09:00:00"),
            // The 1st, if it's one of those weekdays: Friday isn't.
            ("0 9 1 * */2", "2027-04-01T09:00:00"),
            // A step of 1 is every day.
            ("0 9 */1 * *", "2026-12-27T09:00:00"),
        ] {
            assert_eq!(next(line, "2026-12-26T23:00:00"), at, "{line}");
        }
        assert_eq!(
            next("0 9 * * */2", "2026-12-27T10:00:00"),
            "2026-12-29T09:00:00"
        );
    }

    #[test]
    fn refuses_bad_lines_and_never_fires_on_impossible_ones() {
        for bad in [
            "",
            "* * * *",
            "60 * * * *",
            "* * * * * *",
            "5-1 * * * *",
            "*/0 * * * *",
            "@often",
            "0 0 * foo *",
        ] {
            assert!(Cron::parse(bad).is_err(), "{bad:?}");
        }
        let never = Cron::parse("0 0 31 2 *").unwrap();
        assert_eq!(never.next_after(0, &TimeZone::UTC), None);
    }

    #[test]
    fn follows_the_wall_clock_across_a_clock_change() {
        let tz = TimeZone::get("America/Denver").unwrap();
        let cron = Cron::parse("30 2 * * *").unwrap();
        // 2027-03-14 skips 02:00-03:00 there: the next 02:30 is the 15th's.
        let at = cron
            .next_after(ms("2027-03-14T00:00:00", &tz), &tz)
            .unwrap();
        assert_eq!(at, ms("2027-03-15T02:30:00", &tz));
        let daily = Cron::parse("0 7 * * *").unwrap();
        let at = daily
            .next_after(ms("2027-03-14T00:00:00", &tz), &tz)
            .unwrap();
        assert_eq!(at, ms("2027-03-14T07:00:00", &tz));
    }
}
