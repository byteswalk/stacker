import { useI18n } from "../../../i18n";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import type { SpaceReport } from "../types";

const NAMES: Record<string, [string, string]> = { claude: ["Claude Code", "cc"], codex: ["Codex", "cx"], antigravity: ["Antigravity", "ag"] };

/** The ring of shared against own space, and what each agent holds. */
export function SpaceOverview({ report }: { report: SpaceReport }) {
  const { tr } = useI18n();
  const total = report.sharedTotal + report.ownTotal || 1;
  const circ = 2 * Math.PI * 48;
  const sharedLen = (report.sharedTotal / total) * circ;
  return <section className="sp-overview">
    <svg viewBox="0 0 120 120" width="112" height="112" aria-hidden="true">
      <circle cx="60" cy="60" r="48" className="sp-ring-bg" />
      <circle cx="60" cy="60" r="48" className="sp-ring-shared" strokeDasharray={`${sharedLen} ${circ}`} transform="rotate(-90 60 60)" />
      <circle cx="60" cy="60" r="48" className="sp-ring-own" strokeDasharray={`${circ - sharedLen} ${circ}`} strokeDashoffset={-sharedLen} transform="rotate(-90 60 60)" />
      <text x="60" y="64" textAnchor="middle" className="sp-ring-text">{bytes(report.sharedTotal + report.ownTotal)}</text>
    </svg>
    <div className="sp-overview-body">
      <div className="sp-overview-head">
        <b>{tr("智能体会话占用")}</b>
        <small>{report.diskFree != null && <>{tr("磁盘剩余")} {bytes(report.diskFree)} · </>}{tr("扫描于")} {new Date(report.scannedAt * 1000).toLocaleTimeString()}</small>
      </div>
      <div className="sp-legend">
        <span><i className="sp-dot shared" />{tr("共用空间")} {bytes(report.sharedTotal)}</span>
        <span><i className="sp-dot own" />{tr("会话自己")} {bytes(report.ownTotal)}</span>
      </div>
      <div className="sp-agents">
        {report.agents.map((a) => {
          const [name, cls] = NAMES[a.agent] ?? [a.agent, ""];
          const share = a.bytes ? Math.min(100, Math.round((a.imageBytes / a.bytes) * 100)) : 0;
          return <div key={a.agent}>
            <small><span className={`sp-av sm ${cls}`}>{cls.toUpperCase()}</span>{name}</small>
            <b>{bytes(a.bytes)}</b>
            <div className="sp-bar"><i className={cls} style={{ width: `${share}%` }} /></div>
            <small className="muted">{a.sessions} {tr("个会话")}{share >= 20 && <> · {tr("截图占")} {share}%</>}</small>
          </div>;
        })}
      </div>
    </div>
  </section>;
}
