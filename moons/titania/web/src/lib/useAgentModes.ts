// 每個 Agent 的工作模式 (設定 → 工作模式、任務佇列，新增對話)：Agent 清單 (即時更新) 與各自的詳細資料。
// `details` 為 "auto" 時只在 Agent 清單沒帶 modes (舊版 core) 才讀詳細資料 (任務頁、新增對話只需要開關)。

import { useHostApi } from "./hosts";
import { useEffect, useState } from "react";
import { ApiError } from "../api/client";
import type { AgentDetail, AgentView } from "../api/types";
import { modeState } from "./modes";
import { POLL } from "../components/OverviewContext";
import { query } from "./format";
import { useApi } from "./useApi";

export interface AgentModes {
  agents: AgentView[] | null;
  /** 名稱 → 詳細資料 (還沒讀完第一次時為 null；讀取失敗的 Agent 不在內，見 failed) */
  details: Map<string, AgentDetail> | null;
  /** 詳細資料讀取失敗的 Agent → 原因 */
  failed: ReadonlyMap<string, string>;
  error: string | null;
  reload: () => void;
  /** 開著的模式 (清單的 modes 優先，否則依詳細資料)；還不知道時為 null */
  modesOf: (name: string) => { coordinate: boolean; tasks: boolean } | null;
}

export function useAgentModes(want: boolean | "auto" = true): AgentModes {
  const api = useHostApi();
  const list = useApi<AgentView[]>("/api/agents", POLL);
  const details = want === true || (want === "auto" && (list.data ?? []).some((a) => a.configured && a.modes === undefined));
  const names = (list.data ?? []).filter((a) => a.configured).map((a) => a.name);
  const key = list.data === null ? null : names.join(",");
  const [map, setMap] = useState<Map<string, AgentDetail> | null>(null);
  const [failed, setFailed] = useState<ReadonlyMap<string, string>>(new Map());
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (!details || key === null) return;
    let live = true;
    const want = key === "" ? [] : key.split(",");
    void Promise.allSettled(want.map((n) => api<AgentDetail>(`/api/agents/detail${query({ name: n })}`))).then((rs) => {
      if (!live) return;
      // 讀取失敗的保留上次讀到的
      setMap((old) => {
        const next = new Map<string, AgentDetail>();
        rs.forEach((r, i) => {
          const d = r.status === "fulfilled" ? r.value : old?.get(want[i]!);
          if (d) next.set(want[i]!, d);
        });
        return next;
      });
      setFailed(new Map(rs.flatMap((r, i): [string, string][] => (r.status === "rejected" ? [[want[i]!, r.reason instanceof ApiError ? r.reason.message : "請求失敗"]] : []))));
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
    failed,
    error: list.error,
    reload: () => {
      list.reload();
      setTick((t) => t + 1);
    },
  };
}
