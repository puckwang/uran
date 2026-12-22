// 總覽 widget 的「上次更新」：資料最後一次到達 (第一次載入、即時更新推送、重新整理) 的相對時間；
// 即時更新斷線或這份資料讀取失敗時視為停止更新 (變灰)。即時更新只在內容改變時推送，所以時間是「資料最後一次改變」。

import { useEffect, useRef, useState } from "react";
import { ago } from "./board";
import { shortTime } from "./format";

export interface Stamp {
  /** 相對時間 (例如 `3 分前`；停止更新時加 `· 已停止`) */
  text: string;
  /** 完整說明 (title 與螢幕閱讀器) */
  label: string;
  /** 停止更新：變灰 */
  off: boolean;
}

/** `at`：資料到達的時間 (epoch 毫秒)；`live`：即時更新連線正常且沒有讀取錯誤 */
export function stampOf(at: number, now: number, live: boolean): Stamp {
  const rel = ago(Math.max(0, Math.floor((now - at) / 1000)));
  const text = live ? rel : `${rel} · 已停止`;
  const when = shortTime(at, now, true);
  return {
    text,
    label: live ? `資料更新於 ${when}，有變化時自動更新` : `已停止自動更新 (斷線或讀取失敗)，資料為 ${when}`,
    off: !live,
  };
}

/** 資料物件換了 (新的資料到達) 時記下時間；還沒有資料時為 null */
export function useArrival(data: unknown): number | null {
  const [at, setAt] = useState<number | null>(null);
  const prev = useRef<unknown>(null);
  useEffect(() => {
    if (data === null || data === undefined || data === prev.current) return;
    prev.current = data;
    setAt(Date.now());
  }, [data]);
  return at;
}

/** 相對時間 (幾分前) 多久重畫一次 */
export const TICK_MS = 60_000;

/** 每 `ms` 毫秒重畫一次 (相對時間跟著變) */
export function useTick(ms: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), ms);
    return () => window.clearInterval(id);
  }, [ms]);
  return now;
}
