import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const css = readFileSync(new URL("../styles.css", import.meta.url), "utf8");

/** The declarations of the first rule whose selector is exactly `sel`. */
function rule(sel: string): string | undefined {
  const esc = sel.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return css.match(new RegExp(`(?:^|\\})\\s*${esc}\\s*\\{([^}]*)\\}`, "m"))?.[1];
}

describe("the list beside a session on desktop (#195)", () => {
  // `.cards` was a grid with an auto track, so a card's unwrapped name sized the
  // track: on the 360px list the card ran past the column's edge, cutting off
  // its Open button and scrolling the list sideways.
  it("keeps cards to the column's width, whatever their names", () => {
    expect(rule(".cards")).toMatch(/grid-template-columns:\s*minmax\(0,\s*1fr\)/);
  });

  // Close sits under a session row for a swipe to uncover. A mouse can't swipe,
  // and a row's hover background is see-through, so Close showed through over
  // the row's text. It stays hidden until a swipe opens it (or one is under way).
  it("hides a session's Close button until the row is swiped", () => {
    const hidden = rule('.row-slot:not(:has(> .row.dragging)) > .row-close[aria-hidden="true"]');
    expect(hidden).toMatch(/visibility:\s*hidden/);
  });
});

describe("the section tabs' strip (#702)", () => {
  // It scrolls sideways, so it also clips what's drawn outside a tab: a focus ring
  // there lost its top and bottom.
  it("draws a tab's focus ring inside the tab", () => {
    expect(rule(".section-tabs")).toMatch(/overflow-x:\s*auto/);
    expect(rule(".section-tab:focus-visible")).toMatch(/outline-offset:\s*var\(--focus-ring-inset\)/);
  });
});

describe("the backlog's lane switcher on a 320px phone (#780)", () => {
  // Its four lanes were held on one line, 25px wider than the phone: the page
  // scrolled sideways and the tab bar stretched with it, History off screen.
  // Nothing is laid out here, so this checks the two rules that keep it in.
  it("trims the lanes' sides so they fit, and wraps when they still don't", () => {
    expect(rule(".seg")).toMatch(/flex-wrap:\s*wrap/);
    expect(rule(".seg.lane-switch")).not.toMatch(/flex-wrap:\s*nowrap/);
    expect(rule(".lane-switch .seg-item")).toMatch(/padding-inline:\s*var\(--space-1\)/);
  });
});

describe("the supervisor's step buttons on a 320px phone (#795)", () => {
  // Their labels were held on one line: "Ask its agent to merge the base in" ran
  // past its card's edge and was cut off. A row that wraps gives a long button a
  // line to itself, and its label wraps there when even that is too narrow.
  // Nothing is laid out here, so this checks the rules that let both happen.
  it("lets a label wrap inside the card", () => {
    expect(rule(".step-actions")).toMatch(/flex-wrap:\s*wrap/);
    expect(rule(".step-actions button") ?? "").not.toMatch(/white-space:\s*nowrap/);
  });
});
