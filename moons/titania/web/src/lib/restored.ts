// 從備份還原後先暫停的事 (docs/backup.md)：可能在備份之後已經做過，由你決定要不要繼續。

import type { RestoredView } from "../api/types";
import { POLL } from "../components/OverviewContext";
import type { OnHost } from "./hostScope";
import { useMerged } from "./hosts";

const KIND = new Map([
  ["message", "你排入的訊息"],
  ["thread", "Thread 的訊息"],
  ["notice", "給 Agent 的通知"],
  ["agent", "其他 Agent 的訊息"],
  ["quota", "配額重置後續跑"],
  ["schedule", "排程"],
  ["wake", "喚醒"],
  ["watch", "盯 MR"],
  ["flow", "流程"],
  ["task", "任務"],
]);
export const restoredKind = (k: string): string => KIND.get(k) ?? k;

export const useRestored = () => useMerged<RestoredView>("/api/restored", { ...POLL, keep: true });

/** 每台一張卡片；`null` 為這台電腦 */
export function byHost(list: readonly OnHost<RestoredView>[] | null): { host: string | null; items: OnHost<RestoredView>[] }[] {
  const out = new Map<string | null, OnHost<RestoredView>[]>();
  for (const r of list ?? []) out.set(r.host ?? null, [...(out.get(r.host ?? null) ?? []), r]);
  return [...out].map(([host, items]) => ({ host, items }));
}
