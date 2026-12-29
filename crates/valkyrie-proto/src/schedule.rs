//! A job's cron line and next fire in words (backlog #689), for its row: "Every
//! day at 03:00", "next in 10 h". The web app's `lib/schedule.ts` says the same,
//! from the same cases (`tests/fixtures/schedules.json`).

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The most times, weekdays or dates a line names before it's easier read as cron.
const MOST: usize = 3;

/// The times a job's dialog offers, each of which [`cron_words`] can say
/// (backlog #724); any other is typed as a cron line.
pub const COMMON: [&str; 7] = [
    "0 * * * *",
    "0 3 * * *",
    "0 7 * * *",
    "0 7 * * 1-5",
    "0 18 * * 1-5",
    "0 9 * * 1",
    "0 9 1 * *",
];

/// When cron line `cron` fires, in words. `None` when it can't be put simply and
/// exactly, or isn't a cron line: show the line itself.
pub fn cron_words(cron: &str) -> Option<String> {
    let line = match cron.trim() {
        "@hourly" => "0 * * * *",
        "@daily" | "@midnight" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        "@monthly" => "0 0 1 * *",
        "@yearly" | "@annually" => "0 0 1 1 *",
        other => other,
    };
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [minute, hour, date, month, weekday] = fields[..] else {
        return None;
    };
    let minutes = values(minute, 0, 59, &[])?;
    let hours = values(hour, 0, 23, &[])?;
    let dates = values(date, 1, 31, &[])?;
    let months = values(month, 1, 12, &MONTHS)?;
    // Sunday is 0 or 7.
    let mut weekdays: Vec<usize> = values(weekday, 0, 7, &WEEKDAYS)?
        .into_iter()
        .map(|d| d % 7)
        .collect();
    weekdays.sort_unstable();
    weekdays.dedup();

    let days = match (date.starts_with('*'), weekday.starts_with('*')) {
        // Given both, cron fires on a day matching either: easy to misread.
        (false, false) => return None,
        (_, true) if weekdays.len() < 7 => return None,
        (true, _) if dates.len() < 31 => return None,
        (true, _) => weekday_words(&weekdays, &months)?,
        (false, true) => date_words(&dates, &months)?,
    };
    Some(match (interval(&minutes, &hours), days) {
        (Some(every), None) => format!("Every {every}"),
        (Some(every), Some(days)) => format!("{days}, every {every}"),
        (None, days) => {
            if minutes.len() * hours.len() > MOST {
                return None;
            }
            let times = hours
                .iter()
                .flat_map(|h| minutes.iter().map(move |m| format!("{h:02}:{m:02}")))
                .collect();
            let days = days.unwrap_or_else(|| "Every day".into());
            format!("{days} at {}", listed(times))
        }
    })
}

/// When a job fires next, `ms` from now: "next in 10 h". To the nearest unit.
pub fn next_words(ms: i64) -> String {
    if ms <= 0 {
        return "due now".into();
    }
    let nearest = |n: i64, unit: i64| (n + unit / 2) / unit;
    let minutes = nearest(ms, 60_000);
    let hours = nearest(minutes, 60);
    match (minutes, hours) {
        (0, _) => "next in <1 min".into(),
        (1..60, _) => format!("next in {minutes} min"),
        (_, ..24) => format!("next in {hours} h"),
        _ => match nearest(hours, 24) {
            1 => "next in 1 day".into(),
            days => format!("next in {days} days"),
        },
    }
}

/// "15 minutes", "hour at :05": a line that fires evenly around the clock.
fn interval(minutes: &[usize], hours: &[usize]) -> Option<String> {
    let at = |m: usize| match m {
        0 => String::new(),
        m => format!(" at :{m:02}"),
    };
    match (minutes, step(hours, 24)?) {
        (&[m], 1) => Some(format!("hour{}", at(m))),
        (&[m], h) => Some(format!("{h} hours{}", at(m))),
        (_, 1) => Some(match step(minutes, 60)? {
            1 => "minute".into(),
            m => format!("{m} minutes"),
        }),
        _ => None,
    }
}

/// How far apart `values` are, if they go evenly from 0 and around `len`.
fn step(values: &[usize], len: usize) -> Option<usize> {
    let by = *values.get(1)?;
    let even = values.len() * by == len && values.iter().enumerate().all(|(i, v)| *v == i * by);
    even.then_some(by)
}

/// The weekdays, `Some(None)` for every day.
fn weekday_words(days: &[usize], months: &[usize]) -> Option<Option<String>> {
    if months.len() < 12 {
        return None;
    }
    Some(Some(match days {
        [0, 1, 2, 3, 4, 5, 6] => return Some(None),
        [1, 2, 3, 4, 5] => "Weekdays".into(),
        [0, 6] => "Weekends".into(),
        _ if days.len() > MOST => return None,
        _ => {
            let mut days = days.to_vec();
            // The week starts on Monday.
            days.sort_unstable_by_key(|d| (d + 6) % 7);
            listed(days.iter().map(|d| format!("{}s", WEEKDAYS[*d])).collect())
        }
    }))
}

/// The days of the month, `Some(None)` for every day. Not one some months skip.
fn date_words(dates: &[usize], months: &[usize]) -> Option<Option<String>> {
    if dates.len() == 31 && months.len() == 12 {
        return Some(None);
    }
    if dates.len() > MOST || dates.iter().any(|d| *d > 28) {
        return None;
    }
    match (dates, months) {
        (_, months) if months.len() == 12 => Some(Some(format!(
            "The {} of every month",
            listed(dates.iter().map(|d| ordinal(*d)).collect())
        ))),
        (&[d], &[m]) => Some(Some(format!("Every year on {d} {}", MONTHS[m - 1]))),
        _ => None,
    }
}

/// "a", "a and b", "a, b and c".
fn listed(mut words: Vec<String>) -> String {
    let last = words.pop().unwrap_or_default();
    match words.is_empty() {
        true => last,
        false => format!("{} and {last}", words.join(", ")),
    }
}

fn ordinal(n: usize) -> String {
    let end = match n {
        1 | 21 => "st",
        2 | 22 => "nd",
        3 | 23 => "rd",
        _ => "th",
    };
    format!("{n}{end}")
}

/// One field's values in order, read as the daemon's `cron.rs` does; `names`
/// may be given by their first three letters.
fn values(text: &str, lo: usize, hi: usize, names: &[&str]) -> Option<Vec<usize>> {
    let value = |s: &str| {
        s.parse().ok().or_else(|| {
            // Months count from 1, weekdays from 0.
            let named = names.iter().position(|n| n[..3].eq_ignore_ascii_case(s));
            named.map(|i| i + lo)
        })
    };
    let mut out = Vec::new();
    for part in text.split(',') {
        let (range, by) = match part.split_once('/') {
            Some((range, by)) => (range, by.parse().ok().filter(|by| *by > 0)?),
            None => (part, 1),
        };
        let (from, to) = if range == "*" {
            (lo, hi)
        } else if let Some((from, to)) = range.split_once('-') {
            (value(from)?, value(to)?)
        } else {
            // `5/15` runs from 5 to the end.
            let from = value(range)?;
            (from, if part.contains('/') { hi } else { from })
        };
        if from < lo || to > hi || from > to {
            return None;
        }
        out.extend((from..=to).step_by(by));
    }
    out.sort_unstable();
    out.dedup();
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    struct Cases {
        words: Vec<(String, Option<String>)>,
        next: Vec<(i64, String)>,
        common: Vec<(String, String)>,
    }

    /// The web app says the same (`schedule.test.ts`).
    #[test]
    fn a_schedule_reads_in_words_or_not_at_all() {
        let cases: Cases =
            serde_json::from_str(include_str!("../tests/fixtures/schedules.json")).unwrap();
        for (cron, words) in cases.words {
            assert_eq!(cron_words(&cron), words, "{cron:?}");
        }
        for (ms, words) in cases.next {
            assert_eq!(next_words(ms), words, "{ms}");
        }
        let common = COMMON.map(|c| (c.to_owned(), cron_words(c).unwrap()));
        assert_eq!(cases.common, common);
    }
}
