// 批次操作：core 一次只收一筆，依序逐筆送出

import { ApiError } from "../api/client";

/** 依序逐筆送出；第一筆失敗就停止 (後面的不送)。回傳成功的數量與失敗的那筆 */
export async function eachInOrder<T>(list: readonly T[], fn: (t: T) => Promise<unknown>): Promise<{ done: number; failed: { item: T; error: unknown } | null }> {
  let done = 0;
  for (const item of list) {
    try {
      await fn(item);
    } catch (error) {
      return { done, failed: { item, error } };
    }
    done += 1;
  }
  return { done, failed: null };
}

/** 中途失敗的訊息：已完成幾個、哪一個失敗、其餘未送出 */
export function partialError(verb: string, unit: string, done: number, total: number, name: string, error: unknown): string {
  const why = error instanceof ApiError ? error.message : "請求失敗";
  const rest = total - done - 1;
  return `已${verb} ${done} 個${unit}；${name} 失敗：${why}${rest > 0 ? `，其餘 ${rest} 個未送出` : ""}`;
}
