import { useEffect, useState } from "react";
import { invoke } from "../../invoke";

export type ProtectionKind = "path" | "category";
export type ProtectionRule = { kind: ProtectionKind; value: string; note: string | null; addedAt: number; missing: boolean };
export type ProtectionView = { rules: ProtectionRule[]; categories: { id: string; nameKey: string }[] };

/** Fired after the list changes, so every list on the page reads its locks again. */
export const PROTECTION_CHANGED = "stacker:protection-changed";

function changed(view: ProtectionView): ProtectionView {
  window.dispatchEvent(new Event(PROTECTION_CHANGED));
  return view;
}

export const listProtection = () => invoke<ProtectionView>("space_protection_list");
export const addProtection = (kind: ProtectionKind, value: string, note?: string) =>
  invoke<ProtectionView>("space_protection_add", { kind, value, note: note ?? null }).then(changed);
export const removeProtection = (kind: ProtectionKind, value: string) =>
  invoke<ProtectionView>("space_protection_remove", { kind, value }).then(changed);
export const protectionMarks = (paths: string[]) => invoke<boolean[]>("space_protection_marks", { paths });

export function pathsToMarks(paths: string[], flags: boolean[]): Set<string> {
  return new Set(paths.filter((_, i) => flags[i] === true));
}

/**
 * Which of these paths the protection list covers. `broken` means the list could not be read:
 * every path then counts as protected, so the page locks every cleanup rather than offering
 * everything.
 */
export function useProtectionMarks(paths: string[]): { marks: Set<string>; broken: boolean } {
  const [state, setState] = useState<{ marks: Set<string>; broken: boolean }>({ marks: new Set(), broken: false });
  const [epoch, setEpoch] = useState(0);
  const key = paths.join("\n");
  useEffect(() => {
    const bump = () => setEpoch((n) => n + 1);
    window.addEventListener(PROTECTION_CHANGED, bump);
    return () => window.removeEventListener(PROTECTION_CHANGED, bump);
  }, []);
  useEffect(() => {
    if (!key) { setState({ marks: new Set(), broken: false }); return; }
    let alive = true;
    const list = key.split("\n");
    protectionMarks(list)
      .then((flags) => { if (alive) setState({ marks: pathsToMarks(list, flags), broken: false }); })
      .catch(() => { if (alive) setState({ marks: new Set(list), broken: true }); });
    return () => { alive = false; };
  }, [key, epoch]);
  return state;
}

/**
 * Protects or unprotects one path from a list row. Unprotecting a path that stays protected
 * (a folder above it or its cache category is on the list) returns false, so the row can say
 * where to go instead.
 */
export async function toggleProtection(path: string, protectedNow: boolean): Promise<boolean> {
  if (!protectedNow) {
    await addProtection("path", path);
    return true;
  }
  await removeProtection("path", path);
  const [still] = await protectionMarks([path]);
  return !still;
}
