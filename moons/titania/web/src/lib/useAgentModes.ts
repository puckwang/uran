// 每個 Agent 的工作模式 (設定 → 工作模式、任務佇列，新增對話)：Agent 清單 (即時更新) 與各自的詳細資料。
// 只讀 enabled 時；Agent 清單已帶 modes 時 (新版 core) 新增對話不必讀詳細資料。

import { useEffect, useState } from "react";
import { api, ApiError } from "../api/client";
import type { AgentDetail, AgentView } from "../api/types";
import { POLL } from "../components/OverviewContext";
import { query } from "./format";
import { useApi } from "./useApi";

export interface AgentModes {
  agents: AgentView[] | null;
  /** 名稱 → 詳細資料 (還沒讀到時為 null) */
  details: Map<string, AgentDetail> | null;
  error: string | null;
  reload: () => void;
}

export function useAgentModes(details = true): AgentModes {
  const list = useApi<AgentView[]>("/api/agents", POLL);
  const names = (list.data ?? []).filter((a) => a.configured).map((a) => a.name);
  const key = list.data === null ? null : names.join(",");
  const [map, setMap] = useState<Map<string, AgentDetail> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (!details || key === null) return;
    let live = true;
    const want = key === "" ? [] : key.split(",");
    Promise.all(want.map((n) => api<AgentDetail>(`/api/agents/detail${query({ name: n })}`)))
      .then((ds) => {
        if (!live) return;
        setMap(new Map(ds.map((d) => [d.name, d])));
        setError(null);
      })
      .catch((e: unknown) => {
        if (live) setError(e instanceof ApiError ? e.message : "請求失敗");
      });
    return () => {
      live = false;
    };
  }, [details, key, tick]);
  return {
    agents: list.data,
    details: map,
    error: error ?? list.error,
    reload: () => {
      list.reload();
      setTick((t) => t + 1);
    },
  };
}
