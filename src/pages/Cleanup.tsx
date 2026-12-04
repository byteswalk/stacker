import { useEffect, useMemo, useState } from "react";
import { ScanHeader } from "../features/space-analysis/components/ScanHeader";
import { ScanLauncher } from "../features/space-analysis/components/ScanLauncher";
import { AnalysisTabs } from "../features/space-analysis/components/AnalysisTabs";
import { ScanSessions } from "../features/space-analysis/components/ScanSessions";
import { cancelScan, startQuickScan, useSpaceScan } from "../features/space-analysis/store";
import type { KnownSpaceItem } from "../features/space-analysis/types";
import { quickScanView } from "../features/space-analysis/viewModel";
import { KNOWN_ITEM_NAMES } from "../features/space-analysis/knownNames";
import { useI18n } from "../i18n";
import { invoke } from "../invoke";
import { useNotifications } from "../notifications";
import { ConfirmModal, Modal, useToast } from "../ui";
import { useDragPick, setInSet } from "../dragPick";
import { addProtection, listProtection, toggleProtection, useProtectionMarks } from "../features/space-analysis/protection";
import { SafetyLegend } from "../features/space-analysis/components/SafetyLegend";

type CleanupCategory = "safe" | "history" | "temp" | "cautious";

type CacheItem = {
  /** The known cache's id (`cargo`, `npm`…), which is also its protectable category. */
  id: string;
  name: string;
  path: string;
  size: number;
  category: CleanupCategory;
  safety: string;
  safetyLabel: string;
  icon: string;
  av: string;
  canSelect: boolean;
};

type Translate = (value: string) => string;

const SAFETY_LABELS: Record<string, string> = {
  safe: "可安全清理",
  rebuildable: "可重新生成",
  needs_confirmation: "需要确认",
  view_only: "仅供查看",
};

function fmt(bytes: number) {
  if (bytes >= 1024 ** 3) return (bytes / 1024 ** 3).toFixed(1) + " GB";
  if (bytes >= 1024 ** 2) return (bytes / 1024 ** 2).toFixed(0) + " MB";
  if (bytes >= 1024) return (bytes / 1024).toFixed(0) + " KB";
  return bytes + " B";
}

function itemCategory(item: KnownSpaceItem): CleanupCategory {
  if (item.nameKey === "spaceAnalysis.known.jetbrainsHistory") return "history";
  if (
    item.nameKey === "spaceAnalysis.known.windowsTemp"
    || item.nameKey === "spaceAnalysis.known.userTemp"
  ) return "temp";
  return item.safety === "safe" ? "safe" : "cautious";
}

function itemVisuals(item: KnownSpaceItem): Pick<CacheItem, "icon" | "av"> {
  if (item.id === "gradle") return { icon: "ti-box", av: "gr" };
  if (item.id === "gomod") return { icon: "ti-brand-golang", av: "go" };
  if (item.id === "pnpm" || item.id === "npm") return { icon: "ti-brand-npm", av: "npm" };
  if (item.id === "cargo") return { icon: "ti-brand-rust", av: "rs" };
  if (item.id === "pip") return { icon: "ti-brand-python", av: "py" };
  if (item.id === "electron") return { icon: "ti-bolt", av: "el" };
  if (item.id === "playwright") return { icon: "ti-theater", av: "el" };
  if (item.id === "hf") return { icon: "ti-robot", av: "hf" };
  if (item.id === "m2repo") return { icon: "ti-feather", av: "mv2" };
  if (item.nameKey === "spaceAnalysis.known.jetbrainsHistory") return { icon: "ti-code", av: "st" };
  if (item.nameKey.endsWith("Temp")) return { icon: "ti-trash", av: "st" };
  return { icon: "ti-box", av: "st" };
}

function normalizeSafety(safety: string) {
  return safety.replaceAll("-", "_").replaceAll(" ", "_").toLowerCase();
}

function leafName(path: string) {
  return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

function toCacheItem(item: KnownSpaceItem, tr: Translate): CacheItem {
  const safety = normalizeSafety(item.safety);
  const sourceName = KNOWN_ITEM_NAMES[item.nameKey] ?? "已知空间项目";
  const name = item.nameKey === "spaceAnalysis.known.jetbrainsHistory"
    ? `${tr(sourceName)} · ${leafName(item.path)}`
    : tr(sourceName);
  return {
    id: item.id,
    name,
    path: item.path,
    size: item.bytes,
    category: itemCategory(item),
    safety,
    safetyLabel: tr(SAFETY_LABELS[safety] ?? "需要确认"),
    ...itemVisuals(item),
    canSelect: safety !== "view_only",
  };
}

export default function Cleanup() {
  const toast = useToast();
  const notices = useNotifications();
  const { locale, tr } = useI18n();
  const scan = useSpaceScan();
  const view = quickScanView(scan);
  const items = useMemo(
    () => scan.result?.items.map((item) => toCacheItem(item, tr)) ?? [],
    [scan.result, tr],
  );
  const [sel, setSel] = useState<Set<string>>(new Set());
  const { marks, broken } = useProtectionMarks(items.map((item) => item.path));
  const locked = (item: CacheItem) => broken || marks.has(item.path);
  const [categoryIds, setCategoryIds] = useState<Set<string>>(new Set());
  useEffect(() => {
    listProtection().then((view) => setCategoryIds(new Set(view.categories.map((c) => c.id)))).catch(() => undefined);
  }, []);
  // A protected row never stays picked, whether it started picked or became protected.
  useEffect(() => {
    setSel((old) => {
      const next = new Set([...old].filter((path) => !broken && !marks.has(path)));
      return next.size === old.size ? old : next;
    });
  }, [marks, broken, sel]);
  const [confirm, setConfirm] = useState<string[] | null>(null);
  const [actionBusy, setActionBusy] = useState(false);
  const [cleanupBusy, setCleanupBusy] = useState(false);
  const [aged, setAged] = useState<string | null>(null);
  const [agedDays, setAgedDays] = useState(90);
  const [agedStats, setAgedStats] = useState<{ count: number; size: number } | null>(null);
  const [agedBusy, setAgedBusy] = useState(false);

  useEffect(() => {
    setSel(new Set(
      scan.result?.items
        .filter((item) => normalizeSafety(item.safety) === "safe")
        .map((item) => item.path) ?? [],
    ));
  }, [scan.result]);

  async function cancelCurrentScan() {
    setActionBusy(true);
    try {
      await cancelScan();
    } catch {
      toast(tr("无法取消扫描，请重试。"), "err");
    } finally {
      setActionBusy(false);
    }
  }

  async function refreshAfterCleanup() {
    // The cleanup reminder is recounted now, not at the next background sweep.
    void notices.checkNow("cleanup-done").catch(() => undefined);
    try {
      await startQuickScan();
    } catch {
      toast(tr("清理已完成，但无法启动重新扫描。"), "err");
    }
  }

  async function del(paths: string[]) {
    setCleanupBusy(true);
    try {
      const freed = await invoke<number>("cleanup_delete", { paths });
      toast(`${tr("已释放")} ${fmt(freed)}`, "ok");
      setConfirm(null);
      await refreshAfterCleanup();
    } catch {
      toast(tr("清理失败，请重试。"), "err");
    } finally {
      setCleanupBusy(false);
    }
  }

  async function loadStats(path: string, days: number) {
    setAgedDays(days);
    setAgedStats(null);
    try {
      setAgedStats(await invoke<{ count: number; size: number }>("cleanup_aged_stats", { path, days }));
    } catch {
      toast(tr("统计失败，请重试。"), "err");
    }
  }

  async function openDirectory(path: string) {
    try {
      await invoke("space_open_directory", { path });
    } catch {
      toast(tr("无法打开文件夹。请确认路径仍然存在，并且当前账户拥有访问权限。"), "err");
    }
  }

  function openAged(path: string) {
    setAged(path);
    void loadStats(path, 90);
  }

  async function delAged() {
    if (!aged) return;
    setAgedBusy(true);
    try {
      const freed = await invoke<number>("cleanup_delete_aged", { path: aged, days: agedDays });
      toast(`${tr("已释放")} ${fmt(freed)}`, "ok");
      setAged(null);
      await refreshAfterCleanup();
    } catch {
      toast(tr("清理失败，请重试。"), "err");
    } finally {
      setAgedBusy(false);
    }
  }

  const safe = items.filter((item) => item.category === "safe");
  const history = items.filter((item) => item.category === "history");
  const temp = items.filter((item) => item.category === "temp");
  const cautious = items.filter((item) => item.category === "cautious");
  const total = scan.result?.totalBytes ?? items.reduce((sum, item) => sum + item.size, 0);
  const safeTotal = scan.result?.safelyReleasableBytes ?? safe.reduce((sum, item) => sum + item.size, 0);
  const selItems = items.filter((item) => sel.has(item.path));
  // The rows in the order shown, section by section.
  const ordered = [...safe, ...history, ...temp, ...cautious];
  const order = new Map(ordered.map((item, index) => [item.path, index]));
  const pick = useDragPick(ordered.map((item) => item.canSelect && !cleanupBusy && !locked(item) ? [item.path] : []), (path) => sel.has(path), (paths, on) => setSel((old) => setInSet(old, paths, on)));
  const selTotal = selItems.reduce((sum, item) => sum + item.size, 0);


  function categoryBadge(item: CacheItem) {
    if (item.category === "history") return <span className="bd w">{tr("历史版本")}</span>;
    if (item.category === "temp") return <span className="bd w">{tr("临时文件")}</span>;
    if (item.category === "cautious") return <span className="bd w">{tr("谨慎")}</span>;
    return null;
  }

  async function toggle(item: CacheItem) {
    try {
      if (!await toggleProtection(item.path, marks.has(item.path))) {
        toast(tr("这一项是因为上级文件夹或缓存类别受保护，请在保护名单里取消。"), "err");
      }
    } catch {
      toast(tr("保存保护名单失败，请重试。"), "err");
    }
  }

  async function protectCategory(item: CacheItem) {
    try {
      await addProtection("category", item.id);
    } catch {
      toast(tr("保存保护名单失败，请重试。"), "err");
    }
  }

  function row(item: CacheItem) {
    const agedClean = item.category === "cautious";
    const rowLocked = locked(item);
    return (
      <div className={`clrow mark-${item.category === "safe" ? "safe" : "caution"}${sel.has(item.path) ? " picked" : ""}`} key={item.path} {...pick.row(order.get(item.path) ?? -1)}>
        <input
          type="checkbox"
          className="ck2"
          checked={item.canSelect && !rowLocked && sel.has(item.path)}
          disabled={!item.canSelect || cleanupBusy || rowLocked}
          title={tr("按住拖过几行可以一起勾选；按住 Shift 点选一段")}
          aria-label={`${tr("选择清理项")}: ${item.name}`}
          {...pick.box(order.get(item.path) ?? -1)}
          onChange={(e) => pick.change(order.get(item.path) ?? -1, e.target.checked)}
        />
        <span className={`av ${item.av}`}><i className={`ti ${item.icon}`} /></span>
        <div className="ct2">
          <div className="ch" title={item.name}>
            <span className="ch-name">{item.name}</span>
            {categoryBadge(item)}
            {rowLocked && <span className="bd w"><i className="ti ti-lock" /> {tr("已保护")}</span>}
          </div>
          <div className="cs" title={item.path}>{item.path}</div>
        </div>
        <div className="csz" title={`${fmt(item.size)} · ${item.safetyLabel}`}>
          <div className="big">{fmt(item.size)}</div>
          <div className="small">{item.safetyLabel}</div>
        </div>
        {!broken && categoryIds.has(item.id) && !marks.has(item.path) && (
          <button
            type="button"
            className="space-icon-button"
            title={tr("保护整个类别：这类缓存在任何位置都不会被清理")}
            aria-label={`${tr("保护整个类别")}: ${item.name}`}
            onClick={() => void protectCategory(item)}
          >
            <i className="ti ti-shield-lock" />
          </button>
        )}
        {!broken && (
          <button
            type="button"
            className="space-icon-button"
            title={tr(marks.has(item.path) ? "取消保护" : "保护此项：手动清理和自动清理都不会删除")}
            aria-label={`${tr(marks.has(item.path) ? "取消保护" : "保护此项")}: ${item.name}`}
            onClick={() => void toggle(item)}
          >
            <i className={`ti ${marks.has(item.path) ? "ti-lock-open" : "ti-lock"}`} />
          </button>
        )}
        <button
          type="button"
          className="space-icon-button"
          title={tr("打开目录")}
          aria-label={`${tr("打开目录")}: ${item.name}`}
          onClick={() => void openDirectory(item.path)}
        >
          <i className="ti ti-folder-open" />
        </button>
        {item.canSelect && !rowLocked && (
          <button
            className="gh sm"
            disabled={cleanupBusy}
            onClick={() => agedClean ? openAged(item.path) : setConfirm([item.path])}
          >
            {agedClean ? tr("智能清理") : tr("清理")}
          </button>
        )}
      </div>
    );
  }

  const heroTitle = view.phase === "completed" && scan.result
    ? `${tr("可清理项共占用")} ${fmt(total)} · ${tr("可安全释放")} ${fmt(safeTotal)}`
    : tr(view.title);
  const idleDescription = notices.cleanupBytes > 0
    ? `${tr("后台估算可安全清理约")} ${fmt(notices.cleanupBytes)}${locale === "zh-CN" ? "。" : ". "}${tr("开始扫描后可查看完整清理项。")}`
    : tr(view.description);

  return (
    <>
      <ScanLauncher disabled={cleanupBusy} />
      <ScanSessions />
      <ScanHeader
        scan={scan}
        headline={view.phase === "completed" && scan.result ? heroTitle : undefined}
        idleDescription={idleDescription}
        actionBusy={actionBusy}
        onCancel={cancelCurrentScan}
        trailingAction={view.phase === "completed" && scan.request?.mode === "quick" ? (
          <button
            className="pr"
            disabled={cleanupBusy || sel.size === 0}
            onClick={() => setConfirm([...sel])}
          >
            <i className="ti ti-eraser" /> {tr("清理所选")}{locale === "zh-CN" ? `（${fmt(selTotal)}）` : ` (${fmt(selTotal)})`}
          </button>
        ) : null}
      />

      {view.phase === "completed"
        && scan.taskId
        && scan.request
        && scan.request.mode !== "quick"
        && <AnalysisTabs taskId={scan.taskId} request={scan.request} />}

      {view.phase === "completed" && items.length === 0 && scan.result && (
        <div className="stub">
          <div className="si"><i className="ti ti-circle-check" /></div>
          <h2>{tr("未发现可清理项")}</h2>
          <p>{tr("当前扫描范围内没有达到显示条件的缓存、历史版本或临时文件。")}</p>
        </div>
      )}
      {view.phase === "completed" && items.length > 0 && <SafetyLegend />}
      {broken && items.length > 0 && <div className="banner red"><i className="ti ti-alert-triangle lead" /><div className="bt">{tr("保护名单读取失败，清理已全部锁住。请在“保护名单”里查看。")}</div></div>}
      {safe.length > 0 && <div className="seclabel"><i className="ti ti-shield-check" style={{ color: "#6bcf86" }} /> {tr("可安全清理（纯缓存，删除后会自动重新获取）")}</div>}
      {safe.map(row)}
      {history.length > 0 && <div className="seclabel"><i className="ti ti-code" style={{ color: "#e4b450" }} /> {tr("开发工具历史版本（保留同产品最新版本）")}</div>}
      {history.map(row)}
      {temp.length > 0 && <div className="seclabel"><i className="ti ti-trash" style={{ color: "#e4b450" }} /> {tr("Windows 临时目录（超过 1 GB 才显示）")}</div>}
      {temp.map(row)}
      {cautious.length > 0 && <div className="seclabel"><i className="ti ti-alert-triangle" style={{ color: "#e4b450" }} /> {tr("谨慎清理（重新下载可能耗时较长）")}</div>}
      {cautious.map(row)}

      {confirm && (
        <ConfirmModal
          title={tr("确认清理")}
          icon="ti-eraser"
          message={<>{tr("将清理")} <b style={{ color: "var(--tx)" }}>{confirm.length} {tr("项")}</b>{locale === "zh-CN" ? "，" : "; "}{tr("预计释放")} <b style={{ color: "#6bcf86" }}>{fmt(items.filter((item) => confirm.includes(item.path)).reduce((sum, item) => sum + item.size, 0))}</b>{locale === "zh-CN" ? "。" : "."}<br />{tr("缓存和临时目录会清理目录内容；开发工具历史版本会删除旧版本目录；被系统占用的临时文件会自动跳过。")}</>}
          confirmLabel={cleanupBusy ? tr("清理中…") : tr("清理")}
          busy={cleanupBusy}
          onConfirm={() => del(confirm)}
          onClose={() => setConfirm(null)}
        />
      )}

      {aged && (
        <Modal
          wide
          title={tr("智能清理（按未访问时长）")}
          icon="ti-clock"
          onClose={() => !agedBusy && setAged(null)}
          footer={<>
            <button className="gh sm" disabled={agedBusy} onClick={() => setAged(null)}>{tr("取消")}</button>
            <button className="pr sm" disabled={agedBusy || !agedStats || agedStats.count === 0} onClick={delAged}>
              <i className="ti ti-eraser" /> {agedBusy ? tr("清理中…") : agedStats ? `${tr("清理")} ${fmt(agedStats.size)}` : tr("清理")}
            </button>
          </>}
        >
          <div className="cleanup-aged-path" title={aged}>{aged}</div>
          <div className="field">
            <label>{tr("清理超过以下天数未访问的文件")}</label>
            <div className="seg cleanup-aged-options">
              {[30, 90, 180, 365].map((days) => (
                <button key={days} className={agedDays === days ? "on" : ""} disabled={agedBusy} onClick={() => loadStats(aged, days)}>
                  {days >= 365 ? tr("1 年") : `${days} ${tr("天")}`}
                </button>
              ))}
            </div>
          </div>
          {!agedStats
            ? <div className="banner gray cleanup-aged-banner"><i className="ti ti-loader lead spin" /><div className="bt">{tr("统计中…")}</div></div>
            : <div className="banner blue cleanup-aged-banner"><i className="ti ti-chart-bar lead" /><div className="bt">{agedDays >= 365 ? tr("1 年") : `${agedDays} ${tr("天")}`} {tr("未访问的文件共")} <b>{agedStats.count} {tr("个")} · {tr("约")} {fmt(agedStats.size)}</b>{locale === "zh-CN" ? "。" : ". "}{tr("删除后若再次使用会自动重新获取。")}</div></div>}
        </Modal>
      )}
    </>
  );
}
