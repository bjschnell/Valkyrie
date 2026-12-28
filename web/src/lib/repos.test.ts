import { describe, expect, it } from "vitest";
import type { RepoList } from "../proto";
import { addedRepo, isKnown, isScanned, profileFor, repoChoices, steeringFor } from "./repos";

const list = (...paths: string[]): RepoList => ({
  repos: paths.map((path) => ({ path, label: path, added: true })),
  folders: [{ path: "/h/repos", label: "~/repos" }],
  hidden: [],
});

describe("repoChoices", () => {
  it("names repos by folder, sorted", () => {
    expect(repoChoices(list("/r/tool", "/r/app"))).toEqual([
      { repo: "/r/app", label: "app" },
      { repo: "/r/tool", label: "tool" },
    ]);
  });

  it("names two repos with one name by their paths", () => {
    expect(repoChoices(list("/a/app", "/b/app")).map((c) => c.label)).toEqual(["/a/app", "/b/app"]);
  });

  it("keeps the picked one offered", () => {
    expect(repoChoices(list("/r/app"), "/x/gone").map((c) => c.repo)).toEqual(["/r/app", "/x/gone"]);
    expect(repoChoices(null, "/r/app")).toHaveLength(1);
    expect(repoChoices(list("/r/app"), "/r/app")).toHaveLength(1);
  });

  it("knows scanned folders and known repos", () => {
    expect(isScanned(list(), "/h/repos")).toBe(true);
    expect(isKnown(list("/r/app"), "/r/app")).toBe(true);
    expect(isKnown(null, "/r/app")).toBe(false);
  });
});

describe("addedRepo", () => {
  it("finds the repo an add gave, though it reads otherwise", () => {
    const before = list("/r/app");
    const after: RepoList = { ...before, repos: [...before.repos, { path: "/r/main", label: "~/main", added: true }] };
    expect(addedRepo(before, after, "~/main-feat")).toBe("/r/main");
    // Added already: it reads as typed.
    expect(addedRepo(after, after, "~/main")).toBe("/r/main");
    expect(addedRepo(after, after, "~/nope")).toBeNull();
  });
});

describe("profileFor", () => {
  const withProfiles: RepoList = {
    ...list(),
    profiles: [
      { path: "/h/assistant", label: "~/assistant", profile: "none" },
      { path: "/h/assistant/notes", label: "~/assistant/notes", profile: "full" },
      { path: "/h/repos/app", label: "~/repos/app", profile: "lean" },
    ],
  };

  it("takes the deepest folder that holds it, else full", () => {
    expect(profileFor(withProfiles, "/h/assistant")).toBe("none");
    expect(profileFor(withProfiles, "/h/assistant/x")).toBe("none");
    expect(profileFor(withProfiles, "/h/assistant/notes/y")).toBe("full");
    expect(profileFor(withProfiles, "/h/repos/app")).toBe("lean");
    expect(profileFor(withProfiles, "/h/repos/application")).toBe("full");
    expect(profileFor(list(), "/h/assistant")).toBe("full");
    expect(profileFor(null, "/h")).toBe("full");
  });
});

describe("steeringFor", () => {
  const lean: RepoList = {
    ...list(),
    profiles: [{ path: "/h/repos/x", label: "~/repos/x", profile: "lean" }],
  };

  // Backlog #474: the daemon gives a worktree its main checkout's profile.
  it("shows a worktree its main checkout's profile, and where it's from", () => {
    expect(steeringFor(lean, "/h/repos/x-feat", "/h/repos/x")).toEqual({ profile: "lean", from: "~/repos/x" });
    expect(steeringFor(lean, "/h/repos/x-feat/src", "/h/repos/x")).toEqual({ profile: "lean", from: "~/repos/x" });
  });

  it("says nothing of where it's from when the folder's own path reaches it", () => {
    expect(steeringFor(lean, "/h/repos/x")).toEqual({ profile: "lean", from: null });
    expect(steeringFor(lean, "/h/repos/x/src", null)).toEqual({ profile: "lean", from: null });
    expect(steeringFor(lean, "/h/repos/y")).toEqual({ profile: "full", from: null });
  });

  it("takes the deepest folder that holds either path, as the daemon does", () => {
    const both: RepoList = {
      ...list(),
      profiles: [
        { path: "/h/repos/x", label: "~/repos/x", profile: "lean" },
        { path: "/h/trees", label: "~/trees", profile: "none" },
        { path: "/h/trees/x-feat", label: "~/trees/x-feat", profile: "full" },
      ],
    };
    expect(steeringFor(both, "/h/trees/x-feat", "/h/repos/x")).toEqual({ profile: "full", from: null });
    // The main checkout is deeper than ~/trees, so it wins.
    expect(steeringFor(both, "/h/trees/x-other", "/h/repos/x")).toEqual({ profile: "lean", from: "~/repos/x" });
    expect(steeringFor(both, "/h/trees/y")).toEqual({ profile: "none", from: null });
  });

  // Backlog #515: the worktree's own setting is what the daemon goes by.
  it.each(["/h/repos/x-feat", "/h/repos/a", "/h/trees/deep/x", "/h/x-feat"])("takes %s's own over its main checkout's", (tree) => {
    const own: RepoList = {
      ...list(),
      profiles: [
        { path: "/h/repos/x", label: "~/repos/x", profile: "lean" },
        { path: tree, label: tree, profile: "full" },
      ],
    };
    expect(steeringFor(own, tree, "/h/repos/x", tree)).toEqual({ profile: "full", from: null });
    expect(steeringFor(own, `${tree}/src`, "/h/repos/x", tree)).toEqual({ profile: "full", from: null });
  });
});
