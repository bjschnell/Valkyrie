import { describe, expect, it } from "vitest";
import { sessionDock } from "./sessionDock";

describe("session dock (#268)", () => {
  it("leaves the whole pane to the terminal at desktop width", () => {
    // Clicked into, the terminal takes the keyboard itself: the message box,
    // its mic and the choice buttons would only shrink it.
    expect(sessionDock("terminal", true, false)).toEqual({ choices: false, keybar: false, composer: false });
  });

  it("keeps the message box and keys on a phone, the terminal's only way in", () => {
    expect(sessionDock("terminal", false, true)).toEqual({ choices: true, keybar: true, composer: true });
  });

  it("keeps the keys under a narrow window's terminal, mouse or not", () => {
    expect(sessionDock("terminal", false, false)).toEqual({ choices: true, keybar: true, composer: true });
  });

  it("keeps the message box in the chat, with the keys only on a touch screen (#721)", () => {
    expect(sessionDock("chat", true, false)).toEqual({ choices: true, keybar: false, composer: true });
    expect(sessionDock("chat", false, false)).toEqual({ choices: true, keybar: false, composer: true });
    expect(sessionDock("chat", false, true)).toEqual({ choices: true, keybar: true, composer: true });
  });
});
