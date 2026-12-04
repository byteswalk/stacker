import { useI18n } from "../../../i18n";
import { Modal } from "../../../ui";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import { errorMessage, type AiVerdict, type LeftoverItem } from "../types";

type Props = { title: string; items: LeftoverItem[]; picked: Set<string>; verdicts: AiVerdict[]; onToggle: (id: string) => void; onClose: () => void };

export function ItemSheet({ title, items, picked, verdicts, onToggle, onClose }: Props) {
  const { tr } = useI18n();
  return <Modal wide title={title} icon="ti-list-details" onClose={onClose}>
    <div className="sp-sheet">
      {items.map((i) => {
        const v = verdicts.find((x) => x.id === i.id);
        return <label key={i.id} className={`sp-sheet-row ${i.blocked ? "locked" : ""}`}>
          <input type="checkbox" checked={picked.has(i.id)} disabled={!!i.blocked} onChange={() => onToggle(i.id)} />
          <div>
            <b>{tr(i.label)}</b>
            <small title={i.path}>{i.path}</small>
            <small className="muted">{tr(i.explain)}</small>
            {i.blocked && <small className="warn">{tr(errorMessage(i.blocked))}</small>}
            {v && <small className="ai"><i className="ti ti-sparkles" /> {v.keep ? tr("AI 建议保留：") : tr("AI 说明：")}{v.note}</small>}
          </div>
          <span>{bytes(i.bytes)}</span>
        </label>;
      })}
    </div>
  </Modal>;
}
