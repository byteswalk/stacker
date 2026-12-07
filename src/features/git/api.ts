import { invoke } from "../../invoke";

export type Identity = { name: string; email: string };
export type RemoteView = { name: string; url: string; host?: string | null; path?: string | null; account?: string | null; bound: boolean };
export type BindingView = {
  id: string; repo: string; protocol: string; host: string; platform: string; account: string;
  identity?: Identity | null; created_at: string; exists: boolean; applied: boolean; remotes: RemoteView[];
};
export type CheckStatus = "ok" | "no_push" | "changed" | "missing_repo" | "no_token" | "wrong_account" | "failed";
export type CheckReport = { status: CheckStatus; message: string; login?: string | null; remotes: { name: string; url: string; push?: boolean | null }[] };
export type AgentNote = { text: string; gh_hint?: string | null };
export type RepoGroup = { repo: string; items: BindingView[] };

export const listBindings = () => invoke<BindingView[]>("git_binding_list");
export const addBinding = (path: string, platform: string, username: string) => invoke<BindingView[]>("git_binding_add", { path, platform, username });
export const removeBinding = (id: string) => invoke<BindingView[]>("git_binding_remove", { id });
export const reapplyBinding = (id: string) => invoke<BindingView[]>("git_binding_reapply", { id });
export const setBindingIdentity = (id: string) => invoke<BindingView[]>("git_binding_set_identity", { id });
export const checkBinding = (id: string) => invoke<CheckReport>("git_binding_check", { id });
export const agentNote = (repo: string) => invoke<AgentNote>("git_binding_agent_note", { repo });

export function groupByRepo(list: BindingView[]): RepoGroup[] {
  const groups: RepoGroup[] = [];
  for (const item of list) {
    const group = groups.find((g) => g.repo.toLowerCase() === item.repo.toLowerCase());
    if (group) group.items.push(item);
    else groups.push({ repo: item.repo, items: [item] });
  }
  return groups;
}

export function checkTone(status: CheckStatus): "g" | "w" | "r" {
  if (status === "ok") return "g";
  if (status === "changed" || status === "missing_repo") return "w";
  return "r";
}

export function remoteLine(remote: RemoteView): string {
  if (!remote.host) return `推送到 ${remote.name}（SSH 或本地地址，不受绑定影响）`;
  const who = remote.bound && remote.account ? remote.account : "未绑定，走全局（GitHub 为 gh 当前账号）";
  return `推送到 ${remote.name}（${remote.host}）→ ${who}`;
}
