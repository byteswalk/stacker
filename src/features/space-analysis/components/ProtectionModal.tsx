import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import { useI18n } from "../../../i18n";
import { Modal, operationWasCancelled, useToast } from "../../../ui";
import { KNOWN_ITEM_NAMES } from "../knownNames";
import { addProtection, listProtection, removeProtection, type ProtectionRule, type ProtectionView } from "../protection";

/** The folders and cache categories no cleanup may delete, and where to add or drop them. */
export function ProtectionModal({ onClose }: { onClose: () => void }) {
  const { tr } = useI18n();
  const toast = useToast();
  const [view, setView] = useState<ProtectionView | null>(null);
  const [broken, setBroken] = useState(false);
  const [category, setCategory] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    listProtection().then(setView).catch(() => setBroken(true));
  }, []);

  const categoryName = (id: string) => {
    const key = view?.categories.find((c) => c.id === id)?.nameKey ?? "";
    return tr(KNOWN_ITEM_NAMES[key] ?? id);
  };

  async function run(work: () => Promise<ProtectionView>) {
    setBusy(true);
    try {
      setView(await work());
      return true;
    } catch {
      toast(tr("保存保护名单失败，请重试。"), "err");
      return false;
    } finally {
      setBusy(false);
    }
  }

  async function addFolder() {
    try {
      const chosen = await open({ directory: true, multiple: false, title: tr("选择要保护的文件夹") });
      if (typeof chosen === "string" && chosen) await run(() => addProtection("path", chosen));
    } catch (error) {
      if (!operationWasCancelled(error)) toast(tr("无法打开目录选择器，请重试。"), "err");
    }
  }

  async function addCategory() {
    if (await run(() => addProtection("category", category))) setCategory("");
  }

  const label = (rule: ProtectionRule) => rule.kind === "category" ? categoryName(rule.value) : rule.value;
  const taken = new Set(view?.rules.filter((r) => r.kind === "category").map((r) => r.value));

  return (
    <Modal wide title={tr("保护名单")} icon="ti-shield-lock" onClose={busy ? undefined : onClose}
      sub={tr("名单里的文件夹和缓存类别，手动清理和空间不足自动清理都不会删除。")}>
      {broken ? (
        <div className="banner red">
          <i className="ti ti-alert-triangle lead" />
          <div className="bt">{tr("保护名单读取失败。修好或删除 space-protection.json 之前，磁盘清理不会删除任何东西。")}</div>
        </div>
      ) : (
        <>
          <div className="protection-actions">
            <button className="gh sm" disabled={busy || !view} onClick={addFolder}>
              <i className="ti ti-folder-plus" /> {tr("添加文件夹")}
            </button>
            <select value={category} disabled={busy || !view} onChange={(e) => setCategory(e.target.value)} aria-label={tr("选择缓存类别")}>
              <option value="">{tr("选择缓存类别…")}</option>
              {view?.categories.filter((c) => !taken.has(c.id)).map((c) => (
                <option key={c.id} value={c.id}>{tr(KNOWN_ITEM_NAMES[c.nameKey] ?? c.id)}</option>
              ))}
            </select>
            <button className="gh sm" disabled={busy || !category} onClick={() => void addCategory()}>
              <i className="ti ti-plus" /> {tr("添加类别")}
            </button>
          </div>
          {view && view.rules.length === 0 && (
            <div className="space-analysis-empty">{tr("还没有受保护的内容。也可以在清理列表的行上直接点锁形按钮。")}</div>
          )}
          <div className="protection-list">
            {view?.rules.map((rule) => (
              <div className="protection-row" key={`${rule.kind}:${rule.value}`}>
                <i className={`ti ${rule.kind === "category" ? "ti-box" : "ti-folder"}`} />
                <div className="protection-copy">
                  <strong title={label(rule)}>{label(rule)}</strong>
                  <span>
                    {rule.kind === "category" ? tr("整个缓存类别") : tr("文件夹或文件")}
                    {rule.missing && <> · <em className="warn">{tr("路径已不存在")}</em></>}
                    {rule.note && <> · {rule.note}</>}
                    {rule.addedAt > 0 && <> · {new Date(rule.addedAt * 1000).toLocaleDateString()}</>}
                  </span>
                </div>
                <button className="gh sm" disabled={busy} onClick={() => void run(() => removeProtection(rule.kind, rule.value))}>
                  {tr("取消保护")}
                </button>
              </div>
            ))}
          </div>
        </>
      )}
    </Modal>
  );
}
