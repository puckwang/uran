// Agent 的指揮 (coordinates，docs/web/threads.md)：選項與確認；core 存檔時再檢查一次
import type { AgentView } from "../api/types";

/** 一個 Agent 最多能指揮幾個 Agent (core 的 `MAX_COORDINATES`) */
export const MAX_COORDINATES = 16;

export const COORDINATE_HELP = "這個 Agent 在對話中可以開 Thread，把工作交給勾選的 Agent，並在 Thread 回合結束時被喚醒。Thread 用它自己 Agent 的權限，權限詢問只問你。";

/** 可指揮的選項：設定中的其他 Agent (依名稱排序) */
export function coordinateOptions(agents: readonly AgentView[], self: string): string[] {
  return agents
    .filter((a) => a.configured && a.name !== self)
    .map((a) => a.name)
    .sort();
}

/** 新增的可指揮 Agent (放寬，存檔前確認) */
export function addedCoordinates(before: readonly string[], after: readonly string[]): string[] {
  return after.filter((n) => !before.includes(n));
}
