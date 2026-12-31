// 處理中 (`claimed`) 的任務實際上有沒有在執行：Agent 沒標完成時任務一直是 `claimed`，畫面看處理它的對話或 session。
// 資料來自 Shell 已讀的 `/api/auto`，任務頁與 GitLab 頁共用

import { createContext, useCallback, useContext } from "react";
import type { AutoActive, AutoStatusView, ChatView } from "../api/types";
import { hostKey, hostOf, useHost, type HostName, type OnHost } from "./hostScope";
import { taskLabel, type Label } from "./labels";

/** 停下的狀態：回合結束後沒有東西在跑，也不會自己接著做 */
const RESTED: readonly string[] = ["idle", "review", "failed", "stuck"];
export const isRested = (state: string | undefined): boolean => state !== undefined && RESTED.includes(state);

/** 停下的任務數 (core 列出的最近 100 筆內) */
export const restedCount = (auto: Pick<AutoStatusView, "active">): number => (auto.active ?? []).filter((t) => isRested(t.state)).length;

const PHASE: Record<string, Label> = {
  queued: { text: "已排入", tone: "off" },
  waiting: { text: "等你回答", tone: "warn" },
  quota: { text: "等配額重置", tone: "off" },
  review: { text: "待審查", tone: "ok" },
  idle: { text: "閒置", tone: "off" },
  // 與任務本身的「失敗」分開：任務還沒結束，可以接著做
  failed: { text: "回合失敗", tone: "bad" },
  stuck: { text: "卡住", tone: "bad" },
};

/** 任務的狀態：處理中的依 `phase` 顯示實際的狀態；沒有 (任務回合、讀取中) 時照任務的狀態 */
export const phaseLabel = (status: string, phase: string | undefined): Label => (status === "claimed" && phase !== undefined && Object.hasOwn(PHASE, phase) ? PHASE[phase]! : taskLabel(status));

export type Phases = ReadonlyMap<string, AutoActive["state"] | string>;

/** 各台的任務 → 狀態。core 只列最近 100 筆：之外的 Thread 任務看那段 Thread (一對一) */
export function taskPhases(autos: readonly { host: HostName; data: AutoStatusView | null }[], chats: readonly OnHost<Pick<ChatView, "task_id" | "parent" | "state">>[]): Phases {
  const out = new Map<string, string>();
  for (const c of chats) if (c.parent && c.task_id != null && c.state !== "closed") out.set(hostKey(c.host, c.task_id), c.state);
  for (const { host, data } of autos) for (const t of data?.active ?? []) out.set(hostKey(host ?? undefined, t.task_id), t.state);
  return out;
}

export const TaskPhases = createContext<Phases>(new Map());

/** 查一個任務的狀態 (`host` 相對於目前的畫面) */
export function useTaskPhase(): (t: OnHost<{ id: number }>) => string | undefined {
  const phases = useContext(TaskPhases);
  const scope = useHost();
  return useCallback((t) => phases.get(hostKey(hostOf(scope, t) ?? undefined, t.id)), [phases, scope]);
}
