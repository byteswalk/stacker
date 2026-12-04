import { useI18n } from "../../../i18n";

/** What each safety level means: [level, name, meaning]. The levels are the backend's. */
const LEVELS: [string, string, string][] = [
  ["safe", "安全清理", "纯缓存，删除后会自动重新获取"],
  ["rebuildable", "可重新生成", "依赖或构建产物，下次安装或构建时重新生成，会花些时间"],
  ["needsConfirmation", "需要确认", "删除后可能要重新下载大量内容或重新配置，请先确认"],
  ["viewOnly", "仅供查看", "只显示占用，Stacker 不会删除"],
];

export function SafetyLegend() {
  const { tr } = useI18n();
  return <div className="space-safety-legend">
    {LEVELS.map(([level, name, meaning]) => <span key={level} title={tr(meaning)}>
      <span className={`space-safety-dot ${level}`} /> {tr(name)}
    </span>)}
  </div>;
}
