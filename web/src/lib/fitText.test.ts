import { describe, expect, it } from "vitest";
import { fitText } from "./fitText";

/** A text box with a 1 px border whose text and padding are `text` px tall. */
const box = (text: number) => ({ style: {}, scrollHeight: text, clientHeight: 40, offsetHeight: 42 }) as unknown as HTMLTextAreaElement;

describe("fitText (#729)", () => {
  it("counts the border, and shows no scroll bar while the text fits", () => {
    const el = box(62);
    fitText(el, 160);
    expect(el.style).toMatchObject({ height: "64px", overflowY: "hidden" });
  });

  it("stops at the cap and scrolls from there", () => {
    const el = box(159);
    fitText(el, 160);
    expect(el.style).toMatchObject({ height: "160px", overflowY: "auto" });
  });

  it("keeps its least height, and fits past it (#739)", () => {
    const short = box(40);
    fitText(short, 320, 120);
    expect(short.style).toMatchObject({ height: "120px", overflowY: "hidden" });
    const long = box(200);
    fitText(long, 320, 120);
    expect(long.style).toMatchObject({ height: "202px", overflowY: "hidden" });
  });
});
