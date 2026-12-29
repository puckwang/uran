// 清單的篩選與分頁：純函式 (可單元測試)、每頁筆數偏好與前端分頁的 hook

import { useEffect, useMemo, useState } from "react";
import { prefStore } from "./prefs";
import { checkAuditQuery } from "./validate";

/** 每頁筆數的選項 (與稽核的伺服器分頁 `size` 相同：proto 的 AUDIT_PAGE_SIZES) */
export const PAGE_SIZES = [20, 50, 100] as const;
export type PageSize = (typeof PAGE_SIZES)[number];
export const DEFAULT_PAGE_SIZE: PageSize = 50;
/** 伺服器分頁最多翻到第幾頁 */
export const MAX_PAGE = 1000;
/** 最多顯示的頁碼按鈕 (含 … 的位置) */
export const MAX_PAGE_ITEMS = 7;

/** 存放的值：完全等於某個選項的十進位字串才採用 */
export function parsePageSize(raw: string | null): PageSize {
  return PAGE_SIZES.find((s) => String(s) === raw) ?? DEFAULT_PAGE_SIZE;
}

const sizeStore = prefStore<PageSize>("uran.pageSize", parsePageSize);

/** 每頁筆數 (所有清單共用，存在 localStorage) */
export function usePageSize(): [PageSize, (s: PageSize) => void] {
  return sizeStore.use();
}

/** 頁數：至少 1 頁 */
export function pageCount(total: number, size: number = DEFAULT_PAGE_SIZE): number {
  return Math.max(1, Math.ceil(Math.max(0, total) / size));
}

/** 把頁碼限制在 1..pages (非整數或 NaN 視為第 1 頁) */
export function clampPage(page: number, pages: number): number {
  if (!Number.isFinite(page)) return 1;
  return Math.min(Math.max(1, Math.floor(page)), Math.max(1, pages));
}

/** 目前顯示的範圍：`1 - 20 / 99`；沒有資料時 `0 - 0 / 0` */
export function rangeText(page: number, size: number, total: number): string {
  if (total <= 0) return "0 - 0 / 0";
  const p = clampPage(page, pageCount(total, size));
  return `${(p - 1) * size + 1} - ${Math.min(p * size, total)} / ${total}`;
}

export interface PageView<T> {
  rows: T[];
  /** 實際顯示的頁碼 (已限制範圍) */
  page: number;
  pages: number;
  total: number;
}

/** 取出第 page 頁 (頁碼超出範圍時改為最近的一頁) */
export function slicePage<T>(rows: readonly T[], page: number, size: number = DEFAULT_PAGE_SIZE): PageView<T> {
  const pages = pageCount(rows.length, size);
  const p = clampPage(page, pages);
  return { rows: rows.slice((p - 1) * size, p * size), page: p, pages, total: rows.length };
}

/** 名稱篩選：去頭尾空白、不分大小寫的部分比對；空字串全部符合 */
export function matchText(value: string, filter: string): boolean {
  const f = filter.trim().toLowerCase();
  return f === "" || value.toLowerCase().includes(f);
}

/** 送給伺服器篩選的關鍵字 (去掉前後空白)；不合規則 (同稽核的關鍵字：長度、看不見的字元) 時為空字串，只在畫面上篩選 */
export function serverKeyword(filter: string): string {
  const q = filter.trim();
  return checkAuditQuery(q) === null ? q : "";
}

/** `value` 停止變動 `ms` 毫秒後才採用 (第一次立即採用) */
export function useDebounced<T>(value: T, ms: number): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const id = window.setTimeout(() => setV(value), ms);
    return () => window.clearTimeout(id);
  }, [value, ms]);
  return v;
}

/**
 * 分頁按鈕：總共最多 7 個位置 (頁碼與 "gap")，一定含第一頁、最後一頁與目前頁的前後 1 頁。
 * 頁數 ≤ 7 全部列出；目前頁靠近開頭時列出 1..5，靠近結尾時列出最後 5 頁，其餘為 1 … p-1 p p+1 … n。
 */
export function pageItems(page: number, pages: number): (number | "gap")[] {
  const n = Math.max(1, Math.floor(pages) || 1);
  const p = clampPage(page, n);
  const range = (a: number, b: number) => Array.from({ length: b - a + 1 }, (_, i) => a + i);
  if (n <= MAX_PAGE_ITEMS) return range(1, n);
  // 首尾各 1 個、兩側 gap 各 1 個：中間剩 3 個 (目前頁與前後 1 頁)
  const edge = MAX_PAGE_ITEMS - 2; // 只有一側有 gap 時，連續列出的頁數
  if (p <= edge - 1) return [...range(1, edge), "gap", n];
  if (p >= n - edge + 2) return [1, "gap", ...range(n - edge + 1, n)];
  return [1, "gap", p - 1, p, p + 1, "gap", n];
}

/**
 * 前端篩選與分頁。`match` 請用模組層級的函式；`filters` 或每頁筆數改變時回到第 1 頁。
 * 資料更新後頁碼超出範圍時，顯示最後一頁。
 */
export function useFilteredPage<T, F>(rows: readonly T[] | null, filters: F, match: (row: T, filters: F) => boolean) {
  const [size] = usePageSize();
  const key = JSON.stringify(filters);
  const reset = `${size}\u0000${key}`;
  const [page, setPage] = useState(1);
  const [lastReset, setLastReset] = useState(reset);
  if (reset !== lastReset) {
    setLastReset(reset);
    setPage(1);
  }
  const filtered = useMemo(() => {
    const f = JSON.parse(key) as F;
    return (rows ?? []).filter((r) => match(r, f));
  }, [rows, key, match]);
  const view = useMemo(() => slicePage(filtered, page, size), [filtered, page, size]);
  return { ...view, setPage };
}

/** 無限捲動累積的頁 (伺服器分頁)：篩選 (`key`) 改變時重來 */
export interface PageAcc<T> {
  key: string;
  pages: ReadonlyMap<number, readonly T[]>;
}

/** 加入一頁的結果 (第 1 頁或換篩選時清掉之前的頁；重新讀取同一頁時取代) */
export function accPage<T>(prev: PageAcc<T>, key: string, page: number, items: readonly T[]): PageAcc<T> {
  const pages = new Map(prev.key === key && page !== 1 ? prev.pages : []);
  pages.set(page, items);
  return { key, pages };
}

/** 從第 1 頁起連續的頁接起來 (中間缺頁時只到缺頁之前) */
export function accRows<T>(acc: PageAcc<T>, key: string): T[] {
  if (acc.key !== key) return [];
  const out: T[] = [];
  for (let p = 1; acc.pages.has(p); p++) out.push(...acc.pages.get(p)!);
  return out;
}
