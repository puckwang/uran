// 表格的排序 (前端)：欄位與方向、穩定排序；數字與字串分開比較，null 一律排最後

import { useMemo, useState } from "react";

export interface SortState<K extends string> {
  key: K;
  dir: 1 | -1;
}

export type SortValue = string | number | null;

/** 下一個排序狀態：同一欄反向；換欄 (或還沒排序) 時用預設方向 */
export function nextSort<K extends string>(prev: SortState<K> | null, key: K, firstDir: 1 | -1 = 1): SortState<K> {
  return prev !== null && prev.key === key ? { key, dir: prev.dir === 1 ? -1 : 1 } : { key, dir: firstDir };
}

/** 兩個值的比較：null 排最後 (不受方向影響)；字串以 localeCompare (數字感知) */
function compare(a: SortValue, b: SortValue, dir: 1 | -1): number {
  if (a === null || b === null) return a === b ? 0 : a === null ? 1 : -1;
  if (typeof a === "number" && typeof b === "number") return (a - b) * dir;
  return String(a).localeCompare(String(b), "en", { numeric: true }) * dir;
}

/** 依欄位排序 (不改原陣列；相同時維持原順序) */
export function sortRows<T, K extends string>(rows: readonly T[], sort: SortState<K>, value: (row: T, key: K) => SortValue): T[] {
  return rows
    .map((row, i) => ({ row, i, v: value(row, sort.key) }))
    .sort((x, y) => compare(x.v, y.v, sort.dir) || x.i - y.i)
    .map((x) => x.row);
}

/** 排序狀態與排序後的資料 (資料為 null 時維持 null)；`initial` 為 null 時維持伺服器的順序，按了欄位才排序 */
export function useSort<T, K extends string>(rows: readonly T[] | null, initial: SortState<K> | null, value: (row: T, key: K) => SortValue) {
  const [sort, setSort] = useState<SortState<K> | null>(initial);
  const sorted = useMemo(() => (rows && sort ? sortRows(rows, sort, value) : rows), [rows, sort, value]);
  return { sort, sorted, onSort: (k: K) => setSort((p) => nextSort(p, k)) };
}
