// 總覽資料：頂層依使用者設定的間隔輪詢 (預設 10 秒)，總覽頁與導覽的待核准數共用

import { createContext, useContext, type ReactNode } from "react";
import type { Overview } from "../api/types";
import { useApi, type ApiState } from "../lib/useApi";

/** 背景輪詢 (間隔為設定 → WebUI 的「自動重新整理」)：useApi 的選項 */
export const POLL = { poll: true } as const;

const Ctx = createContext<ApiState<Overview> | null>(null);

export function OverviewProvider({ children }: { children: ReactNode }) {
  const state = useApi<Overview>("/api/overview", POLL);
  return <Ctx.Provider value={state}>{children}</Ctx.Provider>;
}

export function useOverview(): ApiState<Overview> {
  const v = useContext(Ctx);
  if (!v) throw new Error("useOverview outside OverviewProvider");
  return v;
}
