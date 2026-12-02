import { describe, expect, it, vi } from "vitest";
import { createScanSessions, scanSessionKey, type SpaceScanAdapter } from "./store";
import type { ScanProgress, ScanRequest } from "./types";
import { targetLabel } from "./components/ScanSessions";

function progress(taskId: string, state: ScanProgress["state"]): ScanProgress {
  return {
    taskId, state, scannedFiles: 0, scannedDirectories: 0, accountedBytes: 0,
    skippedPaths: 0, elapsedMs: 0, currentPath: null,
  };
}

/** A backend that hands out a new task per start and reports each as running until told. */
function backend(fail?: (request: ScanRequest) => boolean) {
  let next = 0;
  const states = new Map<string, ScanProgress["state"]>();
  const listeners: ((value: ScanProgress) => void)[] = [];
  const adapter: SpaceScanAdapter = {
    start: vi.fn(async (request: ScanRequest) => {
      if (fail?.(request)) throw new Error("Administrator approval was cancelled.");
      const id = `scan-${++next}`;
      states.set(id, "running");
      return id;
    }),
    status: vi.fn(async (taskId: string) => progress(taskId, states.get(taskId) ?? "running")),
    cancel: vi.fn(async (taskId: string) => { states.set(taskId, "cancelled"); }),
    quickResult: vi.fn(async (taskId: string) => ({
      taskId, completed: true, totalBytes: 0, safelyReleasableBytes: 0, items: [],
      errors: { accessDenied: 0, vanished: 0, invalidTarget: 0, other: 0 },
    })),
    listenProgress: vi.fn(async (listener) => { listeners.push(listener); return () => undefined; }),
  };
  return {
    adapter,
    finish(taskId: string) {
      states.set(taskId, "completed");
      listeners.forEach((listener) => listener(progress(taskId, "completed")));
    },
  };
}

const drive = (root: string): ScanRequest => ({ mode: "directories", targets: [root] });
const flush = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("scans side by side", () => {
  it("runs each disk and the quick scan in a session of its own", async () => {
    const { adapter } = backend();
    const sessions = createScanSessions(adapter);
    await sessions.start(drive("C:\\"));
    await sessions.start(drive("E:\\"));
    await sessions.start({ mode: "quick", targets: [] });

    const view = sessions.getView();
    expect(view.sessions.map((session) => session.key)).toEqual(["directories:c:", "directories:e:", "quick"]);
    expect(view.sessions.every((session) => session.snapshot.taskId)).toBe(true);
    expect(view.selected).toBe("quick");
    expect(sessions.anyActive()).toBe(true);
    sessions.dispose();
  });

  it("selects a disk already being scanned instead of starting it again", async () => {
    const { adapter } = backend();
    const sessions = createScanSessions(adapter);
    const first = await sessions.start(drive("E:\\"));
    await sessions.start(drive("C:\\"));
    const again = await sessions.start(drive("e:/"));

    expect(again.taskId).toBe(first.taskId);
    expect(again.persistenceOwner).toBe(false);
    expect(adapter.start).toHaveBeenCalledTimes(2);
    expect(sessions.getView().selected).toBe("directories:e:");
    expect(sessions.getSelected().taskId).toBe(first.taskId);
    sessions.dispose();
  });

  it("shows the selected scan and cancels only that one", async () => {
    const { adapter } = backend();
    const sessions = createScanSessions(adapter);
    const c = await sessions.start(drive("C:\\"));
    const e = await sessions.start(drive("E:\\"));
    sessions.select("directories:c:");
    expect(sessions.getSelected().taskId).toBe(c.taskId);

    await sessions.cancel();
    expect(adapter.cancel).toHaveBeenCalledWith(c.taskId);
    expect(adapter.cancel).not.toHaveBeenCalledWith(e.taskId);
    sessions.dispose();
  });

  it("closes a finished scan but never a running one", async () => {
    const { adapter, finish } = backend();
    const sessions = createScanSessions(adapter);
    const c = await sessions.start(drive("C:\\"));
    await sessions.start(drive("E:\\"));

    sessions.close("directories:e:");
    expect(sessions.getView().sessions).toHaveLength(2);

    finish(c.taskId);
    await flush();
    sessions.close("directories:c:");
    expect(sessions.getView().sessions.map((session) => session.key)).toEqual(["directories:e:"]);
    sessions.dispose();
  });

  it("leaves no tab behind for a scan that never started", async () => {
    const { adapter } = backend((request) => request.targets[0] === "K:\\");
    const sessions = createScanSessions(adapter);
    await sessions.start(drive("C:\\"));
    await expect(sessions.start(drive("K:\\"))).rejects.toThrow("cancelled");
    expect(sessions.getView().sessions.map((session) => session.key)).toEqual(["directories:c:"]);
    expect(sessions.getView().selected).toBe("directories:c:");
    sessions.dispose();
  });

  it("keeps at most the limit, dropping finished scans oldest first", async () => {
    const { adapter, finish } = backend();
    const sessions = createScanSessions(adapter, 2);
    const c = await sessions.start(drive("C:\\"));
    finish(c.taskId);
    await flush();
    await sessions.start(drive("D:\\"));
    await sessions.start(drive("E:\\"));
    expect(sessions.getView().sessions.map((session) => session.key)).toEqual(["directories:d:", "directories:e:"]);
    sessions.dispose();
  });

  it("names a session after its scope", () => {
    expect(scanSessionKey({ mode: "directories", targets: ["E:\\Work\\", "c:/x"] }))
      .toBe(scanSessionKey({ mode: "directories", targets: ["C:\\X", "e:\\work"] }));
    expect(targetLabel("e:\\")).toBe("E:");
    expect(targetLabel("D:\\Projects\\rust\\")).toBe("rust");
  });
});
