// @vitest-environment happy-dom
// Start on a feature (#538): the dialog that asks first. How its footer is laid
// out is in lib/fields.test.ts.
import { afterEach, describe, expect, it } from "vitest";
import type { Panel } from "../lib/flow";
import { closePage, openPage, screen } from "../screen.testkit";
import { item } from "../store.testkit";

afterEach(closePage);

describe("the Start dialog's footer", () => {
  // Agent, folder and both buttons don't fit one line at 390px. Start alone went
  // to the second, at the left, under the agent.
  it("wraps its two buttons as one, at the right", async () => {
    const page = await openPage({ size: "phone" });
    const root = item(1, { project: "/home/u/repos/api", title: "Checkout" });
    const panel = { kind: "feature", root, orchestrator: null, branches: [], finished: 0, unstarted: [] } as unknown as Panel;
    const { StartOrchestrator } = await import("./Flow");
    await page.show(<StartOrchestrator panel={panel} name={(i) => `#${i.number}`} onClose={() => {}} />);
    const pair = screen.getByRole("button", { name: "Start" }).parentElement!;
    expect(screen.getByRole("button", { name: "Keep driving" }).parentElement).toBe(pair);
    expect(pair.className).toBe("flow-start-do");
  });
});
