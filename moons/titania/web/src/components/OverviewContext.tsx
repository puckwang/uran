// 總覽資料：頂層每 10 秒輪詢一次，總覽頁與導覽的待核准數共用

import { createContext, useContext, type ReactNode } from "react";
import type { Overview } from "../api/types";
import { useApi, type ApiState } from "../lib/useApi";

export const OVERVIEW_INTERVAL_MS = 10_000;

const Ctx = createContext<ApiState<Overview> | null>(null);

export function OverviewProvider({ children }: { children: ReactNode }) {
  const state = useApi<Overview>("/api/overview", OVERVIEW_INTERVAL_MS);
  return <Ctx.Provider value={state}>{children}</Ctx.Provider>;
}

export function useOverview(): ApiState<Overview> {
  const v = useContext(Ctx);
  if (!v) throw new Error("useOverview outside OverviewProvider");
  return v;
}
