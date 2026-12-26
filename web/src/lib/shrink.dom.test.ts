// @vitest-environment happy-dom
// Making a photo small enough to send, with the browser's decoder and canvas faked.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MAX_EDGE, SHRINK_ABOVE_BYTES, shrinkImage } from "./shrink";

const closed = vi.fn();
const drawn = vi.fn();
let decoded: { width: number; height: number } | Error;
let jpeg: Blob | null;
const file = (name: string, type: string, size = 10) => new File([new Uint8Array(size)], name, { type, lastModified: 5 });

beforeEach(() => {
  decoded = { width: 100, height: 50 };
  jpeg = new Blob(["j"], { type: "image/jpeg" });
  vi.stubGlobal("createImageBitmap", async () => {
    if (decoded instanceof Error) throw decoded;
    return { ...decoded, close: closed };
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ fillRect: () => {}, drawImage: drawn } as never);
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((done) => done(jpeg));
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  closed.mockClear();
  drawn.mockClear();
});

it("sends a small picture the agents attach as it is", async () => {
  const f = file("a.png", "image/png");
  expect(await shrinkImage(f)).toBe(f);
  expect(closed).toHaveBeenCalledTimes(1);
});

it("makes a wide one a JPEG that fits", async () => {
  decoded = { width: MAX_EDGE * 2, height: 1000 };
  const out = await shrinkImage(file("a.png", "image/png"));
  expect([out.name, out.type, out.lastModified]).toEqual(["a.jpg", "image/jpeg", 5]);
  expect(drawn.mock.calls[0].slice(1)).toEqual([0, 0, MAX_EDGE, 500]);
  expect(closed).toHaveBeenCalledTimes(1);
});

it("makes a heavy one a JPEG, unless that's no smaller", async () => {
  const heavy = file("a.jpg", "image/jpeg", SHRINK_ABOVE_BYTES + 1);
  expect((await shrinkImage(heavy)).size).toBe(1);
  jpeg = new Blob([new Uint8Array(SHRINK_ABOVE_BYTES + 2)]);
  expect(await shrinkImage(heavy)).toBe(heavy);
});

it("always turns a format the agents can't attach into a JPEG, bigger or not", async () => {
  jpeg = new Blob(["bigger than it was"]);
  expect((await shrinkImage(file("a.HEIC", "", 2))).name).toBe("a.jpg");
});

it("sends the file as it is when it can't", async () => {
  const f = file("a.heic", "image/heic");
  decoded = new Error("no decoder");
  expect(await shrinkImage(f)).toBe(f);
  decoded = { width: 1, height: 1 };
  jpeg = null;
  expect(await shrinkImage(f)).toBe(f);
  vi.mocked(HTMLCanvasElement.prototype.getContext).mockReturnValue(null);
  expect(await shrinkImage(f)).toBe(f);
  vi.mocked(HTMLCanvasElement.prototype.getContext).mockImplementation(() => {
    throw new Error("too big");
  });
  expect(await shrinkImage(f)).toBe(f);
  expect(closed).toHaveBeenCalledTimes(3);
});
