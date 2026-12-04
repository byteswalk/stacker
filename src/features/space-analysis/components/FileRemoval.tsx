import { useEffect, useMemo, useState, type ReactNode } from "react";
import { invoke } from "../../../invoke";
import { useI18n } from "../../../i18n";
import { ConfirmModal, useToast } from "../../../ui";
import { formatSpaceBytes } from "./SpaceOverview";
import { useProtectionMarks } from "../protection";

export type FileToRemove = { path: string; bytes: number };
type RemovalResult = { removed: number; releasedBytes: number; failures: { path: string; reason: string }[] };

/** The disk cards listen for this to read the volumes again. */
export const VOLUMES_CHANGED = "stacker:volumes-changed";

const REASONS: Record<string, string> = {
  protected: "系统或程序目录里的文件不能在这里删除",
  changed: "文件在扫描后变过，已跳过",
  missing: "文件已经不在了",
  userProtected: "在保护名单里，已跳过",
  protectionUnreadable: "保护名单读取失败，没有删除",
};

/**
 * Which of these paths stay put: under Windows, a program's folder and the like, or on the
 * user's protection list (all of them, when that list cannot be read).
 */
export function useProtectedPaths(paths: string[]): Set<string> {
  const [protectedPaths, setProtected] = useState<Set<string>>(new Set());
  const user = useProtectionMarks(paths);
  const key = paths.join("\n");
  useEffect(() => {
    if (!key) { setProtected(new Set()); return; }
    let alive = true;
    const list = key.split("\n");
    invoke<boolean[]>("space_protected_paths", { paths: list })
      .then((flags) => { if (alive) setProtected(new Set(list.filter((_, i) => flags[i]))); })
      .catch(() => { if (alive) setProtected(new Set()); });
    return () => { alive = false; };
  }, [key]);
  return useMemo(() => new Set([...protectedPaths, ...user.marks]), [protectedPaths, user.marks]);
}

/** The words for files, or for whole project folders. */
const WORDS = {
  files: {
    recycled: "已移到回收站 {count} 个文件（{size}），清空回收站后释放空间",
    deleted: "已彻底删除 {count} 个文件，释放 {size}",
    picked: "已选 {count} 个 · {size}",
    none: "勾选要删除的文件",
    confirmDelete: "彻底删除选中的 {count} 个文件（{size}），不经过回收站，删了就找不回来。",
    confirmRecycle: "把选中的 {count} 个文件（{size}）移到回收站。在回收站里还能还原；清空回收站后才真正释放空间。",
  },
  folders: {
    recycled: "已把 {count} 个项目移到回收站（{size}），清空回收站后释放空间",
    deleted: "已彻底删除 {count} 个项目，释放 {size}",
    picked: "已选 {count} 个项目 · {size}",
    none: "勾选要删除的项目",
    confirmDelete: "彻底删除选中的 {count} 个项目的整个目录（{size}），包括源码，不经过回收站，删了就找不回来。",
    confirmRecycle: "把选中的 {count} 个项目的整个目录（{size}）移到回收站，包括源码。在回收站里还能还原；清空回收站后才真正释放空间。",
  },
};

/** The bar under a list: how much is picked, and the one button that moves it to the Recycle Bin. */
/**
 * Files or folders that left the disk (removed here, or replaced by a compressed copy). Other
 * lists drop them: the duplicates list must not still count a copy that is gone as the one
 * that stays.
 */
export const FILES_GONE = "stacker-space-files-gone";

export function RecycleBar({ files, extra, onDone, folders = false }: {
  files: FileToRemove[];
  /** Controls of the list's own, shown before the count (select all, smart select). */
  extra?: ReactNode;
  onDone: (removed: string[]) => void;
  /** Whole folders (projects) rather than files. */
  folders?: boolean;
}) {
  const words = folders ? WORDS.folders : WORDS.files;
  const { tr } = useI18n();
  const toast = useToast();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  // The Recycle Bin keeps the space until it is emptied; deleting outright frees it now.
  const [permanent, setPermanent] = useState(false);
  const total = files.reduce((sum, file) => sum + file.bytes, 0);

  async function run() {
    setBusy(true);
    try {
      const result = folders
        ? await invoke<RemovalResult>("space_recycle_folders", { folders: files, permanent })
        : await invoke<RemovalResult>("space_recycle_files", { files, permanent });
      const failed = new Set(result.failures.map((f) => f.path));
      const gone = files.map((f) => f.path).filter((path) => !failed.has(path));
      onDone(gone);
      window.dispatchEvent(new Event(VOLUMES_CHANGED));
      window.dispatchEvent(new CustomEvent<string[]>(FILES_GONE, { detail: gone }));
      if (!result.failures.length) {
        toast(tr(permanent ? words.deleted : words.recycled)
          .replace("{count}", String(result.removed)).replace("{size}", formatSpaceBytes(result.releasedBytes)), "ok");
      } else {
        const first = result.failures[0];
        toast(tr("移走 {count} 个，{failed} 个没动：").replace("{count}", String(result.removed)).replace("{failed}", String(result.failures.length))
          + tr(REASONS[first.reason] ?? first.reason), result.removed ? "info" : "err");
      }
    } catch (e) {
      toast(String(e), "err");
    } finally {
      setBusy(false);
      setConfirming(false);
    }
  }

  return <div className="recycle-bar float-bar">
    {extra}
    <span className="recycle-bar-count">{files.length
      ? tr(words.picked).replace("{count}", String(files.length)).replace("{size}", formatSpaceBytes(total))
      : tr(words.none)}</span>
    <button className="pr sm" disabled={!files.length || busy} onClick={() => { setPermanent(false); setConfirming(true); }}>
      <i className={"ti " + (busy ? "ti-loader spin" : "ti-trash")} /> {tr("删除所选")}{files.length ? ` (${files.length})` : ""}
    </button>
    {confirming && <ConfirmModal title={tr(permanent ? "彻底删除" : "移到回收站")} icon="ti-trash" danger busy={busy}
      confirmLabel={tr(permanent ? "彻底删除" : "移到回收站")}
      message={<>
        <div>{tr(permanent ? words.confirmDelete : words.confirmRecycle)
          .replace("{count}", String(files.length)).replace("{size}", formatSpaceBytes(total))}</div>
        {/* Whole folders are named: a count alone does not show that a project is a parent folder. */}
        {folders && <ul className="recycle-confirm-paths">
          {files.slice(0, 8).map((file) => <li key={file.path}><code title={file.path}>{file.path}</code></li>)}
          {files.length > 8 && <li>{tr("…另有 {count} 个").replace("{count}", String(files.length - 8))}</li>}
        </ul>}
        <label className="recycle-permanent">
          <input type="checkbox" checked={permanent} onChange={(e) => setPermanent(e.target.checked)} />
          {tr("直接彻底删除（不进回收站，立即释放空间）")}
        </label>
      </>}
      onConfirm={() => void run()} onClose={() => setConfirming(false)} />}
  </div>;
}
