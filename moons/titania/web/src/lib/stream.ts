// 即時更新：每個分頁一條 `POST /api/stream` (docs/web/README.md「即時更新」)。
// 各元件以 subscribe(topic) 登記想自動更新的 GET API；訂閱的集合改變時 (換頁) 重新連線。
// 分頁隱藏時關閉，回到前景時重新連線；斷線後依 1、2、4、8、16、30 秒重試，之後每 30 秒。

import { useSyncExternalStore } from "react";
import { ApiError, hasCsrf, openStream, type StreamEvent } from "../api/client";

export type StreamListener = (e: StreamEvent) => void;

/** 重試的等待 (毫秒)：第 n 次失敗後等 BACKOFF[n]，之後都是最後一個 */
export const BACKOFF = [1000, 2000, 4000, 8000, 16000, 30000] as const;
/** 訂閱改變後等這麼久才重新連線 (同一次 render 的多個訂閱合併成一次) */
export const SETTLE_MS = 50;

export function backoffMs(failures: number): number {
  return BACKOFF[Math.min(failures, BACKOFF.length - 1)]!;
}

/**
 * 推送的資料比 `since` (這個分頁的 performance.now) 開始的請求更早抓：不套用。
 * 伺服器開始抓的時間換算為 `now - age`；網路延遲只會讓它算得更早 (寧可不套用，下一次改變會再推送)。
 */
export function olderThan(e: StreamEvent, since: number, now: number): boolean {
  return now - e.age < since;
}

/** 連線要訂閱的 topic：排序後去重 (集合相同就是同一條連線) */
export function topicSet(topics: Iterable<string>): string[] {
  return [...new Set(topics)].sort();
}

/** 與 uran 的連線：`retryAt` 為下次重試的時間 (Date.now)；null 為連線正常 */
export interface ConnState {
  offline: boolean;
  retryAt: number | null;
}

/** 斷線：連不上 (status 0) 或伺服器錯誤 (5xx)；4xx 與正常結束不算 */
export function isOffline(e: unknown): boolean {
  return e instanceof ApiError && (e.status === 0 || e.status >= 500);
}

interface Deps {
  open: typeof openStream;
  hidden: () => boolean;
  loggedIn: () => boolean;
  setTimeout: (fn: () => void, ms: number) => number;
  clearTimeout: (id: number) => void;
  now: () => number;
}

/** 一個分頁的串流 (測試可以換掉連線與計時器) */
export class StreamHub {
  private listeners = new Map<string, Set<StreamListener>>();
  private current: string[] = [];
  private ctl: AbortController | null = null;
  private timer: number | null = null;
  private failures = 0;
  private deps: Deps;
  private conn: ConnState = { offline: false, retryAt: null };
  private connListeners = new Set<() => void>();

  constructor(deps: Deps) {
    this.deps = deps;
  }

  subscribe(topic: string, fn: StreamListener): () => void {
    let set = this.listeners.get(topic);
    if (!set) {
      set = new Set();
      this.listeners.set(topic, set);
    }
    set.add(fn);
    this.schedule(SETTLE_MS);
    return () => {
      const s = this.listeners.get(topic);
      if (!s) return;
      s.delete(fn);
      if (s.size === 0) this.listeners.delete(topic);
      this.schedule(SETTLE_MS);
    };
  }

  /** 連線狀態 (同一個物件直到改變：useSyncExternalStore 用) */
  connection(): ConnState {
    return this.conn;
  }

  onConnection(fn: () => void): () => void {
    this.connListeners.add(fn);
    return () => {
      this.connListeners.delete(fn);
    };
  }

  private setConn(c: ConnState): void {
    if (c.offline === this.conn.offline && c.retryAt === this.conn.retryAt) return;
    this.conn = c;
    for (const l of this.connListeners) l();
  }

  /** 分頁顯示狀態改變 */
  visibilityChanged(): void {
    if (this.deps.hidden()) this.stop();
    else this.schedule(0);
  }

  /** 目前連線的 topic (測試用) */
  connected(): string[] {
    return this.ctl === null ? [] : this.current;
  }

  private stop(): void {
    this.ctl?.abort();
    this.ctl = null;
    this.current = [];
    if (this.timer !== null) this.deps.clearTimeout(this.timer);
    this.timer = null;
  }

  private schedule(ms: number): void {
    if (this.timer !== null) this.deps.clearTimeout(this.timer);
    this.timer = this.deps.setTimeout(() => {
      this.timer = null;
      this.sync();
    }, ms);
  }

  /** 連線的 topic 與訂閱一致：不同就重新連線，沒有訂閱或分頁隱藏時關閉 */
  private sync(): void {
    const want = topicSet(this.listeners.keys());
    if (want.length === 0 || this.deps.hidden() || !this.deps.loggedIn()) {
      this.stop();
      return;
    }
    if (this.ctl !== null && want.join("\n") === this.current.join("\n")) return;
    this.stop();
    const ctl = new AbortController();
    this.ctl = ctl;
    this.current = want;
    this.deps
      .open(want, (e) => {
        this.failures = 0;
        this.setConn({ offline: false, retryAt: null });
        for (const fn of this.listeners.get(e.topic) ?? []) fn(e);
      }, ctl.signal)
      .then(
        () => this.ended(ctl, false, false),
        (e: unknown) => this.ended(ctl, e instanceof DOMException && e.name === "AbortError", isOffline(e)),
      );
  }

  private ended(ctl: AbortController, aborted: boolean, offline: boolean): void {
    if (aborted || this.ctl !== ctl) return;
    this.ctl = null;
    this.current = [];
    const wait = backoffMs(this.failures);
    this.setConn(offline ? { offline: true, retryAt: this.deps.now() + wait } : { offline: false, retryAt: null });
    this.schedule(wait);
    this.failures += 1;
  }
}

const hub = new StreamHub({
  open: openStream,
  hidden: () => typeof document !== "undefined" && document.visibilityState === "hidden",
  loggedIn: hasCsrf,
  setTimeout: (fn, ms) => window.setTimeout(fn, ms),
  clearTimeout: (id) => window.clearTimeout(id),
  now: () => Date.now(),
});

if (typeof document !== "undefined") document.addEventListener("visibilitychange", () => hub.visibilityChanged());

/** 訂閱一個 GET API 的即時更新；回傳取消訂閱 */
export function subscribe(topic: string, fn: StreamListener): () => void {
  return hub.subscribe(topic, fn);
}

/** 與 uran 的連線狀態 (頁首的離線提示) */
export function useConnection(): ConnState {
  return useSyncExternalStore(
    (fn) => hub.onConnection(fn),
    () => hub.connection(),
    () => hub.connection(),
  );
}
