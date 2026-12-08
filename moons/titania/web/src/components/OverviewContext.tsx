// 總覽資料：頂層由即時更新推送 (lib/stream)，總覽頁與導覽的待核准數共用

import { createContext, useContext, type ReactNode } from "react";
import type { Overview } from "../api/types";
import { useApi, type ApiState } from "../lib/useApi";

/** 即時更新 (lib/stream 的串流推送)：useApi 的選項 */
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
