import { useI18n } from "../../../i18n";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import type { SessionSpace } from "../types";

const AV: Record<string, string> = { claude: "cc", codex: "cx", antigravity: "ag" };

type Props = { card: SessionSpace; sharedBytes: number; state: "" | "on" | "dim"; ticked: boolean; onFocus: () => void; onTick: () => void; onOpen: () => void; onArchive: () => void };

export function SessionCard({ card, sharedBytes, state, ticked, onFocus, onTick, onOpen, onArchive }: Props) {
  const { tr } = useI18n();
  const own = card.recordBytes + card.brainBytes || 1;
  // Antigravity sessions are shown with sizes only: nothing to tick, open or delete.
  const viewOnly = card.agent === "antigravity";
  const cleanable = !viewOnly && card.items.some((i) => !i.blocked);
  const av = AV[card.agent] ?? "";
  const days = Math.floor((Date.now() / 1000 - card.updatedAt) / 86400);
  return <article className={`sp-card ${state} ${ticked ? "sel" : ""}`} onClick={onFocus}>
    {cleanable && <label className="sp-chk" onClick={(e) => e.stopPropagation()}>
      <input type="checkbox" aria-label={card.title} checked={ticked} onChange={onTick} />
    </label>}
    <header>
      <span className={`sp-av lg ${av}`}>{av.toUpperCase()}</span>
      <div><b title={card.title}>{card.title}</b><small>{card.project || tr("没有项目文件夹")} · {days <= 0 ? tr("今天") : `${days} ${tr("天前")}`}{card.images > 0 && <> · {card.images} {tr("张截图")}</>}</small></div>
    </header>
    <div className="sp-mid"><span className="sp-big sm">{bytes(own)}</span><small className="muted">{tr("自己的")}</small></div>
    <div className="sp-bar">
      <i className="k-record" style={{ width: `${((card.recordBytes - card.imageBytes) / own) * 100}%` }} />
      <i className="k-images" style={{ width: `${(card.imageBytes / own) * 100}%` }} />
      <i className="k-brain" style={{ width: `${(card.brainBytes / own) * 100}%` }} />
    </div>
    <small className="muted">{tr("对话记录")} {bytes(card.recordBytes - card.imageBytes)}{card.imageBytes > 0 && <> · {tr("截图")} {bytes(card.imageBytes)}</>}{card.brainBytes > 0 && <> · {tr("工作文件")} {bytes(card.brainBytes)}</>}</small>
    <div className="sp-tags">
      {card.inUse && <span className="sp-pill warn"><i className="ti ti-player-play" /> {tr("正在进行，不能清理")}</span>}
      {sharedBytes > 0 && <span className="sp-pill mut"><i className="ti ti-link" /> {tr("用到共用")} {bytes(sharedBytes)}</span>}
      {viewOnly && <span className="sp-pill mut">{tr("仅供查看")}</span>}
      {cleanable && <button className="gh sm sp-more" onClick={(e) => { e.stopPropagation(); onOpen(); }}>{tr("明细")}</button>}
      {!viewOnly && card.archivable && <button className="gh sm sp-more" onClick={(e) => { e.stopPropagation(); onArchive(); }}>{tr("存档后删除")}</button>}
    </div>
  </article>;
}
