// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { invoke } from "../../invoke";
import { LeftoversDialog } from "./LeftoversDialog";
import type { SpaceReport } from "./types";

vi.mock("../../invoke", () => ({ invoke: vi.fn(), reportFrontendWarning: vi.fn() }));

const item = (id: string, kind: string, blocked: string | null = null) => ({ id, kind, label: id, explain: "", path: id, bytes: 1024, files: 1, recommended: true, blocked });
const report = { shared: [{ key: "p", name: "p", path: "p", agents: ["claude"], sessions: ["a", "b", "c", "d"], lastActivity: 0, active: false, inUse: false, skipped: null, items: [item("p|Build|t", "build")] }],
  sessions: ["a", "b", "c", "d"].map((id) => ({ id, title: `会话${id}`, items: [] })) } as unknown as SpaceReport;

it("lists each item's action and the sessions a project item affects, and translates blocked reasons", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.mocked(invoke).mockImplementation(async () => ({ token: "t", bytes: 2048, items: [item("p|Build|t", "build"), item("s|Images", "images")], blocked: [item("x", "build", "spaceAnalysis.cleanup.reason.protected")] }));
  const host = document.createElement("div"); document.body.append(host);
  const root = createRoot(host);
  await act(async () => { root.render(<LeftoversDialog ids={["p|Build|t"]} report={report} onClose={() => {}} />); });
  const text = document.body.textContent ?? "";
  expect(text).toContain("会影响：会话a、会话b、会话c 等 4 个会话");
  expect(text).toContain("压缩截图");
  expect(text).toContain("在保护名单里，已跳过");
  act(() => root.unmount()); host.remove();
});
