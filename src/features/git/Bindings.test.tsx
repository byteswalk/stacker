// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "../../invoke";
import { ToastHost, ToastProvider } from "../../ui";
import { Bindings } from "./Bindings";
import type { BindingView } from "./api";

vi.mock("../../invoke", () => ({ invoke: vi.fn(), reportFrontendWarning: vi.fn(), reportFrontendError: vi.fn() }));

let host: HTMLDivElement;
let root: Root;
const writeText = vi.fn<(text: string) => Promise<void>>(async () => undefined);

const bound: BindingView = {
  id: "b1", repo: "D:/Projects/rust/envswitch", protocol: "https", host: "github.com", platform: "github", account: "byteswalk",
  identity: { name: "byteswalk", email: "b@x" }, created_at: "2026-12-07T10:00:00+08:00", exists: true, applied: true,
  remotes: [
    { name: "gitee", url: "https://shaxiong@gitee.com/shaxiong/stacker.git", host: "gitee.com", path: "shaxiong/stacker", account: "shaxiong", bound: false },
    { name: "origin", url: "https://github.com/byteswalk/stacker.git", host: "github.com", path: "byteswalk/stacker", account: "byteswalk", bound: true },
  ],
};

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  vi.clearAllMocks();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => { act(() => root.unmount()); host.remove(); });

const render = () => act(async () => root.render(<ToastProvider><Bindings refreshKey={0} busy={false} /><ToastHost /></ToastProvider>));
const button = (label: string) => [...document.body.querySelectorAll("button")].find((b) => b.textContent?.includes(label));

describe("Bindings", () => {
  it("says so when nothing is bound", async () => {
    vi.mocked(invoke).mockResolvedValue([]);
    await render();
    expect(host.textContent).toContain("还没有绑定仓库");
  });

  it("lists each remote with the account it pushes as", async () => {
    vi.mocked(invoke).mockResolvedValue([bound]);
    await render();
    expect(host.textContent).toContain("D:/Projects/rust/envswitch");
    expect(host.textContent).toContain("推送到 origin（github.com）→ byteswalk");
    expect(host.textContent).toContain("推送到 gitee（gitee.com）→ 未绑定");
    expect(host.textContent).toContain("提交身份");
  });

  it("shows the check result under the binding", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) =>
      command === "git_binding_check" ? { status: "no_token", message: "本机凭据里没有 byteswalk 的令牌", remotes: [] } : [bound]);
    await render();
    await act(async () => button("检查")!.click());
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("git_binding_check", { id: "b1" });
    const result = host.querySelector(".binding-check")!;
    expect(result.textContent).toContain("本机凭据里没有 byteswalk 的令牌");
    expect(result.className).toContain("r");
  });

  it("offers to reapply an edited binding and to forget a missing repository", async () => {
    vi.mocked(invoke).mockResolvedValue([{ ...bound, applied: false }, { ...bound, id: "b2", repo: "D:/gone", exists: false, remotes: [] }]);
    await render();
    expect(button("重新应用")).toBeTruthy();
    expect(button("移除记录")).toBeTruthy();
  });

  it("copies the note for agents", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) =>
      command === "git_binding_agent_note" ? { text: "本仓库的 Git 账号已由 Stacker 绑定", gh_hint: null } : [bound]);
    await render();
    await act(async () => button("复制说明给智能体")!.click());
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("git_binding_agent_note", { repo: "D:/Projects/rust/envswitch" });
    expect(writeText).toHaveBeenCalledWith("本仓库的 Git 账号已由 Stacker 绑定");
  });

  it("asks before unbinding and then unbinds", async () => {
    vi.mocked(invoke).mockImplementation(async (command: string) => (command === "git_binding_remove" ? [] : [bound]));
    await render();
    await act(async () => button("解绑")!.click());
    await act(async () => button("确认解绑")!.click());
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("git_binding_remove", { id: "b1" });
    expect(host.textContent).toContain("还没有绑定仓库");
  });
});
