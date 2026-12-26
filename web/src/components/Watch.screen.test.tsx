// @vitest-environment happy-dom
// Watch's tiles: a question over the buttons that answer it (#594).
import { afterEach, describe, expect, it } from "vitest";
import { agent, closePage, openPage, screen, within, type Page } from "../screen.testkit";

const ASKS = "Which of the three storage layouts should the exporter write, given that the old one can't hold totals?";
const PROMPT = `☐ Layout\n\n${ASKS}\n\n❯ 1. Wide\n  2. Long\n`;
const summary = `${ASKS.slice(0, 40)}…`;

let page: Page;
/** Watch on one session that asks; `text` is its screen. */
async function open(text: string) {
  const status = { state: "needs_input", ask: "question", summary };
  page = await openPage();
  page.home.answers.list = { t: "sessions", sessions: [agent(1, { board: 1, status })] };
  page.home.answers.dump = { t: "text", text };
  await page.pass(5_000);
  const { Watch } = await import("./Watch");
  await page.show(<Watch />);
  await page.push(page.home, { t: "queue", items: [{ session: 1, name: "s1", status: agent(1, { status }).status }] });
  await page.pass(20);
}
const tile = () => screen.getByRole("region", { name: "s1" });

afterEach(closePage);

describe("a tile that waits on an answer", () => {
  it("shows the question whole, just over its buttons, and not again under its name", async () => {
    await open(PROMPT);
    const buttons = within(tile()).getByRole("button", { name: /Wide/ }).parentElement!;
    expect(buttons.previousElementSibling?.textContent).toBe(ASKS);
    expect(tile().textContent).not.toContain(summary);
  });

  it("keeps what the session said under its name with no question to show", async () => {
    await open("");
    expect(tile().textContent).toContain(summary);
  });
});
