// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "../../invoke";
import { SpacePanel } from "./SpacePanel";
import type { SpaceReport } from "./types";

vi.mock("../../invoke", () => ({ invoke: vi.fn(), reportFrontendWarning: vi.fn() }));

const report: SpaceReport = {
  shared: [{ key: "e:/w/datluma", name: "datluma", path: "E:/w/datluma", agents: ["claude", "antigravity"], sessions: ["claude:a", "antigravity:g"], lastActivity: 1_700_000_000, active: false, inUse: false, skipped: null,
    items: [{ id: "k|Build|target", kind: "build", label: "Rust 构建产物（target）", explain: "", path: "E:/w/datluma\target", bytes: 40 * 2 ** 30, files: 1, recommended: true, blocked: null }] }],
  sessions: [
    { id: "claude:a", agent: "claude", title: "交接文档", project: "datluma", shared: ["e:/w/datluma"], updatedAt: 1_700_000_000, inUse: false, recordBytes: 790 * 2 ** 20, imageBytes: 10 * 2 ** 20, images: 205, brainBytes: 0, archivable: true, items: [] },
    { id: "antigravity:g", agent: "antigravity", title: "重构方案", project: "datluma", shared: ["e:/w/datluma"], updatedAt: 1_700_000_000, inUse: false, recordBytes: 3 * 2 ** 20, imageBytes: 0, images: 0, brainBytes: 2 ** 20, archivable: false, items: [] },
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

  it("ticks a card fully, shows it dashed when partly picked, and never auto-ticks releases", async () => {
    const withReleases: SpaceReport = { ...report, shared: [{ ...report.shared[0], items: [...report.shared[0].items,
      { id: "k|Releases|old", kind: "releases", label: "旧发布版本 v1", explain: "", path: "E:/w/datluma\rel", bytes: 2 ** 30, files: 1, recommended: false, blocked: null }] }] };
    vi.mocked(invoke).mockImplementation(async (command: string) => (command === "leftovers_scan" ? withReleases : null));
    await act(async () => { root.render(<SpacePanel key="again" />); });
    const box = () => host.querySelector<HTMLInputElement>("input[type=checkbox][aria-label=datluma]")!;
    await act(async () => { box().click(); });
    expect(box().checked).toBe(true);
    expect(host.textContent).toContain("已选 1 项");
    await act(async () => { box().click(); });
    expect(box().checked).toBe(false);
    expect(host.textContent).toContain("还没选");
  });

  it("marks a card in use yellow and a fully protected card with a lock, both unticked", async () => {
    const locked: SpaceReport = { ...report,
      shared: [
        { ...report.shared[0], key: "busy", name: "busy", inUse: true },
        { ...report.shared[0], key: "safe", name: "safe", items: [{ ...report.shared[0].items[0], id: "s|Build|t", blocked: "spaceAnalysis.cleanup.reason.protected" }] },
      ],
      sessions: [{ ...report.sessions[0], inUse: true }] };
    vi.mocked(invoke).mockImplementation(async (command: string) => (command === "leftovers_scan" ? locked : null));
    await act(async () => { root.render(<SpacePanel key="locks" />); });
    const card = (name: string) => [...host.querySelectorAll<HTMLElement>(".sp-card")].find((c) => c.querySelector("header b")?.textContent === name)!;
    expect(card("busy").classList.contains("inuse")).toBe(true);
    expect(card("busy").querySelector<HTMLInputElement>("input")!.disabled).toBe(true);
    expect(card("safe").querySelector(".ti-lock.sp-lock")).toBeTruthy();
    expect(card("safe").querySelector<HTMLInputElement>("input")!.disabled).toBe(true);
    expect(card("交接文档").classList.contains("inuse")).toBe(true);
  });

  it("drops a ticked item the next scan no longer lists", async () => {
    const box = host.querySelector<HTMLInputElement>("input[type=checkbox][aria-label=datluma]")!;
    await act(async () => { box.click(); });
    expect(host.textContent).toContain("已选 1 项");
    const gone: SpaceReport = { ...report, shared: [{ ...report.shared[0], items: [{ ...report.shared[0].items[0], id: "k|Build|other" }] }] };
    vi.mocked(invoke).mockImplementation(async (command: string) => (command === "leftovers_scan" ? gone : null));
    await act(async () => { host.querySelector<HTMLButtonElement>("button[aria-label=重新扫描]")!.click(); });
    expect(host.textContent).toContain("还没选");
  });

  it("ignores stale out-of-order scan and AI review responses", async () => {
    let resolveSlowScan!: (r: SpaceReport) => void;
    let resolveFastScan!: (r: SpaceReport) => void;
    let resolveStaleAi!: (v: unknown) => void;
    let scanCount = 0;

    const staleReport: SpaceReport = {
      ...report,
      shared: [{ ...report.shared[0], key: "stale", name: "stale-project" }],
    };
    const freshReport: SpaceReport = {
      ...report,
      shared: [{ ...report.shared[0], key: "fresh", name: "fresh-project" }],
    };

    vi.mocked(invoke).mockImplementation((command: string) => {
      if (command === "leftovers_scan") {
        scanCount += 1;
        if (scanCount === 1) return new Promise((r) => { resolveSlowScan = r; });
        return new Promise((r) => { resolveFastScan = r; });
      }
      if (command === "leftovers_ai_review") {
        return new Promise((r) => { resolveStaleAi = r; });
      }
      return Promise.resolve(null);
    });

    // Tick the item on the initial report, then start AI review (will stay pending)
    const box = host.querySelector<HTMLInputElement>("input[type=checkbox][aria-label=datluma]")!;
    await act(async () => { box.click(); });
    expect(host.textContent).toContain("已选 1 项");

    const aiBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("AI 分析"))!;
    await act(async () => { aiBtn.click(); });

    // Trigger two overlapping refresh scans before React disables the button
    const refreshBtn = host.querySelector<HTMLButtonElement>("button[aria-label=重新扫描]")!;
    await act(async () => {
      refreshBtn.click();
      refreshBtn.click();
    });

    // Newer scan resolves first
    await act(async () => { resolveFastScan(freshReport); });
    expect(host.textContent).toContain("fresh-project");

    // Stale scan and stale AI review resolve later — neither may overwrite the new report or unpick the new item
    await act(async () => {
      resolveSlowScan(staleReport);
      resolveStaleAi([{ id: "k|Build|target", keep: true, reason: "old" }]);
    });
    expect(host.textContent).toContain("fresh-project");
    expect(host.textContent).not.toContain("stale-project");
    expect(host.textContent).toContain("已选 1 项");
  });
});

