import { describe, expect, it } from "vitest";
import { checkTone, groupByRepo, remoteLine, type BindingView } from "./api";

const view = (id: string, repo: string, platform = "github", account = "byteswalk"): BindingView => ({
  id, repo, protocol: "https", host: platform === "github" ? "github.com" : "gitee.com", platform, account,
  identity: null, created_at: "2026-12-07T10:00:00+08:00", exists: true, applied: true, remotes: [],
});

describe("binding helpers", () => {
  it("groups bindings by repository, ignoring case, in first-seen order", () => {
    const groups = groupByRepo([view("1", "D:/a"), view("2", "D:/b"), view("3", "d:/A", "gitee", "shaxiong")]);
    expect(groups.map((g) => [g.repo, g.items.map((i) => i.id)])).toEqual([["D:/a", ["1", "3"]], ["D:/b", ["2"]]]);
  });

  it("colours check results by how serious they are", () => {
    expect(checkTone("ok")).toBe("g");
    expect(checkTone("changed")).toBe("w");
    expect(checkTone("missing_repo")).toBe("w");
    expect(checkTone("no_push")).toBe("r");
    expect(checkTone("no_token")).toBe("r");
    expect(checkTone("wrong_account")).toBe("r");
    expect(checkTone("failed")).toBe("r");
  });

  it("says which account each remote pushes as", () => {
    expect(remoteLine({ name: "origin", url: "https://github.com/a/b.git", host: "github.com", path: "a/b", account: "byteswalk", bound: true }))
      .toBe("推送到 origin（github.com）→ byteswalk");
    expect(remoteLine({ name: "up", url: "https://github.com/x/y.git", host: "github.com", path: "x/y", account: null, bound: false }))
      .toBe("推送到 up（github.com）→ 未绑定，走全局（GitHub 为 gh 当前账号）");
    expect(remoteLine({ name: "ssh", url: "git@github.com:a/b.git", host: null, path: null, account: null, bound: false }))
      .toBe("推送到 ssh（SSH 或本地地址，不受绑定影响）");
  });
});
