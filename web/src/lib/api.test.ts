import { afterEach, describe, expect, it, vi } from "vitest";
import { getJson, hostPath, upload } from "./api";
import { HOME, tokenKey } from "./fleet";

/** A fetch that records each call and answers `status` with `body`. */
function stubFetch(status: number, body: string) {
  const calls: { url: string; init: RequestInit }[] = [];
  vi.stubGlobal("fetch", async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    return new Response(body, { status });
  });
  return calls;
}

function stubTokens(tokens: Record<string, string>) {
  vi.stubGlobal("localStorage", { getItem: (k: string) => tokens[k] ?? null });
}

afterEach(() => vi.unstubAllGlobals());

describe("another host's HTTP API (#494)", () => {
  it("goes through the home server's /hosts/{name}", () => {
    expect(hostPath(HOME, "/api/review/3")).toBe("/api/review/3");
    expect(hostPath("box", "/api/review/3")).toBe("/hosts/box/api/review/3");
  });

  it("sends home's token as the bearer and the far one in its own header", async () => {
    stubTokens({ [tokenKey("box")]: "far" });
    const calls = stubFetch(200, '{"files":[]}');
    await getJson("home", "/api/review/3", "box");
    const headers = calls[0].init.headers as Record<string, string>;
    expect(calls[0].url).toBe("/hosts/box/api/review/3");
    expect(headers.Authorization).toBe("Bearer home");
    expect(headers["X-Valk-Host-Token"]).toBe("far");
  });

  it("sends no far token to home", async () => {
    stubTokens({ [tokenKey("box")]: "far" });
    const calls = stubFetch(200, '{"path":"/p/a.png"}');
    expect(await upload("home", new File(["x"], "a b.png"))).toBe("/p/a.png");
    expect(calls[0].url).toBe("/api/upload?name=a%20b.png");
    expect((calls[0].init.headers as Record<string, string>)["X-Valk-Host-Token"]).toBeUndefined();
  });

  it("says to pair with a host it holds no token for, or one that refuses it", async () => {
    stubTokens({});
    stubFetch(200, "{}");
    await expect(getJson("home", "/api/review/3", "box")).rejects.toThrow("pair with box first");
    stubTokens({ [tokenKey("box")]: "stale" });
    stubFetch(401, "pair this device first");
    await expect(upload("home", new File(["x"], "a.png"), "box")).rejects.toThrow("pair with box again");
  });
});
