// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "../../invoke";
import { SpacePanel } from "./SpacePanel";
import type { SpaceReport } from "./types";

vi.mock("../../invoke", () => ({ invoke: vi.fn(), reportFrontendWarning: vi.fn() }));

const report: SpaceReport = {
  shared: [{ key: "e:\w\datluma", name: "datluma", path: "E:\w\datluma", agents: ["claude", "antigravity"], sessions: ["claude:a", "antigravity:g"], lastActivity: 1_700_000_000, active: false, inUse: false, skipped: null,
    items: [{ id: "k|Build|target", kind: "build", label: "Rust 构建产物（target）", explain: "", path: "E:\w\datluma\target", bytes: 40 * 2 ** 30, files: 1, recommended: true, blocked: null }] }],
  sessions: [
    { id: "claude:a", agent: "claude", title: "交接文档", project: "datluma", shared: ["e:\w\datluma"], updatedAt: 1_700_000_000, inUse: false, recordBytes: 790 * 2 ** 20, imageBytes: 10 * 2 ** 20, images: 205, brainBytes: 0, archivable: true, items: [] },
    { id: "antigravity:g", agent: "antigravity", title: "重构方案", project: "datluma", shared: ["e:\w\datluma"], updatedAt: 1_700_000_000, inUse: false, recordBytes: 3 * 2 ** 20, imageBytes: 0, images: 0, brainBytes: 2 ** 20, archivable: false, items: [] },
  ],
  sharedTotal: 40 * 2 ** 30, ownTotal: 794 * 2 ** 20, agents: [], recommended: 40 * 2 ** 30, diskFree: null, scannedAt: 1_700_000_000,
  settings: { inactiveDays: 7, checkpointDays: 30, slim: false, slimDays: 30, auto: false, autoLastRun: 0, autoLastFreed: 0, autoLastError: "" },
};

let host: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.mocked(invoke).mockImplementation(async (command: string) => (command === "leftovers_scan" ? report : null));
  host = document.createElement("div"); document.body.append(host); root = createRoot(host);
  await act(async () => { root.render(<SpacePanel />); });
});

afterEach(() => { act(() => root.unmount()); host.remove(); });

describe("SpacePanel", () => {
  it("shows a project card and the session cards that use it, and ticking adds up once", async () => {
    expect(host.textContent).toContain("datluma");
    expect(host.textContent).toContain("交接文档");
    const box = host.querySelector<HTMLInputElement>("input[type=checkbox][aria-label=datluma]")!;
    await act(async () => { box.click(); });
    expect(host.textContent).toContain("已选 1 项");
  });

  it("clicking a session dims cards it does not use", async () => {
    const card = [...host.querySelectorAll<HTMLElement>(".sp-card")].find((c) => c.textContent?.includes("交接文档"))!;
    await act(async () => { card.click(); });
    // Its project stays lit; the other session on that project is not part of this one.
    expect(host.querySelectorAll(".sp-card.dim").length).toBe(1);
    expect(host.querySelector(".sp-card.on")).toBeTruthy();
  });

  it("shows an Antigravity session with sizes and no checkbox or actions", async () => {
    const card = [...host.querySelectorAll<HTMLElement>(".sp-card")].find((c) => c.textContent?.includes("重构方案"))!;
    expect(card.querySelector("input[type=checkbox]")).toBeNull();
    expect(card.textContent).toContain("仅供查看");
    expect(card.querySelector(".sp-more")).toBeNull();
  });
});
