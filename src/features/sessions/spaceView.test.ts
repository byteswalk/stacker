import { describe, expect, it } from "vitest";
import { cardTicks, parentOf, related, selectedBytes } from "./spaceView";
import type { LeftoverItem, SpaceReport } from "./types";

const item = (id: string, kind: LeftoverItem["kind"], bytes: number, recommended = true, blocked: string | null = null): LeftoverItem =>
  ({ id, kind, label: id, explain: "", path: id, bytes, files: 1, recommended, blocked });

const shared = item("p|Build|target", "build", 100);
const report = {
  shared: [
    { key: "p", name: "p", path: "p", agents: ["claude"], sessions: ["s1", "s2"], lastActivity: 0, active: false, inUse: false, skipped: null,
      items: [shared, item("p|Stale|target:stale", "stale", 30), item("p|Releases|r", "releases", 10, false)] },
    { key: "q", name: "q", path: "q", agents: ["codex"], sessions: ["s3"], lastActivity: 0, active: false, inUse: false, skipped: null, items: [shared] },
  ],
  sessions: [
    { id: "s1", agent: "claude", title: "", project: "p", shared: ["p"], updatedAt: 0, inUse: false, recordBytes: 5, imageBytes: 2, images: 1, brainBytes: 0, archivable: true, items: [item("s1|Images|images", "images", 2)] },
    { id: "s2", agent: "codex", title: "", project: "p", shared: ["p"], updatedAt: 0, inUse: false, recordBytes: 5, imageBytes: 0, images: 0, brainBytes: 0, archivable: true, items: [] },
    { id: "s3", agent: "codex", title: "", project: "q", shared: ["q"], updatedAt: 0, inUse: false, recordBytes: 5, imageBytes: 0, images: 0, brainBytes: 0, archivable: true, items: [] },
  ],
} as unknown as SpaceReport;

describe("related", () => {
  it("a session lights up the projects it used", () => {
    expect([...related(report, "session:s1")].sort()).toEqual(["session:s1", "shared:p"]);
  });
  it("a project lights up every session that used it", () => {
    expect([...related(report, "shared:p")].sort()).toEqual(["session:s1", "session:s2", "shared:p"]);
  });
});

describe("cardTicks", () => {
  it("takes recommended unblocked items and leaves releases and AI-kept ones", () => {
    const items = [item("a", "build", 1), item("b", "releases", 1, false), item("c", "build", 1, true, "会话正在进行"), item("d", "build", 1)];
    expect(cardTicks(items, [{ id: "d", keep: true, note: "唯一的发布包" }])).toEqual(["a"]);
  });
  it("a duplicate verdict id with any keep=true still holds the item back", () => {
    const items = [item("d", "build", 1)];
    expect(cardTicks(items, [{ id: "d", keep: false, note: "" }, { id: "d", keep: true, note: "" }])).toEqual([]);
    expect(cardTicks(items, [{ id: "d", keep: true, note: "" }, { id: "d", keep: false, note: "" }])).toEqual([]);
  });
});

describe("parentOf", () => {
  it("maps stale and incremental parts to their build", () => {
    expect(parentOf("p|Stale|target:stale")).toBe("p|Build|target");
    expect(parentOf("p|Incremental|target:incremental")).toBe("p|Build|target");
    expect(parentOf("p|Build|target")).toBeNull();
  });
});

describe("selectedBytes", () => {
  it("counts a build once and not its stale part", () => {
    expect(selectedBytes(report, new Set(["p|Build|target", "p|Stale|target:stale", "s1|Images|images"]))).toBe(102);
  });
  it("counts a stale part on its own when the build is not ticked", () => {
    expect(selectedBytes(report, new Set(["p|Stale|target:stale"]))).toBe(30);
  });
  it("counts an item listed under several projects once", () => {
    expect(selectedBytes(report, new Set(["p|Build|target"]))).toBe(100);
  });
});
