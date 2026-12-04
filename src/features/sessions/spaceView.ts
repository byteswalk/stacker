import type { AiVerdict, LeftoverItem, SpaceReport } from "./types";

/** The card and every card linked to it: a session's projects, or a project's sessions. */
export function related(report: SpaceReport, key: string): Set<string> {
  const out = new Set([key]);
  if (key.startsWith("session:")) {
    const s = report.sessions.find((x) => `session:${x.id}` === key);
    s?.shared.forEach((k) => out.add(`shared:${k}`));
  } else {
    const p = report.shared.find((x) => `shared:${x.key}` === key);
    p?.sessions.forEach((id) => out.add(`session:${id}`));
  }
  return out;
}

/** What a card's own checkbox ticks: the rules' picks, minus anything locked or held back by AI.
 *  The model may repeat an id; any keep=true for an id holds it back. */
export function cardTicks(items: LeftoverItem[], verdicts: AiVerdict[]): string[] {
  const kept = new Set(verdicts.filter((v) => v.keep).map((v) => v.id));
  return items.filter((i) => i.recommended && !i.blocked && !kept.has(i.id)).map((i) => i.id);
}

/** The build folder a stale or incremental part belongs to (mirrors clean.rs `parent_of`). */
export function parentOf(id: string): string | null {
  const base = id.endsWith(":stale") ? id.slice(0, -6) : id.endsWith(":incremental") ? id.slice(0, -12) : null;
  return base && base.replace("|Stale|", "|Build|").replace("|Incremental|", "|Build|");
}

/** Bytes freed by the ticked items, each item id counted once. */
export function selectedBytes(report: SpaceReport, ids: Set<string>): number {
  const seen = new Set<string>();
  let n = 0;
  for (const i of [...report.shared.flatMap((p) => p.items), ...report.sessions.flatMap((s) => s.items)]) {
    if (!ids.has(i.id) || seen.has(i.id)) continue;
    seen.add(i.id);
    const parent = parentOf(i.id);
    if (!parent || !ids.has(parent)) n += i.bytes;
  }
  return n;
}
