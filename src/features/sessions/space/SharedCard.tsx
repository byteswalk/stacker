import { useI18n } from "../../../i18n";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import type { AiVerdict, SharedSpace } from "../types";

const AV: Record<string, string> = { claude: "cc", codex: "cx", antigravity: "ag" };
const daysAgo = (t: number) => Math.max(0, Math.floor((Date.now() / 1000 - t) / 86400));

type Props = { card: SharedSpace; state: "" | "on" | "dim"; ticked: boolean; verdicts: AiVerdict[]; onFocus: () => void; onTick: () => void; onOpen: () => void };

export function SharedCard({ card, state, ticked, verdicts, onFocus, onTick, onOpen }: Props) {
  const { tr } = useI18n();
  const counted = card.items.filter((i) => i.kind !== "stale" && i.kind !== "incremental");
  const total = counted.reduce((n, i) => n + i.bytes, 0) || 1;
  const locked = card.inUse || counted.every((i) => !!i.blocked);
  const note = verdicts.find((v) => card.items.some((i) => i.id === v.id));
  const releases = card.items.some((i) => i.kind === "releases");
  return <article className={`sp-card ${state} ${ticked ? "sel" : ""}`} onClick={onFocus}>
    <label className="sp-chk" onClick={(e) => e.stopPropagation()}>
      <input type="checkbox" aria-label={card.name} checked={ticked} disabled={locked} onChange={onTick} />
    </label>
    <header>
      <span className={`sp-icon ${releases ? "rel" : ""}`}><i className={`ti ${releases ? "ti-versions" : "ti-package"}`} /></span>
      <div><b>{card.name}</b><small title={card.path}>{card.path}</small></div>
    </header>
    <div className="sp-big">{bytes(total)}</div>
    <div className="sp-bar">{counted.map((i) => <i key={i.id} className={`k-${i.kind}`} style={{ width: `${(i.bytes / total) * 100}%` }} title={tr(i.label)} />)}</div>
    <small className="muted">{counted.slice(0, 3).map((i) => `${tr(i.label)} ${bytes(i.bytes)}`).join(" · ")}</small>
    <footer>
      <span className="sp-avs">{card.agents.map((a) => <span key={a} className={`sp-av ${AV[a] ?? ""}`}>{(AV[a] ?? a).toUpperCase()}</span>)}<small>{card.sessions.length} {tr("个会话")}</small></span>
      <span className={`sp-pill ${card.inUse ? "warn" : "mut"}`}>{card.inUse ? tr("正在使用") : `${daysAgo(card.lastActivity)} ${tr("天没用")}`}</span>
    </footer>
    <div className="sp-tags">
      {counted.some((i) => i.blocked === "spaceAnalysis.cleanup.reason.protected") && <span className="sp-pill mut"><i className="ti ti-lock" /> {tr("已保护")}</span>}
      {!locked && <span className="sp-pill ok"><i className="ti ti-refresh" /> {tr("可重新生成")}</span>}
      {note && <span className="sp-pill ai" title={note.note}><i className="ti ti-sparkles" /> {note.keep ? tr("AI：建议保留") : tr("AI 说明")}</span>}
      <button className="gh sm sp-more" onClick={(e) => { e.stopPropagation(); onOpen(); }}>{tr("明细")}</button>
    </div>
  </article>;
}
