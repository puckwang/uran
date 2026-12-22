// 對話的「完成未讀」：回合結束 (閒置、待審查、失敗) 後你還沒打開過的對話，在左側清單標出 (docs/web/chats.md)。
// 只存在這個瀏覽器 (localStorage)：每段對話看過時的 updated_ms；第一次使用時以當下為基準 (之前的都算看過)。

import { useSyncExternalStore } from "react";
import { loadPref, savePref } from "./prefs";

const KEY = "uran.chats.seen";
/** 記住的對話數上限 (超過時丟掉最舊的) */
export const SEEN_MAX = 300;

export interface Seen {
  /** 第一次使用的時間：沒記錄的對話以它判斷 */
  base: number;
  /** 對話 id → 看過時的 updated_ms */
  ids: Record<string, number>;
}

/** 回合已結束的狀態 */
const FINISHED = new Set(["idle", "review", "failed"]);

/** localStorage 的內容 → Seen；不認得時以 now 為基準重新開始 */
export function parseSeen(raw: string | null, now: number): Seen {
  try {
    const v = JSON.parse(raw ?? "") as unknown;
    if (typeof v === "object" && v !== null) {
      const { base, ids } = v as Record<string, unknown>;
      if (typeof base === "number" && Number.isFinite(base) && typeof ids === "object" && ids !== null && !Array.isArray(ids)) {
        const out: Record<string, number> = Object.create(null) as Record<string, number>;
        for (const [k, n] of Object.entries(ids)) if (typeof n === "number" && Number.isFinite(n)) out[k] = n;
        return { base, ids: out };
      }
    }
  } catch {
    // 不認得：重新開始
  }
  return { base: now, ids: Object.create(null) as Record<string, number> };
}

/** 回合結束後還沒看過 (目前開著的對話不算) */
export function isUnread(c: { id: string; state: string; updated_ms: number }, seen: Seen, current: string | null): boolean {
  if (c.id === current || !FINISHED.has(c.state)) return false;
  return c.updated_ms > (Object.hasOwn(seen.ids, c.id) ? seen.ids[c.id]! : seen.base);
}

/**
 * 記下看過 (只往後)；沒變時回傳原物件。超過上限時丟掉最舊的，基準提高到丟掉的時間
 * (丟掉的對話不會變回未讀；代價是比它更舊、沒記錄的對話也算看過)
 */
export function markSeen(seen: Seen, id: string, ms: number): Seen {
  const before = Object.hasOwn(seen.ids, id) ? seen.ids[id]! : seen.base;
  if (ms <= before) return seen;
  return keepNewest(seen.base, { ...seen.ids, [id]: ms });
}

function keepNewest(from: number, seen: Record<string, number>): Seen {
  const all = Object.entries(seen).sort((a, b) => b[1] - a[1]);
  const ids = Object.create(null) as Record<string, number>;
  for (const [k, n] of all.slice(0, SEEN_MAX)) ids[k] = n;
  const base = all.slice(SEEN_MAX).reduce((b, [, n]) => Math.max(b, n), from);
  return { base, ids };
}

/** 合併另一個視窗存的紀錄 (各取較晚的)；沒有新的時回傳原物件 */
export function mergeSeen(seen: Seen, other: Seen): Seen {
  const newer = Object.entries(other.ids).filter(([k, n]) => n > (Object.hasOwn(seen.ids, k) ? seen.ids[k]! : seen.base));
  if (newer.length === 0 && other.base <= seen.base) return seen;
  return keepNewest(Math.max(seen.base, other.base), { ...seen.ids, ...Object.fromEntries(newer) });
}

let value: Seen | null = null;
const listeners = new Set<() => void>();
const get = (): Seen => {
  if (value === null) {
    const raw = loadPref(KEY);
    value = parseSeen(raw, Date.now());
    // 第一次：存下基準，之後重新整理才不會把關掉期間完成的當作看過
    if (raw === null) savePref(KEY, JSON.stringify(value));
  }
  return value;
};
/** 讀入其他視窗存的紀錄；沒有 (登出時清除) 時照舊 */
const pull = () => {
  const raw = loadPref(KEY);
  const next = raw === null ? get() : mergeSeen(get(), parseSeen(raw, 0));
  if (next === value) return;
  value = next;
  for (const l of listeners) l();
};
const onStorage = (e: StorageEvent) => {
  if (e.key === KEY) pull();
};
const subscribe = (l: () => void) => {
  if (listeners.size === 0) window.addEventListener("storage", onStorage);
  listeners.add(l);
  return () => {
    listeners.delete(l);
    if (listeners.size === 0) window.removeEventListener("storage", onStorage);
  };
};

/** 看過的紀錄與「記下看過」 */
export function useSeen(): [Seen, (id: string, ms: number) => void] {
  const seen = useSyncExternalStore(subscribe, get, get);
  const mark = (id: string, ms: number) => {
    // 先併入其他視窗的紀錄，存回時才不會蓋掉
    pull();
    const next = markSeen(get(), id, ms);
    if (next === value) return;
    value = next;
    savePref(KEY, JSON.stringify(next));
    for (const l of listeners) l();
  };
  return [seen, mark];
}
