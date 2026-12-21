// 每個 Agent 的工作模式 (設定 → 工作模式、任務佇列，新增對話)：Agent 清單 (即時更新) 與各自的詳細資料。
// `details` 為 "auto" 時只在 Agent 清單沒帶 modes (舊版 core) 才讀詳細資料 (任務頁、新增對話只需要開關)。

import { useEffect, useState } from "react";
import { api, ApiError } from "../api/client";
import type { AgentDetail, AgentView } from "../api/types";
import { modeState } from "./modes";
import { POLL } from "../components/OverviewContext";
import { query } from "./format";
import { useApi } from "./useApi";

export interface AgentModes {
  agents: AgentView[] | null;
  /** 名稱 → 詳細資料 (還沒讀到時為 null) */
  details: Map<string, AgentDetail> | null;
  error: string | null;
  reload: () => void;
  /** 開著的模式 (清單的 modes 優先，否則依詳細資料)；還不知道時為 null */
  modesOf: (name: string) => { coordinate: boolean; tasks: boolean } | null;
}

export function useAgentModes(want: boolean | "auto" = true): AgentModes {
  const list = useApi<AgentView[]>("/api/agents", POLL);
  const details = want === true || (want === "auto" && (list.data ?? []).some((a) => a.configured && a.modes === undefined));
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
  const modesOf = (name: string) => {
    const v = list.data?.find((a) => a.name === name);
    if (v?.modes) return { coordinate: v.modes.includes("coordinate"), tasks: v.modes.includes("tasks") };
    const d = map?.get(name);
    return d ? modeState(d) : null;
  };
  return {
    modesOf,
    agents: list.data,
    details: map,
    error: error ?? list.error,
    reload: () => {
      list.reload();
      setTick((t) => t + 1);
    },
  };
}
