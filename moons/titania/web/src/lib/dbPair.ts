// 兩台主機的 PostgreSQL 一主一備 (docs/hosts.md「資料庫」)

import type { DbNodeView, DbPairView } from "../api/types";
import { POLL } from "../components/OverviewContext";
import { useHost } from "./hostScope";
import { relTime } from "./format";
import { formatBytes } from "./usage";
import { useApi } from "./useApi";

/** 只有這台電腦的：看某一台的畫面時不讀 */
export const useDbPair = () => useApi<DbPairView>(useHost() === null ? "/api/db/pair" : null, { ...POLL, keep: true });

/** 斷線時兩台都寫過，要在這台選 */
export const mustChoose = (v: DbPairView | null | undefined): boolean => v?.state === "choose" && v.decides && v.there !== null;

/** `12.0 MiB，最後寫入 3 分前` */
export function dbFacts(n: DbNodeView, now?: number): string {
  if (n.size === null) return "沒有在執行";
  return n.last_write === null ? formatBytes(n.size) : `${formatBytes(n.size)}，最後寫入 ${relTime(n.last_write, now).text}`;
}
