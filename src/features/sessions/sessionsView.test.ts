import { describe, expect, it } from "vitest";
import { activityOf, activityPicked, activityWindow, currentSelection, formatAge, lastChat, toggleSelection } from "./sessionsView";

describe("session view helpers", () => {
  it("toggles and trims selections", () => {
    expect(toggleSelection(["a"], "b")).toEqual(["a", "b"]);
    expect(toggleSelection(["a", "b"], "a")).toEqual(["b"]);
    expect(currentSelection(["a", "x"], ["a", "b"])).toEqual(["a"]);
  });

  it("formats ages", () => {
    expect(formatAge(1000, 1030)).toBe("刚刚");
    expect(formatAge(1000, 1000 + 3 * 3600)).toBe("3 小时前");
    expect(formatAge(1000, 1000 + 2 * 86400)).toBe("2 天前");
  });
});

describe("activity", () => {
  const now = 10_000_000;
  const day = 86400;

  it("prefers the transcript's last message over the store's time", () => {
    expect(lastChat({ lastChatAt: 100, updatedAt: 900 })).toBe(100);
    expect(lastChat({ lastChatAt: 0, updatedAt: 900 })).toBe(900);
    expect(lastChat({ updatedAt: 900 })).toBe(900);
  });

  it("puts a session in one tier by how long it has gone without a chat", () => {
    expect(activityOf(now - 59 * 60, now)).toBe("live");
    expect(activityOf(now - 2 * 3600, now)).toBe("recent");
    expect(activityOf(now - 8 * day, now)).toBe("cool");
    expect(activityOf(now - 31 * day, now)).toBe("idle");
  });

  it("turns a tier into query bounds and reads it back", () => {
    expect(activityWindow("cool", now)).toEqual({ updatedAfter: now - 30 * day, updatedBefore: now - 7 * day });
    expect(activityWindow("idle", now)).toEqual({ updatedAfter: 0, updatedBefore: now - 30 * day });
    for (const tier of ["live", "recent", "cool", "idle"] as const) expect(activityPicked(activityWindow(tier, now), now)).toBe(tier);
    expect(activityPicked({ updatedAfter: 0, updatedBefore: 0 }, now)).toBe("");
    expect(activityPicked({ updatedAfter: now - 90 * day, updatedBefore: 0 }, now)).toBe("custom");
  });
});
