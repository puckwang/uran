// Agent 的指揮 (coordinates，docs/web/threads.md)：選項與確認；core 存檔時再檢查一次
import type { AgentView } from "../api/types";
import { farName, splitFar } from "./hostScope";

/** 其他主機的 Agent 寫成 `<主機>:<Agent>`；「全部」只包含這台的 */
export const isFar = (name: string): boolean => splitFar(name)[0] !== null;

/** 一個 Agent 最多能指揮幾個 Agent (core 的 `MAX_COORDINATES`) */
export const MAX_COORDINATES = 16;

export const COORDINATE_HELP = "Thread 可以用自己或下面勾選的 Agent，權限依那個 Agent 的設定。";

/** 可指揮的選項：設定中的其他 Agent (依名稱排序) */
export function coordinateOptions(agents: readonly AgentView[], self: string): string[] {
  return agents
    .filter((a) => a.configured && a.name !== self)
    .map((a) => a.name)
    .sort();
}

/** 加入的主機的 Agent (依主機、名稱排序) */
export function farOptions(hosts: readonly { host: string | null; data: readonly AgentView[] | null }[]): string[] {
  return hosts.flatMap((h) => (h.host === null ? [] : coordinateOptions(h.data ?? [], "").map((n) => farName(h.host!, n)))).sort();
}

/** 對象清單 (`coordinates`、`handoff_to`)：這台的全部、勾選的、不行；其他主機的一律逐一勾選 */
export type Scope = "none" | "picked" | "all";

export function readTargets(names: readonly string[]): { scope: Scope; picked: string[] } {
  const picked = names.filter((n) => n !== "*");
  return { scope: names.includes("*") ? "all" : picked.length > 0 ? "picked" : "none", picked };
}

export function writeTargets(scope: Scope, picked: readonly string[]): string[] {
  if (scope === "none") return [];
  return scope === "all" ? ["*", ...picked.filter(isFar).sort()] : [...picked].sort();
}

/** 多出來的對象；`*` 為這台的全部 */
export function addedTargets(before: readonly string[], after: readonly string[]): string[] {
  const all = before.includes("*");
  return after.filter((n) => !before.includes(n) && (isFar(n) || !all));
}
