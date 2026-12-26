// What a cell's style is in CSS.
import { expect, it } from "vitest";
import { BOLD, DIM, HIDDEN, INVERSE, ITALIC, STRIKEOUT, UNDERLINE, type Style } from "../proto";
import { cssColor, cssStyle } from "./screen";

const style = (s: object) => cssStyle(s as Style);

it("a color is the look's, the 256's or its own", () => {
  expect(cssColor(undefined)).toBeUndefined();
  expect(cssColor("default")).toBeUndefined();
  expect(cssColor({ rgb: [1, 2, 3] })).toBe("rgb(1,2,3)");
  expect(cssColor({ indexed: 9 })).toBe("var(--ansi-9)");
  expect([16, 21, 196, 231].map((indexed) => cssColor({ indexed }))).toEqual(["rgb(0,0,0)", "rgb(0,0,255)", "rgb(255,0,0)", "rgb(255,255,255)"]);
  expect([232, 255].map((indexed) => cssColor({ indexed }))).toEqual(["rgb(8,8,8)", "rgb(238,238,238)"]);
});

it("each flag is said, two lines together", () => {
  expect(style({ flags: 0 })).toEqual({});
  expect(cssStyle(undefined)).toBeUndefined();
  expect(style({ fg: { indexed: 1 }, bg: { indexed: 2 }, flags: BOLD | ITALIC })).toEqual({ color: "var(--ansi-1)", background: "var(--ansi-2)", fontWeight: 700, fontStyle: "italic" });
  expect(style({ flags: DIM | HIDDEN })).toEqual({ opacity: 0.6, visibility: "hidden" });
  expect(style({ flags: UNDERLINE | STRIKEOUT })).toEqual({ textDecoration: "underline line-through" });
});

it("inverse swaps them, the terminal's own standing in", () => {
  expect(style({ flags: INVERSE })).toEqual({ color: "var(--term-bg)", background: "var(--term-fg)" });
  expect(style({ fg: { indexed: 1 }, flags: INVERSE })).toEqual({ color: "var(--term-bg)", background: "var(--ansi-1)" });
});
