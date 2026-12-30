// 其他主機的 Agent 改過的記憶 (docs/hosts.md「記憶」)：在這台電腦決定要不要收下。

import type { MemoryFile, MemoryView } from "../api/types";
import { POLL } from "../components/OverviewContext";
import { useHost } from "./hostScope";
import { clean } from "./text";
import { useApi } from "./useApi";

/** 只有這台電腦的：看某一台的畫面時不讀 */
export const useMemories = () => useApi<MemoryView[]>(useHost() === null ? "/api/memories" : null, { ...POLL, keep: true });

const KIND = { add: "新增", edit: "修改", delete: "刪除" };
export const memoryKind = (k: MemoryFile["kind"]): string => KIND[k] ?? k;

/** 檔案的名稱：`memory/` 是固定的位置，不寫 */
export const memoryName = (name: string): string => (name === "lessons" ? "核准過的檢討" : clean(name.replace(/^memory\//, "")));

export const clashes = (f: MemoryFile): boolean => f.hunks.some((h) => h.clash);

/** 等你決定的 (已收下、等 Agent 做完的不算) */
export const openMemories = (list: readonly MemoryView[] | null): number => (list ?? []).filter((m) => !m.waiting).length;
