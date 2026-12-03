// 讀取 API 的 hook：載入、錯誤、重新整理、定時輪詢 (分頁隱藏時暫停)。
// 定時輪詢的請求帶 `X-Uran-Poll: 1`：伺服器不因此延長 session 的閒置時間 (閒置以使用者操作計算)。
// 第一次載入、換路徑與 reload() (使用者按重新整理、操作後更新) 是使用者操作，不帶。
// 重新整理時保留舊資料 (畫面不閃爍)；只有還沒有資料時 `initial` 為 true (顯示骨架)。

import { useCallback, useEffect, useRef, useState } from "react";
import { api, ApiError } from "../api/client";

export interface ApiState<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  /** 還沒有資料、正在載入 (第一次或換路徑)：顯示骨架 */
  initial: boolean;
  reload: () => void;
}

export interface ApiOptions {
  /** 定時輪詢的間隔 */
  intervalMs?: number;
  /** 換路徑 (例如換頁) 時保留舊資料到新資料到達；`keepKey` 改變 (換來源、篩選) 時不保留 */
  keep?: boolean;
  keepKey?: string;
}

/** path 為 null 時不讀取 (data 維持 null) */
export function useApi<T>(path: string | null, opts: ApiOptions | number = {}): ApiState<T> {
  const { intervalMs, keep = false, keepKey = "" } = typeof opts === "number" ? { intervalMs: opts } : opts;
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [tick, setTick] = useState(0);
  const reload = useCallback(() => setTick((t) => t + 1), []);
  const pathRef = useRef<string | null>(path);
  const keyRef = useRef(keepKey);
  /** 目前顯示的資料是哪個路徑的 */
  const shownRef = useRef<string | null>(null);
  /** 下一次載入是定時輪詢觸發的 */
  const pollRef = useRef(false);

  useEffect(() => {
    if (pathRef.current !== path) {
      pathRef.current = path;
      if (!keep || keyRef.current !== keepKey) {
        setData(null);
        shownRef.current = null;
      }
      keyRef.current = keepKey;
    }
    const poll = pollRef.current;
    pollRef.current = false;
    if (path === null) {
      setLoading(false);
      return;
    }
    const ctl = new AbortController();
    setLoading(true);
    api<T>(path, { signal: ctl.signal, poll })
      .then((d) => {
        setData(d);
        shownRef.current = path;
        setError(null);
      })
      .catch((e: unknown) => {
        if (ctl.signal.aborted) return;
        // 保留的是別的路徑 (前一頁) 的資料：失敗時不和錯誤一起留在畫面上
        if (shownRef.current !== path) setData(null);
        setError(e instanceof ApiError ? e.message : "請求失敗");
      })
      .finally(() => {
        if (!ctl.signal.aborted) setLoading(false);
      });
    return () => ctl.abort();
  }, [path, tick, keep, keepKey]);

  useEffect(() => {
    if (!intervalMs) return;
    const id = window.setInterval(() => {
      if (document.visibilityState !== "visible") return;
      pollRef.current = true;
      setTick((t) => t + 1);
    }, intervalMs);
    return () => window.clearInterval(id);
  }, [intervalMs]);

  return { data, error, loading, initial: data === null && loading && error === null, reload };
}

/**
 * 送出中的狀態：同時只執行一個 (送出中再按會被忽略，即使畫面還沒更新成停用)。
 * 回傳 fn 的結果；被忽略時回 undefined。
 */
export function useBusy() {
  const ref = useRef(false);
  const [busy, setBusy] = useState(false);
  const run = useCallback(async <R,>(fn: () => Promise<R>): Promise<R | undefined> => {
    if (ref.current) return undefined;
    ref.current = true;
    setBusy(true);
    try {
      return await fn();
    } finally {
      ref.current = false;
      setBusy(false);
    }
  }, []);
  return { busy, run };
}

/** 執行寫入類動作：忙碌狀態 (不重複送出) 與錯誤訊息 */
export function useAction() {
  const { busy, run: once } = useBusy();
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(
    async (fn: () => Promise<unknown>): Promise<boolean> =>
      (await once(async () => {
        setError(null);
        try {
          await fn();
          return true;
        } catch (e) {
          setError(e instanceof ApiError ? e.message : "請求失敗");
          return false;
        }
      })) ?? false,
    [once],
  );
  return { busy, error, setError, run };
}
