// @vitest-environment jsdom
Object.defineProperty(navigator, "language", { value: "zh-CN", configurable: true });
import "fake-indexeddb/auto";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { addExcerpt, getConversation, listExcerpts, mergeListing, openDb, updateLocal, upsertAccount } from "../../lib/db";
import { LAST_TAB_KEY, type SiteTab } from "../../lib/lastTab";
import { Popup } from "./Popup";

// Every root a test mounts is unmounted inside act afterwards, so nothing React has queued runs
// after the test environment is gone.
const mounted: Root[] = [];
const track = (root: Root) => { mounted.push(root); return root; };
afterEach(() => { while (mounted.length) { const root = mounted.pop()!; act(() => root.unmount()); } });

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
const tabOf = (id: string): SiteTab => ({ tabId: 1, site: "chatgpt", url: `https://chatgpt.com/c/${id}`, title: id });

async function until(check: () => boolean) {
  for (let i = 0; i < 50 && !check(); i++) await act(async () => { await new Promise((r) => setTimeout(r, 10)); });
  expect(check()).toBe(true);
}

describe("Popup note", () => {
  it("shows each conversation's own note and saves on blur only when it changed", async () => {
    const db = await openDb();
    const account = await upsertAccount(db, "chatgpt", { remoteId: "u", label: "ChatGPT" }, 1);
    await mergeListing(db, account, ["a", "b"].map((id) => ({ id, title: `T ${id}`, createdAt: 1, updatedAt: 2, archived: false })), true, 1);
    await updateLocal(db, ["chatgpt:a"], { note: "note A" });
    await updateLocal(db, ["chatgpt:b"], { note: "note B" });

    let onChanged: (changes: Record<string, chrome.storage.StorageChange>) => void = () => {};
    Object.assign(globalThis, {
      chrome: {
        storage: { session: {
          get: vi.fn(async () => ({ [LAST_TAB_KEY]: tabOf("a") })),
          onChanged: { addListener: (l: typeof onChanged) => { onChanged = l; }, removeListener: () => {} },
        } },
        runtime: { getURL: (p: string) => p },
        tabs: { create: vi.fn() },
      },
    });
    const host = document.createElement("div");
    document.body.append(host);
    act(() => track(createRoot(host)).render(<Popup />));
    const area = () => host.querySelector("textarea");
    await until(() => area()?.value === "note A");

    act(() => onChanged({ [LAST_TAB_KEY]: { newValue: tabOf("b") } }));
    await until(() => area()?.value === "note B");

    // Someone else changes the note meanwhile; an unchanged blur must not overwrite it.
    await updateLocal(db, ["chatgpt:b"], { note: "edited elsewhere" });
    act(() => { area()!.focus(); area()!.blur(); });
    await act(async () => { await new Promise((r) => setTimeout(r, 20)); });
    expect((await getConversation(db, "chatgpt:b"))?.note).toBe("edited elsewhere");
    host.remove();
  });
});

describe("Popup excerpts", () => {
  it("deletes an excerpt only after the confirm", async () => {
    const db = await openDb();
    const account = await upsertAccount(db, "chatgpt", { remoteId: "u", label: "ChatGPT" }, 1);
    await mergeListing(db, account, [{ id: "x", title: "T x", createdAt: 1, updatedAt: 2, archived: false }], true, 1);
    await addExcerpt(db, { site: "chatgpt", conversationId: "x", url: "", pageTitle: "", text: "keep me", note: "" }, 1);
    Object.assign(globalThis, {
      chrome: {
        storage: { session: { get: vi.fn(async () => ({ [LAST_TAB_KEY]: tabOf("x") })), onChanged: { addListener: () => {}, removeListener: () => {} } } },
        runtime: { getURL: (p: string) => p },
        tabs: { create: vi.fn() },
      },
    });
    const host = document.createElement("div");
    document.body.append(host);
    act(() => track(createRoot(host)).render(<Popup />));
    const button = (text: string, scope: ParentNode = document) =>
      [...scope.querySelectorAll("button")].find((b) => b.textContent?.replace(/\s/g, "") === text);
    await until(() => !!host.textContent?.includes("keep me"));

    act(() => button("删除", host)!.click());
    await until(() => !!document.querySelector(".ant-popconfirm"));
    expect(await listExcerpts(db, "chatgpt", "x")).toHaveLength(1);

    act(() => button("删除", document.querySelector(".ant-popconfirm")!)!.click());
    await until(() => !host.textContent?.includes("keep me"));
    expect(await listExcerpts(db, "chatgpt", "x")).toHaveLength(0);
    host.remove();
  });
});
