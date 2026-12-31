// 讀取 API 的 hook：載入、錯誤、重新整理、即時更新 (lib/stream：每個分頁一條串流，分頁隱藏時關閉)。
// 第一次載入、換路徑與 reload() (使用者按重新整理、操作後更新) 是使用者操作的 GET；
// 之後的更新由串流推送 (伺服器不因此延長 session 的閒置時間)；比畫面上 GET 的結果舊的推送不套用。
// 重新整理時保留舊資料 (畫面不閃爍)；只有還沒有資料時 `initial` 為 true (顯示骨架)。

import { useCallback, useEffect, useRef, useState } from "react";
import { api, ApiError } from "../api/client";
import { hostPath, useHost } from "./hostScope";
import { onHostUp } from "./hostUp";
import { onSignedBackIn } from "./session";
import { olderThan, subscribe } from "./stream";

export interface ApiState<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  /** 還沒有資料、正在載入 (第一次或換路徑)：顯示骨架 */
  initial: boolean;
  /** 使用者觸發的載入進行中 (重新整理、換頁、篩選；背景輪詢不算)：按鈕轉圈、表格上方的進度條 */
  refreshing: boolean;
  /** 畫面上的資料是何時開始讀取的 (performance.now；推送為收到的時間)：用來分辨比某個寫入早讀的資料 */
  at: number;
  reload: () => void;
}

export interface ApiOptions {
  /** 即時更新：伺服器推送這個 GET API 的新資料 (只限可訂閱的 API，見 docs/web/README.md「即時更新」) */
  poll?: boolean;
  /** 換路徑 (例如換頁) 時保留舊資料到新資料到達；`keepKey` 改變 (換來源、篩選) 時不保留 */
  keep?: boolean;
  keepKey?: string;
}

/** 路徑為 null 時不讀取 (data 維持 null)；在加入的主機的畫面中 (HostScope) 讀那一台的 */
export function useApi<T>(apiPath: string | null, opts: ApiOptions = {}): ApiState<T> {
  const host = useHost();
  const path = apiPath === null ? null : hostPath(host, apiPath);
  const { poll: live = false, keep = false, keepKey = "" } = opts;
  const [data, setData] = useState<T | null>(null);
  const [dataAt, setDataAt] = useState(-Infinity);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [userLoad, setUserLoad] = useState(false);
  const [tick, setTick] = useState(0);
  const reload = useCallback(() => setTick((t) => t + 1), []);
  const pathRef = useRef<string | null>(path);
  const keyRef = useRef(keepKey);
  /** 目前顯示的資料是哪個路徑的 */
  const shownRef = useRef<string | null>(null);
  /** 畫面上 GET 結果的請求開始時間 (performance.now)：比它早抓的推送不套用 */
  const getAtRef = useRef(-Infinity);
  /** 上一次讀取因為 session 到期而失敗：重新登入後重讀 */
  const expired = useRef(false);
  /** 上一次讀取失敗：那一台重新連上後重讀 */
  const failed = useRef(false);

  useEffect(() => {
    if (pathRef.current !== path) {
      pathRef.current = path;
      if (!keep || keyRef.current !== keepKey) {
        setData(null);
        shownRef.current = null;
      }
      keyRef.current = keepKey;
    }
    if (path === null) {
      setLoading(false);
      return;
    }
    const ctl = new AbortController();
    setLoading(true);
    setUserLoad(true);
    const at = performance.now();
    api<T>(path, { signal: ctl.signal })
      .then((d) => {
        setData(d);
        setDataAt(at);
        shownRef.current = path;
        getAtRef.current = at;
        expired.current = false;
        failed.current = false;
        setError(null);
      })
      .catch((e: unknown) => {
        if (ctl.signal.aborted) return;
        // 保留的是別的路徑 (前一頁) 的資料：失敗時不和錯誤一起留在畫面上
        if (shownRef.current !== path) setData(null);
        failed.current = true;
        expired.current = e instanceof ApiError && (e.status === 401 || e.status === 403);
        setError(e instanceof ApiError ? e.message : "請求失敗");
      })
      .finally(() => {
        if (!ctl.signal.aborted) {
          setLoading(false);
          setUserLoad(false);
        }
      });
    return () => ctl.abort();
  }, [path, tick, keep, keepKey]);

  useEffect(
    () =>
      onSignedBackIn(() => {
        if (!expired.current) return;
        expired.current = false;
        setError(null);
        reload();
      }),
    [reload],
  );

  useEffect(() => {
    if (host === null || path === null) return;
    return onHostUp((name) => {
      if (name === host && failed.current) reload();
    });
  }, [host, path, reload]);

  useEffect(() => {
    if (!live || path === null) return;
    return subscribe(path, (e) => {
      if (pathRef.current !== path) return;
      if (olderThan(e, getAtRef.current, performance.now())) return;
      if (e.status >= 200 && e.status < 300) {
        setData(e.body as T);
        setDataAt(performance.now());
        shownRef.current = path;
        failed.current = false;
        setError(null);
        return;
      }
      // 背景更新失敗：保留畫面上的資料，只顯示錯誤 (同 GET 的錯誤訊息)
      const msg = typeof e.body === "object" && e.body !== null && typeof (e.body as { error?: unknown }).error === "string" ? (e.body as { error: string }).error : "請求失敗";
      setError(msg);
    });
  }, [live, path]);

  return { data, error, loading, initial: data === null && loading && error === null, refreshing: userLoad && loading, at: dataAt, reload };
}

/** `key` 改變時呼叫 `reload` (第一次 render 不呼叫：useApi 已在讀取)。例如清單即時更新後重讀詳情 */
export function useReloadOn(key: unknown, reload: () => void): void {
  const prev = useRef(key);
  useEffect(() => {
    if (Object.is(prev.current, key)) return;
    prev.current = key;
    reload();
  }, [key, reload]);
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

/**
 * 對話框在送出中關閉：結果到達時不寫回表單 (可能已清空或重新開啟)。
 * 送出前 `const gone = mark()`，關閉時呼叫 `leave()`；之後 `gone()` 為 true。
 */
export function useLeft() {
  const n = useRef(0);
  return {
    leave: () => {
      n.current += 1;
    },
    mark: () => {
      const at = n.current;
      return () => n.current !== at;
    },
  };
}

/** 成功訊息顯示的時間 */
export const NOTICE_MS = 4000;

/** 執行寫入類動作：忙碌狀態 (不重複送出)、錯誤訊息與成功訊息 (`done` 有值時顯示，幾秒後自動消失) */
export function useAction() {
  const { busy, run: once } = useBusy();
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  useEffect(() => {
    if (notice === null) return;
    const id = window.setTimeout(() => setNotice(null), NOTICE_MS);
    return () => window.clearTimeout(id);
  }, [notice]);
  const run = useCallback(
    async (fn: () => Promise<unknown>, done?: string): Promise<boolean> =>
      (await once(async () => {
        setError(null);
        setNotice(null);
        try {
          await fn();
          if (done) setNotice(done);
          return true;
        } catch (e) {
          setError(e instanceof ApiError ? e.message : "請求失敗");
          return false;
        }
      })) ?? false,
    [once],
  );
  return { busy, error, setError, notice, setNotice, run };
}
