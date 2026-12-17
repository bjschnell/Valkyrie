import type { Quota } from "../proto";
import { read } from "../lib/quota";
import { useApp } from "../store";

/** The plans' names as the meters say them. */
const WHO: Record<string, string> = { claude: "Claude", copilot: "Copilot" };

/** How much of each plan is used, a bar per window, so a long session isn't
 * started on the last few percent: Claude's, then other agents' (backlog #468).
 * Nothing for a plan until it has been read. `only` keeps one agent's plan, for
 * the launcher; `quiet` makes it a smaller, softer line, for the inbox and the
 * Start agents footer, where it isn't the point; the bars stay, so it reads the
 * same everywhere. */
export function QuotaMeter({ quiet = false, only }: { quiet?: boolean; only?: string } = {}) {
  const quota = useApp((s) => s.quota);
  const plans = useApp((s) => s.plans);
  const now = useApp((s) => s.now);
  const all: { plan: string; quota: Quota | null }[] = [{ plan: "claude", quota }, ...plans];
  const shown = all.filter(
    (p): p is { plan: string; quota: Quota } =>
      !!p.quota && p.quota.limits.length > 0 && (only === undefined || p.plan === only),
  );
  if (shown.length === 0) return null;
  return (
    <>
      {shown.map(({ plan, quota }) => {
        const who = WHO[plan] ?? plan;
        const { windows, stale } = read(quota, now);
        return (
          <section
            key={plan}
            className={`quota${quiet ? " quiet-quota" : ""}${stale ? " stale" : ""}`}
            aria-label={`${who} quota`}
          >
            <span className="quota-who">{who}</span>
            {windows.map((w) => (
              <div key={w.label} className={`quota-window quota-${w.level}`} title={w.resets ?? undefined}>
                <span className="quota-label">{w.label}</span>
                <span className="quota-bar" aria-hidden>
                  <span style={{ width: `${w.used}%` }} />
                </span>
                <span className="quota-used">{w.level === "reset" ? "reset" : `${w.used}%`}</span>
              </div>
            ))}
            {stale && <span className="quota-age">{stale}</span>}
          </section>
        );
      })}
    </>
  );
}
