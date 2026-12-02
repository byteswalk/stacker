import { useI18n } from "../../../i18n";
import { closeScanSession, scanSnapshotIsActive, selectScanSession, useScanSessions, type ScanSessionView } from "../store";
import { formatSpaceBytes as bytes } from "./SpaceOverview";

/** A disk as people say it (`E:`), a folder by its own name. */
export function targetLabel(target: string): string {
  const trimmed = target.replace(/[\\/]+$/, "");
  if (/^[a-z]:$/i.test(trimmed)) return trimmed.toUpperCase();
  return trimmed.split(/[\\/]/).pop() || target;
}

function sessionLabel(session: ScanSessionView, tr: (value: string) => string): string {
  if (session.request.mode === "quick") return tr("快速扫描");
  const [first, ...rest] = session.request.targets;
  return rest.length ? `${targetLabel(first)} +${rest.length}` : targetLabel(first ?? "");
}

function sessionState(session: ScanSessionView): { icon: string; tone: string; key: string } {
  const { snapshot } = session;
  if (scanSnapshotIsActive(snapshot)) return { icon: "ti-loader spin", tone: "run", key: "running" };
  const state = snapshot.progress?.state;
  if (state === "completed") return { icon: "ti-circle-check", tone: "ok", key: "completed" };
  if (state === "cancelled") return { icon: "ti-circle-minus", tone: "mut", key: "cancelled" };
  return { icon: "ti-alert-circle", tone: "bad", key: "failed" };
}

const STATE_TEXT: Record<string, string> = { completed: "已完成", cancelled: "已取消", failed: "失败" };

/** Every scan the page holds, side by side; the selected one is shown below. */
export function ScanSessions() {
  const { tr } = useI18n();
  const { sessions, selected } = useScanSessions();
  if (sessions.length < 2) return null;
  return <div className="scan-sessions" role="tablist" aria-label={tr("扫描任务")}>
    {sessions.map((session) => {
      const state = sessionState(session);
      const progress = session.snapshot.progress;
      const label = sessionLabel(session, tr);
      const detail = state.key === "running"
        ? progress ? bytes(progress.accountedBytes) : tr("正在启动…")
        : tr(STATE_TEXT[state.key]);
      const title = session.request.mode === "quick" ? label : session.request.targets.join("\n");
      return <div key={session.key} className={`scan-session ${state.tone}${session.key === selected ? " on" : ""}`}>
        <button type="button" role="tab" aria-selected={session.key === selected} className="scan-session-main"
          title={title} onClick={() => selectScanSession(session.key)}>
          <i className={`ti ${state.icon}`} aria-hidden="true" />
          <b>{label}</b>
          <small>{detail}</small>
        </button>
        {state.key !== "running" && <button type="button" className="scan-session-close" aria-label={`${tr("关闭")} ${label}`}
          title={tr("关闭")} onClick={() => closeScanSession(session.key)}>
          <i className="ti ti-x" />
        </button>}
      </div>;
    })}
  </div>;
}
