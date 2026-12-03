import { listen } from "@tauri-apps/api/event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { invoke } from "../../invoke";
import {
  canSelectSafety, compactCleanupSelection, defaultSelectedNodeIds, loadCleanupCandidates, prepareCleanupPlan,
  selectionWithNodes, startCleanup, toggleCleanupNode,
} from "./cleanupStore";
import type { DirectoryNode } from "./types";

vi.mock("../../invoke", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
const invokeMock = vi.mocked(invoke);
const listenMock = vi.mocked(listen);

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

// Loads one safe candidate for a fresh scan and prepares a plan for it.
async function preparedPlan(scanTaskId: string, nodeId: string) {
  invokeMock.mockImplementation(async (command) => {
    if (command === "space_cleanup_candidates") return [node(nodeId, "safe")];
    if (command === "space_cleanup_plan") return { planId: `plan-${scanTaskId}`, items: [{ nodeId }] };
    throw new Error(`unexpected ${command}`);
  });
  await loadCleanupCandidates(scanTaskId);
  await prepareCleanupPlan();
}

afterEach(() => {
  invokeMock.mockReset();
  listenMock.mockReset();
  vi.unstubAllGlobals();
});

function node(nodeId: string, safety: string): DirectoryNode {
  return { nodeId, parentId: null, name: nodeId, path: nodeId, allocatedBytes: 1, logicalBytes: 1, childCount: 0, safety, projectId: null, impactKey: null, cleanupKind: null };
}

describe("cleanup selection", () => {
  it("preselects only safe candidates", () => {
    expect([...defaultSelectedNodeIds([
      node("safe", "safe"), node("build", "rebuildable"), node("confirm", "needsConfirmation"), node("view", "viewOnly"),
    ])]).toEqual(["safe"]);
  });

  it("keeps view-only rows disabled", () => {
    expect(canSelectSafety("viewOnly")).toBe(false);
    expect(canSelectSafety("safe")).toBe(true);
    expect(canSelectSafety("rebuildable")).toBe(true);
    expect(canSelectSafety("needsConfirmation")).toBe(true);
  });

  it("selects or clears only selectable nodes in the requested category", () => {
    const category = [node("one", "safe"), node("two", "rebuildable"), node("view", "viewOnly")];
    const selected = selectionWithNodes(new Set(["outside"]), category, true);
    expect([...selected]).toEqual(["outside", "one", "two"]);
    expect([...selectionWithNodes(selected, category, false)]).toEqual(["outside"]);
  });
});

describe("cleanup preparation", () => {
  it("keeps only the parent when selected cleanup paths overlap", () => {
    const parent = { ...node("parent", "rebuildable"), path: String.raw`D:\project\target` };
    const child = { ...node("child", "rebuildable"), path: String.raw`D:\project\target\debug` };
    const sibling = { ...node("sibling", "safe"), path: String.raw`D:\project\node_modules` };
    expect(compactCleanupSelection([child, sibling, parent], new Set(["child", "sibling", "parent"])))
      .toEqual(["parent", "sibling"]);
  });
});

describe("cleanup store races", () => {
  it("starts one cleanup and one listener when start is clicked twice", async () => {
    await preparedPlan("scan-double", "x");
    const listening = deferred<() => void>();
    listenMock.mockReturnValue(listening.promise);
    invokeMock.mockImplementation(async (command) => {
      if (command === "space_cleanup_start") return "task-1";
      if (command === "space_cleanup_status") return { taskId: "task-1", planId: "plan-scan-double", state: "completed" };
      if (command === "space_cleanup_result") return {};
      throw new Error(`unexpected ${command}`);
    });
    const first = startCleanup();
    const second = startCleanup();
    listening.resolve(() => {});
    await Promise.all([first, second]);
    expect(listenMock).toHaveBeenCalledTimes(1);
    expect(invokeMock.mock.calls.filter(([command]) => command === "space_cleanup_start")).toHaveLength(1);
  });

  it("keeps the selection while the cleanup is still queued", async () => {
    await preparedPlan("scan-queued", "x");
    listenMock.mockResolvedValue(() => {});
    vi.stubGlobal("window", { setTimeout: (done: () => void) => setTimeout(done, 0) });
    let polls = 0;
    invokeMock.mockImplementation(async (command) => {
      if (command === "space_cleanup_start") return "task-2";
      if (command === "space_cleanup_status") {
        polls += 1;
        if (polls === 1) return { taskId: "task-2", planId: "plan-scan-queued", state: "queued" };
        throw new Error("status lost");
      }
      if (command === "space_cleanup_plan") return { planId: "plan-again", items: [{ nodeId: "x" }] };
      throw new Error(`unexpected ${command}`);
    });
    await expect(startCleanup()).rejects.toThrow("status lost");
    toggleCleanupNode(node("x", "safe"));
    await prepareCleanupPlan();
    expect(invokeMock).toHaveBeenLastCalledWith("space_cleanup_plan", { scanTaskId: "scan-queued", nodeIds: ["x"] });
  });

  it("drops candidates that arrive after a newer scan's candidates", async () => {
    const scanA = deferred<DirectoryNode[]>();
    const scanB = deferred<DirectoryNode[]>();
    invokeMock.mockImplementation((command, args) => {
      if (command === "space_cleanup_candidates") {
        return (args as { taskId: string }).taskId === "scan-a" ? scanA.promise : scanB.promise;
      }
      if (command === "space_cleanup_plan") return Promise.resolve({ planId: "plan-b", items: [] });
      throw new Error(`unexpected ${command}`);
    });
    const loadA = loadCleanupCandidates("scan-a");
    const loadB = loadCleanupCandidates("scan-b");
    scanB.resolve([node("b", "safe")]);
    await loadB;
    scanA.resolve([node("a", "safe")]);
    await loadA;
    await prepareCleanupPlan();
    expect(invokeMock).toHaveBeenLastCalledWith("space_cleanup_plan", { scanTaskId: "scan-b", nodeIds: ["b"] });
  });
});
