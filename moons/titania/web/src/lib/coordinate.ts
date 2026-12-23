// Agent 的指揮 (coordinates，docs/web/threads.md)：選項與確認；core 存檔時再檢查一次
import type { AgentView } from "../api/types";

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
