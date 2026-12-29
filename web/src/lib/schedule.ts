// A job's cron line and next fire in words (#689), for its row: "Every day at
// 03:00", "next in 10 h". The TUI's `valkyrie_proto::schedule` says the same,
// from the same cases (schedules.json).

const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

const SHORT: Record<string, string> = {
  "@hourly": "0 * * * *",
  "@daily": "0 0 * * *",
  "@midnight": "0 0 * * *",
  "@weekly": "0 0 * * 0",
  "@monthly": "0 0 1 * *",
  "@yearly": "0 0 1 1 *",
  "@annually": "0 0 1 1 *",
};

/** The most times, weekdays or dates a line names before it's easier read as cron. */
const MOST = 3;

/** The times a job's form offers, each of which `cronWords` can say (#724); any
 * other is typed as a cron line. */
export const COMMON = ["0 * * * *", "0 3 * * *", "0 7 * * *", "0 7 * * 1-5", "0 18 * * 1-5", "0 9 * * 1", "0 9 1 * *"];

/** When cron line `cron` fires, in words. Null when it can't be put simply and
 * exactly, or isn't a cron line: show the line itself. */
export function cronWords(cron: string): string | null {
  const line = cron.trim();
  const fields = (SHORT[line] ?? line).split(/\s+/);
  if (fields.length !== 5) return null;
  const [, , date, , weekday] = fields;
  const minutes = values(fields[0], 0, 59);
  const hours = values(fields[1], 0, 23);
  const dates = values(date, 1, 31);
  const months = values(fields[3], 1, 12, MONTHS);
  const week = values(weekday, 0, 7, WEEKDAYS);
  if (!minutes || !hours || !dates || !months || !week) return null;
  // Sunday is 0 or 7.
  const weekdays = ordered(week.map((d) => d % 7));

  const anyDate = date.startsWith("*");
  const anyWeekday = weekday.startsWith("*");
  // Given both, cron fires on a day matching either: easy to misread.
  if (!anyDate && !anyWeekday) return null;
  if ((anyWeekday && weekdays.length < 7) || (anyDate && dates.length < 31)) return null;
  const days = anyDate ? weekdayWords(weekdays, months) : dateWords(dates, months);
  if (days === null) return null;

  const every = interval(minutes, hours);
  if (every) return days ? `${days}, every ${every}` : `Every ${every}`;
  if (minutes.length * hours.length > MOST) return null;
  const times = hours.flatMap((h) => minutes.map((m) => `${two(h)}:${two(m)}`));
  return `${days || "Every day"} at ${listed(times)}`;
}

/** When a job fires next, `ms` from now: "next in 10 h". To the nearest unit. */
export function nextWords(ms: number): string {
  if (ms <= 0) return "due now";
  const minutes = Math.round(ms / 60_000);
  if (minutes < 1) return "next in <1 min";
  if (minutes < 60) return `next in ${minutes} min`;
  const hours = Math.round(minutes / 60);
  if (hours < 24) return `next in ${hours} h`;
  const days = Math.round(hours / 24);
  return days === 1 ? "next in 1 day" : `next in ${days} days`;
}

const two = (n: number) => String(n).padStart(2, "0");
const ordered = (ns: number[]) => [...new Set(ns)].sort((a, b) => a - b);

/** "15 minutes", "hour at :05": a line that fires evenly around the clock. */
function interval(minutes: number[], hours: number[]): string | null {
  const h = step(hours, 24);
  if (h === null) return null;
  if (minutes.length === 1) return (h === 1 ? "hour" : `${h} hours`) + (minutes[0] ? ` at :${two(minutes[0])}` : "");
  const m = h === 1 ? step(minutes, 60) : null;
  return m === null ? null : m === 1 ? "minute" : `${m} minutes`;
}

/** How far apart `ns` are, if they go evenly from 0 and around `len`. */
function step(ns: number[], len: number): number | null {
  const by = ns[1];
  return by !== undefined && ns.length * by === len && ns.every((n, i) => n === i * by) ? by : null;
}

/** The weekdays, "" for every day. */
function weekdayWords(days: number[], months: number[]): string | null {
  if (months.length < 12) return null;
  if (days.length === 7) return "";
  const key = days.join();
  if (key === "1,2,3,4,5") return "Weekdays";
  if (key === "0,6") return "Weekends";
  if (days.length > MOST) return null;
  // The week starts on Monday.
  return listed([...days].sort((a, b) => ((a + 6) % 7) - ((b + 6) % 7)).map((d) => `${WEEKDAYS[d]}s`));
}

/** The days of the month, "" for every day. Not one some months skip. */
function dateWords(dates: number[], months: number[]): string | null {
  if (dates.length === 31 && months.length === 12) return "";
  if (dates.length > MOST || dates.some((d) => d > 28)) return null;
  if (months.length === 12) return `The ${listed(dates.map(ordinal))} of every month`;
  return dates.length === 1 && months.length === 1 ? `Every year on ${dates[0]} ${MONTHS[months[0] - 1]}` : null;
}

/** "a", "a and b", "a, b and c". */
const listed = (words: string[]) => (words.length < 2 ? words.join() : `${words.slice(0, -1).join(", ")} and ${words.at(-1)}`);

const ordinal = (n: number) => `${n}${n > 3 && n < 21 ? "th" : (["", "st", "nd", "rd"][n % 10] ?? "th")}`;

/** One field's values in order, read as the daemon's `cron.rs` does; `names` may
 * be given by their first three letters. */
function values(text: string, lo: number, hi: number, names: string[] = []): number[] | null {
  const value = (s: string) => {
    if (/^\d+$/.test(s)) return Number(s);
    const i = names.findIndex((n) => n.slice(0, 3).toLowerCase() === s.toLowerCase());
    // Months count from 1, weekdays from 0.
    return i < 0 ? NaN : i + lo;
  };
  const out: number[] = [];
  for (const part of text.split(",")) {
    const m = /^([^/]*)(?:\/(\d+))?$/.exec(part);
    const by = Number(m?.[2] ?? 1);
    if (!m || by === 0) return null;
    const ends = m[1].split("-");
    if (ends.length > 2) return null;
    const from = m[1] === "*" ? lo : value(ends[0]);
    // `5/15` runs from 5 to the end.
    const to = m[1] === "*" || (ends.length === 1 && m[2]) ? hi : value(ends.at(-1)!);
    if (!(from >= lo && to <= hi && from <= to)) return null;
    for (let v = from; v <= to; v += by) out.push(v);
  }
  return ordered(out);
}
