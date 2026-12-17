//! The plan's quota on the home header (protocol 30): how much of each window is
//! used, so there's no starting a long session on the last few percent.

use crate::theme::Theme;
use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};
use valkyrie_proto::{Quota, QuotaLimit};

/// Past this the reading says how old it is: it's only as new as the last Claude
/// session to draw its status line.
const FRESH_MS: u64 = 5 * 60 * 1000;
/// From here a window's share is a warning, and from `FULL` it needs you.
const LOW: u8 = 75;
const FULL: u8 = 90;

/// A window's short name: `5h`, `wk`, `wk opus`, Copilot's `premium` and
/// `chat` (a month each), and Claude Code's own for the rest.
pub(crate) fn label(name: &str) -> String {
    match name {
        "five_hour" => "5h".into(),
        "seven_day" => "wk".into(),
        "premium_interactions" => "premium".into(),
        _ => match name.strip_prefix("seven_day_") {
            Some(rest) => format!("wk {}", rest.replace('_', " ")),
            None => name.replace('_', " "),
        },
    }
}

/// Cells in a window's bar.
const BAR: usize = 5;

/// ` claude 5h ▰▱▱▱▱ 26% · wk ▰▱▱▱▱ 10% `, a bar and the share per window, both
/// coloured by how full it is; a window past its reset says so rather than its old
/// share. Without `bars`, just the shares, for a strip with no room for them. `who`
/// names the plan.
pub(crate) fn line(who: &str, quota: &Quota, now_ms: u64, t: &Theme, bars: bool) -> Line<'static> {
    let at_ms = quota.at * 1000;
    let stale = now_ms.saturating_sub(at_ms) > FRESH_MS;
    let mut spans: Vec<Span> = vec![format!(" {who} ").fg(t.muted)];
    for (i, limit) in quota.limits.iter().enumerate() {
        if i > 0 {
            spans.push(" · ".fg(t.muted));
        }
        spans.push(format!("{} ", label(&limit.name)).fg(t.muted));
        let reset = limit.resets_at.is_some_and(|at| at * 1000 <= now_ms);
        if bars {
            spans.extend(bar(
                if reset { 0 } else { limit.used },
                level(limit, stale || reset, t),
                t,
            ));
            spans.push(" ".into());
        }
        spans.push(share(limit, reset, stale, t));
    }
    if stale {
        spans.push(format!(" · {} ago", crate::age(at_ms, now_ms)).fg(t.muted));
    }
    spans.push(" ".into());
    Line::from(spans)
}

/// A window's colour: done, then needs from `LOW` and blocked from `FULL`; muted
/// once the reading is old or the window has reset, like the web's meter.
fn level(limit: &QuotaLimit, quiet: bool, t: &Theme) -> Color {
    match limit.used {
        _ if quiet => t.muted,
        FULL.. => t.blocked,
        LOW.. => t.needs,
        _ => t.done,
    }
}

/// `▰▰▱▱▱`: the share in fifths, rounded, the filled cells in the window's colour
/// and the rest in the border's, a track like the web's.
fn bar(used: u8, color: Color, t: &Theme) -> [Span<'static>; 2] {
    let filled = ((usize::from(used.min(100)) * BAR + 50) / 100).min(BAR);
    [
        "▰".repeat(filled).fg(color),
        "▱".repeat(BAR - filled).fg(t.border),
    ]
}

fn share(limit: &QuotaLimit, reset: bool, stale: bool, t: &Theme) -> Span<'static> {
    if reset {
        return "reset".fg(t.muted);
    }
    let text = format!("{}%", limit.used);
    if stale {
        return text.fg(t.muted);
    }
    match limit.used {
        FULL.. => text.fg(t.blocked).bold(),
        LOW.. => text.fg(t.needs).bold(),
        _ => text.fg(t.fg),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quota(at: u64, five: u8, resets: u64) -> Quota {
        Quota {
            at,
            limits: vec![
                QuotaLimit {
                    name: "five_hour".into(),
                    used: five,
                    resets_at: Some(resets),
                },
                QuotaLimit {
                    name: "seven_day_opus".into(),
                    used: 10,
                    resets_at: None,
                },
            ],
        }
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn says_each_windows_share_and_colours_a_full_one() {
        let t = crate::theme::THEMES[0];
        let line = line("claude", &quota(1000, 92, 5000), 1_060_000, t, true);
        assert_eq!(text(&line), " claude 5h ▰▰▰▰▰ 92% · wk opus ▰▱▱▱▱ 10% ");
        let five = line.spans.iter().find(|s| s.content == "92%").unwrap();
        assert_eq!(five.style.fg, Some(t.blocked));
        let full = line.spans.iter().find(|s| s.content == "▰▰▰▰▰").unwrap();
        assert_eq!(full.style.fg, Some(t.blocked));
        let opus = line.spans.iter().find(|s| s.content == "▰").unwrap();
        assert_eq!(opus.style.fg, Some(t.done));
    }

    #[test]
    fn without_bars_it_is_just_the_shares() {
        let t = crate::theme::THEMES[0];
        let line = line("claude", &quota(1000, 92, 5000), 1_060_000, t, false);
        assert_eq!(text(&line), " claude 5h 92% · wk opus 10% ");
    }

    #[test]
    fn an_old_reading_says_its_age_and_a_passed_reset_says_reset() {
        let t = crate::theme::THEMES[0];
        // Read at 1000 s, looked at an hour on, the five-hour window reset at 2000 s.
        let line = line("claude", &quota(1000, 92, 2000), 4_600_000, t, true);
        assert_eq!(
            text(&line),
            " claude 5h ▱▱▱▱▱ reset · wk opus ▰▱▱▱▱ 10% · 1h ago "
        );
        let opus = line.spans.iter().find(|s| s.content == "▰").unwrap();
        assert_eq!(opus.style.fg, Some(t.muted));
    }

    #[test]
    fn labels_are_short() {
        assert_eq!(label("five_hour"), "5h");
        assert_eq!(label("seven_day"), "wk");
        assert_eq!(label("seven_day_oauth_apps"), "wk oauth apps");
        assert_eq!(label("daily"), "daily");
        assert_eq!(label("premium_interactions"), "premium");
        assert_eq!(label("chat"), "chat");
    }

    #[test]
    fn another_plan_says_whose_it_is() {
        let t = crate::theme::THEMES[0];
        let copilot = Quota {
            at: 1000,
            limits: vec![QuotaLimit {
                name: "premium_interactions".into(),
                used: 40,
                resets_at: Some(9_000_000),
            }],
        };
        let line = line("copilot", &copilot, 1_060_000, t, false);
        assert_eq!(text(&line), " copilot premium 40% ");
    }
}
