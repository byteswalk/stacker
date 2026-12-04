import { useState } from "react";
import { useI18n } from "../../../i18n";
import { Modal, useToast } from "../../../ui";
import { formatSpaceBytes as bytes } from "../../space-analysis/components/SpaceOverview";
import { saveLeftoverSettings } from "../api";
import { formatAge } from "../sessionsView";
import { errorMessage, type LeftoverSettings } from "../types";

type Draft = Pick<LeftoverSettings, "inactiveDays" | "checkpointDays" | "slim" | "slimDays" | "auto">;
const draftOf = (s: LeftoverSettings): Draft => ({ inactiveDays: s.inactiveDays, checkpointDays: s.checkpointDays, slim: s.slim, slimDays: s.slimDays, auto: s.auto });

function Days({ value, onChange, label }: { value: number; onChange: (days: number) => void; label: string }) {
  return <input className="ip leftovers-days" type="number" min={1} max={365} value={value} aria-label={label}
    onChange={(e) => onChange(Math.min(365, Math.max(1, Number(e.target.value) || 1)))} />;
}

type Props = { settings: LeftoverSettings; onSaved: () => void; onClose: () => void };

export function SpaceSettings({ settings, onSaved, onClose }: Props) {
  const { tr: t } = useI18n();
  const toast = useToast();
  const [draft, setDraft] = useState<Draft>(() => draftOf(settings));
  const [saving, setSaving] = useState(false);
  const [now] = useState(() => Date.now() / 1000);
  const dirty = JSON.stringify(draft) !== JSON.stringify(draftOf(settings));

  async function save() {
    setSaving(true);
    try {
      await saveLeftoverSettings(draft);
      toast(t("设置已保存，正在按新设置重新查找"), "ok");
      onSaved();
      onClose();
    } catch (e) { toast(t(errorMessage(e)), "err"); }
    finally { setSaving(false); }
  }

  const lastAuto = settings.autoLastRun
    ? settings.autoLastError
      ? `${t("上次自动清理失败")}：${t(errorMessage(settings.autoLastError))}`
      : `${t("上次自动清理")} ${t(formatAge(settings.autoLastRun, now))}，${t("释放")} ${bytes(settings.autoLastFreed)}`
    : "";

  const footer = <>
    <button className="gh sm" onClick={onClose}>{t("取消")}</button>
    <button className="pr sm" disabled={!dirty || saving} onClick={() => void save()}><i className="ti ti-device-floppy" />{t("保存设置")}</button>
  </>;

  return <Modal title={t("空间设置")} icon="ti-settings" onClose={onClose} footer={footer}>
    <div className="leftovers-settings sp-settings">
      <label>{t("项目闲置")} <Days value={draft.inactiveDays} label={t("项目闲置天数")} onChange={(inactiveDays) => setDraft({ ...draft, inactiveDays })} /> {t("天后清编译产物和临时目录")}</label>
      <label>{t("检查点保留")} <Days value={draft.checkpointDays} label={t("检查点保留天数")} onChange={(checkpointDays) => setDraft({ ...draft, checkpointDays })} /> {t("天")}</label>
      <label title={t("把会话记录里的截图缩小到模型实际接收的尺寸（Claude 长边 1568，Codex 短边 768），格式不变、文字全留，模型看到的内容不变。")}>
        <input type="checkbox" checked={draft.slim} onChange={(e) => setDraft({ ...draft, slim: e.target.checked })} /> {t("自动压缩旧会话的截图")}
      </label>
      <label className="sp-settings-sub">
        {t("超过 {n} 天没动的会话").split("{n}")[0]}
        <Days value={draft.slimDays} label={t("截图压缩天数")} onChange={(slimDays) => setDraft({ ...draft, slimDays })} />
        {t("超过 {n} 天没动的会话").split("{n}")[1]}
      </label>
      <label title={t("每天最多一次，只清默认勾选的项；有程序在用的目录会跳过。")}>
        <input type="checkbox" checked={draft.auto} onChange={(e) => setDraft({ ...draft, auto: e.target.checked })} /> {t("每天自动清理")}
      </label>
      {lastAuto && <span className="s dim">{lastAuto}</span>}
    </div>
  </Modal>;
}
