import type { AgentName, ClientTag, SessionStatus } from "./types";

export const AGENT_LABEL: Record<AgentName, string> = {
  codex: "Codex",
  claude: "Claude",
  codebuddy: "CodeBuddy",
  workbuddy: "WorkBuddy \u4e2d\u56fd\u7248",
  "workbuddy-ai": "WorkBuddy \u56fd\u9645\u7248",
  qoder: "Qoder 国际版",
  "qoder-cn": "Qoder 中国版",
  antigravity: "Antigravity",
  trae: "TRAE",
  mimo: "MiMo",
  kimi: "Kimi",
};

export const CLIENT_LABEL: Record<ClientTag, string> = {
  desktop: "桌面端",
  terminal: "终端",
  ide: "IDE",
  automation: "自动化",
  sdk: "SDK",
  unknown: "未知来源",
};

export const STATUS_LABEL: Record<SessionStatus, string> = {
  // Not archived; terminal sessions have no archive, so they are never "in progress" as such.
  active: "未归档",
  archived: "已归档",
  orphaned: "孤儿",
  // Deleted inside the agent's own app; the transcript it left behind is still on disk.
  discarded: "应用内已删除",
};

export type Activity = "live" | "recent" | "cool" | "idle";

const HOUR = 3600;
const DAY = 86400;

export const ACTIVITY_LABEL: Record<Activity, string> = {
  live: "进行中",
  recent: "近期",
  cool: "冷",
  idle: "久未聊",
};

/** The filter's wording, which says the time range each tier covers. */
export const ACTIVITY_FILTER_LABEL: Record<Activity, string> = {
  live: "进行中（1 小时内）",
  recent: "7 天内",
  cool: "7–30 天",
  idle: "30 天以上未聊",
};

/** When the conversation was last talked in: the transcript's last message, else the store's time. */
export function lastChat(session: { lastChatAt?: number; updatedAt: number }): number {
  return session.lastChatAt || session.updatedAt;
}

export function activityOf(lastChatSecs: number, nowSecs: number): Activity {
  const idle = nowSecs - lastChatSecs;
  if (idle < HOUR) return "live";
  if (idle < 7 * DAY) return "recent";
  if (idle < 30 * DAY) return "cool";
  return "idle";
}

/** The query bounds for a tier; "recent" covers everything within 7 days, live included. */
export function activityWindow(activity: Activity | "", nowSecs: number): { updatedAfter: number; updatedBefore: number } {
  switch (activity) {
    case "live": return { updatedAfter: nowSecs - HOUR, updatedBefore: 0 };
    case "recent": return { updatedAfter: nowSecs - 7 * DAY, updatedBefore: 0 };
    case "cool": return { updatedAfter: nowSecs - 30 * DAY, updatedBefore: nowSecs - 7 * DAY };
    case "idle": return { updatedAfter: 0, updatedBefore: nowSecs - 30 * DAY };
    default: return { updatedAfter: 0, updatedBefore: 0 };
  }
}

/** The tier whose bounds the query holds, "" for none, or "custom" for other bounds (set by AI search). */
export function activityPicked(query: { updatedAfter: number; updatedBefore: number }, nowSecs: number): Activity | "" | "custom" {
  if (!query.updatedAfter && !query.updatedBefore) return "";
  const tiers: Activity[] = ["live", "recent", "cool", "idle"];
  const found = tiers.find((tier) => {
    const window = activityWindow(tier, nowSecs);
    return window.updatedAfter === query.updatedAfter && window.updatedBefore === query.updatedBefore;
  });
  return found ?? "custom";
}

export function toggleSelection(current: string[], id: string): string[] {
  return current.includes(id) ? current.filter((item) => item !== id) : [...current, id];
}

/** Keeps only selections still present in the current result. */
export function currentSelection(selected: string[], ids: string[]): string[] {
  const present = new Set(ids);
  return selected.filter((id) => present.has(id));
}

export function formatAge(secs: number, nowSecs: number): string {
  const diff = Math.max(0, nowSecs - secs);
  if (diff < 60) return "刚刚";
  if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
  return `${Math.floor(diff / 86400)} 天前`;
}
