// 對話提到的檔案還在不在 (docs/web/chats.md「檔案」)：畫面上的路徑收集起來一次問，只有確定不在的才不能點。
// 回合結束、回到這個分頁時重問；不知道 (容器沒有在執行、連不上那一台) 時維持原樣。

import { useEffect, useSyncExternalStore } from "react";
import type { FilesThere } from "../api/types";
import { clean } from "./text";
import { apiOn, useHost, type HostName } from "./hosts";

/** 一次問幾個 (core 的上限) */
export const BATCH = 50;
/** 等畫面上的路徑都出現再問 */
const WAIT_MS = 50;

interface Asked {
  host: HostName;
  chat: string;
  path: string;
  there: boolean | null;
  /** 畫面上有幾處 */
  uses: number;
}

const files = new Map<string, Asked>();
const listeners = new Set<() => void>();
const due = new Set<string>();
let timer: ReturnType<typeof setTimeout> | undefined;

const keyOf = (host: HostName, chat: string, path: string): string => JSON.stringify([host, chat, path]);
const changed = () => listeners.forEach((l) => l());

/** 依主機與對話分批 */
export function batches<T extends { host: HostName; chat: string }>(list: readonly T[]): T[][] {
  const by = new Map<string, T[]>();
  for (const x of list) {
    const k = keyOf(x.host, x.chat, "");
    by.set(k, [...(by.get(k) ?? []), x]);
  }
  return [...by.values()].flatMap((all) => Array.from({ length: Math.ceil(all.length / BATCH) }, (_, i) => all.slice(i * BATCH, (i + 1) * BATCH)));
}

async function ask(list: readonly Asked[]): Promise<void> {
  const { host, chat } = list[0]!;
  try {
    const { there } = await apiOn(host)<FilesThere>("/api/chats/files", { method: "POST", body: { id: chat, paths: list.map((x) => x.path) } });
    // 這次不知道的留著上次的答案
    list.forEach((x, i) => (x.there = there[i] ?? x.there));
    changed();
  } catch {
    // 查不到時照原樣可以點，打開後由檔案檢視說明原因
  }
}

function later(key: string): void {
  due.add(key);
  timer ??= setTimeout(() => {
    timer = undefined;
    const list = [...due].flatMap((k) => files.get(k) ?? []).filter((x) => x.uses > 0);
    due.clear();
    // 一批接著一批：不同時在容器裡執行很多個
    void batches(list).reduce((p, b) => p.then(() => ask(b)), Promise.resolve());
  }, WAIT_MS);
}

/** 重問畫面上的 (檔案可能剛寫好或刪掉) */
export function recheckFiles(): void {
  for (const [k, x] of files) if (x.uses > 0) later(k);
}

/** 打開時才發現在不在 */
export function noteFile(host: HostName, chat: string, path: string, there: boolean): void {
  const x = files.get(keyOf(host, chat, path));
  if (!x || x.there === there) return;
  x.there = there;
  changed();
}

globalThis.document?.addEventListener("visibilitychange", () => !document.hidden && recheckFiles());

const watch = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};

/** core 收的路徑：不合格的一個會讓整批都查不到 */
export const canAsk = (path: string): boolean => path === path.normalize("NFC") && path === clean(path) && !/[\n\t]/.test(path);

/** 確定不在；`chat` 為 null 時不問 */
export function useFileGone(chat: string | null, path: string): boolean {
  const host = useHost();
  const key = keyOf(host, chat ?? "", path);
  useEffect(() => {
    if (chat === null || !canAsk(path)) return;
    const x = files.get(key) ?? { host, chat, path, there: null, uses: 0 };
    x.uses += 1;
    files.set(key, x);
    if (x.uses === 1) later(key);
    return () => {
      x.uses -= 1;
      // 留著答案：捲回來時不閃動。太多時清掉不在畫面上的
      if (files.size > 2000) for (const [k, y] of files) if (y.uses === 0) files.delete(k);
    };
  }, [key]);
  return useSyncExternalStore(watch, () => files.get(key)?.there === false, () => false);
}
