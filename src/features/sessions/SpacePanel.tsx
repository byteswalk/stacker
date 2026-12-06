import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useI18n } from "../../i18n";
import { useToast } from "../../ui";
import { formatSpaceBytes as bytes } from "../space-analysis/components/SpaceOverview";
import { reviewSpace, scanLeftovers } from "./api";
import { DeleteDialog } from "./DeleteDialog";
import { LeftoversDialog } from "./LeftoversDialog";
import { ItemSheet } from "./space/ItemSheet";
import { SessionCard } from "./space/SessionCard";
import { SharedCard } from "./space/SharedCard";
import { SpaceOverview } from "./space/SpaceOverview";
import { SpaceSettings } from "./space/SpaceSettings";
import { cardTargets, related, selectedBytes } from "./spaceView";
import { errorMessage, type AiVerdict, type LeftoverItem, type SessionSpace, type SpaceReport } from "./types";

const FIRST = 12;
type Agent = "" | "claude" | "codex" | "antigravity";
type Sort = "worth" | "size" | "idle";

export function SpacePanel() {
  const { tr } = useI18n();
  const toast = useToast();
  const [report, setReport] = useState<SpaceReport | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);
  const [agent, setAgent] = useState<Agent>("");
  const [sort, setSort] = useState<Sort>("worth");
  const [focus, setFocus] = useState<string | null>(null);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [verdicts, setVerdicts] = useState<AiVerdict[]>([]);
  const [asking, setAsking] = useState(false);
  const [sheet, setSheet] = useState<{ title: string; items: LeftoverItem[] } | null>(null);
  const [cleaning, setCleaning] = useState<string[] | null>(null);
  const [archiving, setArchiving] = useState<SessionSpace | null>(null);
  const [settings, setSettings] = useState(false);
  const [showAll, setShowAll] = useState({ shared: false, sessions: false });

  const loadSeq = useRef(0);

  const load = useCallback(async (refresh: boolean) => {
    const seq = ++loadSeq.current;
    setLoading(true);
    setAsking(false);
    try {
      const next = await scanLeftovers(refresh);
      if (seq !== loadSeq.current) return;
      setReport(next);
      if (refresh) setVerdicts([]);
      // A ticked item the new report no longer lists cannot be cleaned or counted.
      const ids = new Set([...next.shared.flatMap((p) => p.items), ...next.sessions.flatMap((s) => s.items)].map((i) => i.id));
      setPicked((now) => { const kept = [...now].filter((id) => ids.has(id)); return kept.length === now.size ? now : new Set(kept); });
      setError("");
    } catch (e) {
      if (seq !== loadSeq.current) return;
      setError(errorMessage(e));
    } finally {
      if (seq === loadSeq.current) setLoading(false);
    }
  }, []);
  useEffect(() => { void load(false); }, [load]);

  const lit = useMemo(() => (report && focus ? related(report, focus) : null), [report, focus]);
  // The first cards, plus any card linked to the focused one, so a lit card is never folded away.
  const firstAndLit = <T,>(cards: T[], keyOf: (c: T) => string): T[] =>
    cards.filter((c, i) => i < FIRST || (lit?.has(keyOf(c)) ?? false));
  const stateOf = (key: string): "" | "on" | "dim" | "rel" => (!lit ? "" : key === focus ? "on" : lit.has(key) ? "rel" : "dim");
  const sharedBytes = useMemo(() => new Map(report?.shared.map((p) => [p.key, p.items.filter((i) => i.kind !== "stale" && i.kind !== "incremental").reduce((n, i) => n + i.bytes, 0)]) ?? []), [report]);

  const shared = useMemo(() => {
    const list = (report?.shared ?? []).filter((p) => !agent || p.agents.includes(agent));
    const size = (key: string) => sharedBytes.get(key) ?? 0;
    const idle = (t: number) => (report?.scannedAt ?? t) - t;
    return [...list].sort((a, b) => sort === "size" ? size(b.key) - size(a.key)
      : sort === "idle" ? idle(b.lastActivity) - idle(a.lastActivity)
      : size(b.key) * Math.min(idle(b.lastActivity), 90 * 86400) - size(a.key) * Math.min(idle(a.lastActivity), 90 * 86400));
  }, [report, agent, sort, sharedBytes]);
  const sessions = useMemo(() => (report?.sessions ?? []).filter((s) => !agent || s.agent === agent), [report, agent]);

  // Unchecked or dashed: select the card's targets. Checked: clear everything of the card, releases included.
  const tickCard = (items: LeftoverItem[]) => setPicked((now) => {
    const next = new Set(now);
    const targets = cardTargets(items, verdicts);
    if (targets.length > 0 && targets.every((id) => next.has(id))) items.forEach((i) => next.delete(i.id));
    else targets.forEach((id) => next.add(id));
    return next;
  });
  const toggleOne = (id: string) => setPicked((now) => { const next = new Set(now); if (next.has(id)) next.delete(id); else next.add(id); return next; });

  async function askAi() {
    if (!report) return;
    const seq = loadSeq.current;
    setAsking(true);
    try {
      const ids = report.shared.flatMap((p) => p.items).filter((i) => !i.blocked).map((i) => i.id);
      const got = await reviewSpace(ids);
      if (seq !== loadSeq.current) return;
      setVerdicts(got);
      // The AI can only hold an item back: anything it marks keep leaves the selection.
      const kept = new Set(got.filter((v) => v.keep).map((v) => v.id));
      setPicked((now) => new Set([...now].filter((id) => !kept.has(id))));
      toast(got.length ? tr("AI 给出了 {n} 条建议").replace("{n}", String(got.length)) : tr("AI 没有发现需要保留的项"), "ok");
    } catch (e) {
      if (seq !== loadSeq.current) return;
      toast(tr(errorMessage(e)), "err");
    } finally {
      if (seq === loadSeq.current) setAsking(false);
    }
  }

  const total = useMemo(() => (report ? selectedBytes(report, picked) : 0), [report, picked]);

  if (!report) return <div className="sp-page">{error ? <p role="alert" className="session-error">{tr(error)}</p> : <p className="session-note"><i className="ti ti-loader spin" /> {tr("正在统计会话空间…")}</p>}</div>;

  return <div className="sp-page">
    <div className="sp-toolbar">
      {(["", "claude", "codex", "antigravity"] as Agent[]).map((a) => <button key={a || "all"} className={`sp-chip ${agent === a ? "on" : ""}`} onClick={() => setAgent(a)}>{a === "" ? tr("全部") : a === "claude" ? "Claude Code" : a === "codex" ? "Codex" : "Antigravity"}</button>)}
      <span className="sp-grow" />
      <select className="sp-sort" value={sort} onChange={(e) => setSort(e.target.value as Sort)} aria-label={tr("排序")}>
        <option value="worth">{tr("最值得清")}</option><option value="size">{tr("最大")}</option><option value="idle">{tr("最久没用")}</option>
      </select>
      <button className="sp-chip ai" disabled={asking} onClick={() => void askAi()}><i className={`ti ${asking ? "ti-loader spin" : "ti-sparkles"}`} /> {tr("AI 分析")}</button>
      <button className="gh sm" disabled={loading} onClick={() => void load(true)} aria-label={tr("重新扫描")}><i className={`ti ti-refresh ${loading ? "spin" : ""}`} /></button>
      <button className="gh sm" onClick={() => setSettings(true)} aria-label={tr("空间设置")}><i className="ti ti-settings" /></button>
    </div>
    {error && <p role="alert" className="session-error">{tr(error)}</p>}

    <SpaceOverview report={report} />

    <div className="sp-label"><b>{tr("共用空间")}</b><small>{tr("构建产物和依赖 · 清理一次，所有用到它的会话一起释放")}</small></div>
    <div className="sp-grid three">
      {(showAll.shared ? shared : firstAndLit(shared, (p) => `shared:${p.key}`)).map((p) => {
        return <SharedCard key={p.key} card={p} state={stateOf(`shared:${p.key}`)} verdicts={verdicts} picked={picked}
          onFocus={() => setFocus((f) => (f === `shared:${p.key}` ? null : `shared:${p.key}`))}
          onTick={() => tickCard(p.items)} onOpen={() => setSheet({ title: p.name, items: p.items })} />;
      })}
    </div>
    {shared.length > FIRST && !showAll.shared && <button className="gh sm sp-all" onClick={() => setShowAll((s) => ({ ...s, shared: true }))}>{tr("显示全部")} ({shared.length})</button>}

    <div className="sp-label"><b>{tr("会话")}</b><small>{tr("点一张卡片，看它用到了哪些共用空间")}</small></div>
    <div className="sp-grid two">
      {(showAll.sessions ? sessions : firstAndLit(sessions, (s) => `session:${s.id}`)).map((s) => {
        return <SessionCard key={s.id} card={s} state={stateOf(`session:${s.id}`)} picked={picked} verdicts={verdicts}
          sharedBytes={s.shared.reduce((n, k) => n + (sharedBytes.get(k) ?? 0), 0)}
          onFocus={() => setFocus((f) => (f === `session:${s.id}` ? null : `session:${s.id}`))}
          onTick={() => tickCard(s.items)}
          onOpen={() => setSheet({ title: s.title, items: s.items })} onArchive={() => setArchiving(s)} />;
      })}
    </div>
    {sessions.length > FIRST && !showAll.sessions && <button className="gh sm sp-all" onClick={() => setShowAll((s) => ({ ...s, sessions: true }))}>{tr("显示全部")} ({sessions.length})</button>}

    <div className="sp-dock">
      <i className="ti ti-circle-check" />
      <div><b>{picked.size ? tr("已选 {n} 项 · 可腾出 {size}").replace("{n}", String(picked.size)).replace("{size}", bytes(total)) : tr("还没选")}</b>
        <small>{tr("删除前会再列一遍让你确认 · 保护名单里的不会删")}</small></div>
      <button className="pr sm danger" disabled={!picked.size} onClick={() => setCleaning([...picked])}><i className="ti ti-trash" />{tr("清理所选…")}</button>
    </div>

    {sheet && <ItemSheet title={sheet.title} items={sheet.items} picked={picked} verdicts={verdicts} onToggle={toggleOne} onClose={() => setSheet(null)} />}
    {cleaning && <LeftoversDialog ids={cleaning} report={report} onClose={(changed) => { setCleaning(null); if (changed) { setPicked(new Set()); void load(true); } }} />}
    {archiving && <DeleteDialog ids={[archiving.id]} note={archiving.images > 0 ? tr("这个会话含 {n} 张截图，存档只保留文字，截图不保留。").replace("{n}", String(archiving.images)) : undefined}
      onClose={(changed) => { setArchiving(null); if (changed) void load(true); }} />}
    {settings && <SpaceSettings settings={report.settings} onSaved={() => void load(true)} onClose={() => setSettings(false)} />}
  </div>;
}
