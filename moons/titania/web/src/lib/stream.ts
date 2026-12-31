// 即時更新：同一個瀏覽器的所有分頁與視窗共用一條 `POST /api/stream` (docs/web/README.md「即時更新」)。
// 各元件以 subscribe(topic) 登記想自動更新的 GET API；訂閱的集合改變時 (換頁) 重新連線。
// 以 Web Locks 選出一個分頁 (leader) 連線，訂閱取所有分頁的聯集，事件以 BroadcastChannel 分給其他分頁；
// leader 關閉時鎖釋放，下一個分頁接手。瀏覽器不支援時每個分頁自己連線。
// 隱藏的分頁不訂閱；斷線後依 1、2、4、8、16、30 秒重試，之後每 30 秒。
// 伺服器每秒都送資料 (`: ping`)：太久沒收到就當斷線重連。回到分頁、網路恢復、電腦喚醒時立即檢查 (resumed)。

import { useSyncExternalStore } from "react";
import { ApiError, canStream, openStream, type StreamEvent } from "../api/client";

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

/** 分頁之間的訊息 (BroadcastChannel，只有同一個 origin 收得到) */
export type ShareMsg =
  | { t: "want"; id: string; topics: string[] }
  | { t: "hello" }
  | { t: "event"; e: StreamEvent }
  | { t: "conn"; c: ConnState };

/** 分頁之間共用串流 (測試可以換成假的) */
export interface Share {
  /** 這個分頁的 id */
  id: string;
  post(msg: ShareMsg): void;
  listen(fn: (msg: ShareMsg) => void): void;
  /** 這個分頁拿到 leader 的鎖時呼叫 fn (分頁關閉前不釋放) */
  lead(fn: () => void): void;
}

/** 一條連線最多的 topic (titania 的上限) */
export const MAX_TOPICS = 32;

interface Conn {
  topics: string[];
  ctl: AbortController | null;
  /** 等待重試 */
  timer: number | null;
  /** 重試的時間 (hub 的 now) */
  due: number;
  failures: number;
  /** 上次收到資料 (或開始連線) 的時間 */
  at: number;
  /** 斷線中 (連不上或沒有資料)，還沒恢復 */
  down: boolean;
}

/** 連線這麼久沒有資料就當斷線 (伺服器每秒至少送一次) */
export const STALL_MS = 10000;
/** 回到分頁、網路恢復、電腦喚醒時的 STALL_MS */
export const RESUME_STALL_MS = 3000;
/** 檢查連線的間隔 */
export const WATCH_MS = 2500;
/** 兩次檢查隔這麼久：電腦剛喚醒，或分頁剛解凍 */
const GAP_MS = 4 * WATCH_MS;

/** 每個分頁每隔這麼久重送一次自己的訂閱 */
export const BEAT_MS = 10000;
/** leader 超過這麼久沒收到某分頁的訂閱就當它已關閉 */
export const WANT_TTL_MS = 30000;
/** leader 每次收到訂閱都會回覆；等這麼久沒有回覆 (分頁被瀏覽器凍結) 就先自己連線，收到回覆後再共用 */
export const LEADER_TTL_MS = 5000;

const isStrings = (v: unknown): v is string[] => Array.isArray(v) && v.every((x) => typeof x === "string");

/** 收到的訊息：形狀不對時為 null (不信任內容，只取需要的欄位) */
export function asShareMsg(v: unknown): ShareMsg | null {
  if (typeof v !== "object" || v === null) return null;
  const m = v as Record<string, unknown>;
  switch (m.t) {
    case "want":
      return typeof m.id === "string" && isStrings(m.topics) ? { t: "want", id: m.id, topics: m.topics } : null;
    case "hello":
      return { t: "hello" };
    case "event": {
      const e = m.e as Record<string, unknown> | null;
      if (typeof e !== "object" || e === null || typeof e.topic !== "string" || typeof e.age !== "number") return null;
      return { t: "event", e: e as unknown as StreamEvent };
    }
    case "conn": {
      const c = m.c as Record<string, unknown> | null;
      if (typeof c !== "object" || c === null || typeof c.offline !== "boolean") return null;
      if (c.retryAt !== null && typeof c.retryAt !== "number") return null;
      return { t: "conn", c: { offline: c.offline, retryAt: c.retryAt } };
    }
    default:
      return null;
  }
}

interface Deps {
  open: typeof openStream;
  hidden: () => boolean;
  loggedIn: () => boolean;
  setTimeout: (fn: () => void, ms: number) => number;
  clearTimeout: (id: number) => void;
  now: () => number;
  /** 沒有時每個分頁自己連線 */
  share?: Share;
}

/** 一個分頁的串流 (測試可以換掉連線與計時器) */
export class StreamHub {
  private listeners = new Map<string, Set<StreamListener>>();
  /** 開著或等待重試的連線 (key：topic 以換行連接) */
  private conns = new Map<string, Conn>();
  private timer: number | null = null;
  private deps: Deps;
  private conn: ConnState = { offline: false, retryAt: null };
  private connListeners = new Set<() => void>();
  /** 共用時：這個分頁是不是 leader */
  private leader = false;
  /** 共用時：各分頁的訂閱與收到的時間 */
  private wants = new Map<string, { topics: string[]; at: number }>();
  /** 共用時：上次送出的自己的訂閱 */
  private posted = "";
  /** leader 的連線曾被拒絕 (400)：之後每個分頁分開連線 */
  private isolate = false;
  /** 連線中的 topic 最後一個事件與收到的時間：伺服器只推送改變的，後來才訂閱的由這裡補 */
  private last = new Map<string, { e: StreamEvent; at: number }>();
  /** 共用時：送出訂閱後還沒收到 leader 回覆的開始時間 */
  private asked: number | null = null;
  /** 上次檢查連線的時間 */
  private watched: number;
  private watching = false;
  private resumeListeners = new Set<() => void>();

  constructor(deps: Deps) {
    this.deps = deps;
    this.watched = deps.now();
    const share = deps.share;
    if (!share) return;
    share.listen((raw) => {
      const m = asShareMsg(raw);
      if (m) this.received(m);
    });
    share.lead(() => {
      this.leader = true;
      if (!this.watching) this.watch();
      share.post({ t: "hello" });
      this.sync();
    });
    this.beat();
  }

  /** 是不是 leader (測試用) */
  leading(): boolean {
    return this.leader;
  }

  private received(m: ShareMsg): void {
    switch (m.t) {
      case "want": {
        const known = new Set(this.wants.get(m.id)?.topics);
        if (m.topics.length === 0) this.wants.delete(m.id);
        else this.wants.set(m.id, { topics: m.topics, at: this.deps.now() });
        // 不用計時器：隱藏的 leader 的計時器會被瀏覽器延後 (送出的分頁已合併過同一次 render 的訂閱)
        if (this.leader) {
          this.check(STALL_MS);
          this.deps.share?.post({ t: "conn", c: this.conn });
          this.sync();
          for (const t of m.topics) {
            const e = known.has(t) ? null : this.latest(t);
            if (e) this.deps.share?.post({ t: "event", e });
          }
        }
        break;
      }
      case "hello":
        this.posted = "";
        this.schedule(0);
        break;
      case "event":
        this.answered();
        if (!this.leader) this.dispatch(m.e);
        break;
      case "conn":
        this.answered();
        if (!this.leader) this.setConn(m.c);
        break;
    }
  }

  /** leader 還在：自己開的連線交還給它 */
  private answered(): void {
    const alone = this.alone();
    this.asked = null;
    if (alone) this.sync();
  }

  /** leader 沒有回覆：這個分頁自己連線 */
  private alone(): boolean {
    return !this.leader && this.asked !== null && this.deps.now() - this.asked >= LEADER_TTL_MS;
  }

  /** 連線中的 topic 最後的事件，`age` 算到現在；沒有時為 null */
  private latest(topic: string): StreamEvent | null {
    const l = this.last.get(topic);
    return l ? { ...l.e, age: l.e.age + Math.max(0, Math.round(this.deps.now() - l.at)) } : null;
  }

  /** 第一次訂閱時開始，之後一直檢查 */
  private watch(): void {
    this.watching = true;
    this.deps.setTimeout(() => {
      if (this.deps.now() - this.watched > GAP_MS) this.resumed();
      else this.check(STALL_MS);
      this.watched = this.deps.now();
      this.watch();
    }, WATCH_MS);
  }

  /** 太久沒有資料的連線當作斷線；重試的時間已過的立即重試 (隱藏的分頁計時器會被瀏覽器延後) */
  private check(stall: number): void {
    const now = this.deps.now();
    for (const c of this.conns.values()) {
      const ctl = c.ctl;
      if (ctl !== null && now - c.at > stall) {
        this.ended(c, ctl, false, new ApiError(0, "無法連線"));
        ctl.abort();
      } else if (c.timer !== null && c.due <= now) this.retry(c);
    }
  }

  private retry(c: Conn): void {
    if (c.timer !== null) this.deps.clearTimeout(c.timer);
    c.timer = null;
    this.sync();
  }

  /** 回到分頁、網路恢復、電腦喚醒：沒有資料或等待重試的立即重連，正在看的內容各自補抓一次 */
  resumed(): void {
    this.check(RESUME_STALL_MS);
    for (const c of [...this.conns.values()]) {
      if (c.timer === null) continue;
      c.failures = 0;
      this.retry(c);
    }
    this.posted = "";
    this.sync();
    if (!this.deps.hidden()) for (const fn of this.resumeListeners) fn();
  }

  onResume(fn: () => void): () => void {
    this.resumeListeners.add(fn);
    return () => {
      this.resumeListeners.delete(fn);
    };
  }

  /** 定期重送自己的訂閱；leader 同時清掉過期的分頁 */
  private beat(): void {
    this.deps.setTimeout(() => {
      this.posted = "";
      this.sync();
      this.beat();
    }, BEAT_MS);
  }

  /** 分頁關閉或進入 back/forward cache：撤回訂閱 (leader 的鎖由瀏覽器釋放；回來時下一次 beat 重送) */
  closing(): void {
    const share = this.deps.share;
    if (!share) return;
    this.posted = "";
    share.post({ t: "want", id: share.id, topics: [] });
  }

  private dispatch(e: StreamEvent): void {
    if (this.leader || this.listeners.has(e.topic)) this.last.set(e.topic, { e, at: this.deps.now() });
    for (const fn of this.listeners.get(e.topic) ?? []) fn(e);
  }

  subscribe(topic: string, fn: StreamListener): () => void {
    let set = this.listeners.get(topic);
    if (!set) {
      set = new Set();
      this.listeners.set(topic, set);
    }
    set.add(fn);
    if (!this.watching) {
      this.watched = this.deps.now();
      this.watch();
    }
    this.schedule(SETTLE_MS);
    if (this.last.has(topic)) {
      this.deps.setTimeout(() => {
        const e = this.listeners.get(topic)?.has(fn) ? this.latest(topic) : null;
        if (e) fn(e);
      }, 0);
    }
    return () => {
      const s = this.listeners.get(topic);
      if (!s) return;
      s.delete(fn);
      if (s.size === 0) {
        this.listeners.delete(topic);
        if (!this.leader) this.last.delete(topic);
      }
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
    if (this.leader) this.deps.share?.post({ t: "conn", c });
    for (const l of this.connListeners) l();
  }

  /** 分頁顯示狀態改變 */
  visibilityChanged(): void {
    this.sync();
  }

  /** 目前連線的 topic (測試用) */
  connected(): string[] {
    return topicSet([...this.conns.values()].filter((c) => c.ctl !== null).flatMap((c) => c.topics));
  }

  private drop(c: Conn): void {
    const ctl = c.ctl;
    c.ctl = null;
    ctl?.abort();
    if (c.timer !== null) this.deps.clearTimeout(c.timer);
    c.timer = null;
  }

  private schedule(ms: number): void {
    if (this.timer !== null) this.deps.clearTimeout(this.timer);
    this.timer = this.deps.setTimeout(() => {
      this.timer = null;
      this.sync();
    }, ms);
  }

  /** 這個分頁要的 topic：隱藏或未登入時沒有 */
  private mine(): string[] {
    return this.deps.hidden() || !this.deps.loggedIn() ? [] : topicSet(this.listeners.keys());
  }

  /**
   * 要開的連線，每條最多 MAX_TOPICS 個 topic：沒共用時是自己的；leader 是所有分頁的聯集，
   * 曾被拒絕 (400) 後改為每個分頁分開 (舊版的分頁送出新伺服器不接受的 topic 時，不拖累其他分頁)；其他分頁不連線
   */
  private groups(): string[][] {
    const mine = this.mine();
    const share = this.deps.share;
    if (!share) return chunk(mine);
    const key = mine.join("\n");
    if (key !== this.posted) {
      this.posted = key;
      // 送出前先記：回覆可能馬上到
      if (mine.length === 0) this.asked = null;
      else if (!this.leader && this.asked === null) {
        this.asked = this.deps.now();
        this.deps.setTimeout(() => this.sync(), LEADER_TTL_MS);
      }
      share.post({ t: "want", id: share.id, topics: mine });
    }
    if (this.alone()) return chunk(mine);
    if (!this.leader || !this.deps.loggedIn()) return [];
    const now = this.deps.now();
    const tabs: string[][] = [mine];
    for (const [id, w] of this.wants) {
      if (id === share.id) continue;
      if (now - w.at > WANT_TTL_MS) this.wants.delete(id);
      else tabs.push(w.topics);
    }
    if (!this.isolate) return chunk(topicSet(tabs.flat()));
    const taken = new Set<string>();
    return tabs.flatMap((t) => {
      const own = topicSet(t).filter((x) => !taken.has(x));
      for (const x of own) taken.add(x);
      return chunk(own);
    });
  }

  /** 連線與訂閱一致：不要的關閉，新的連線；等待重試中的不動 */
  private sync(): void {
    const want = new Map(this.groups().map((g) => [g.join("\n"), g]));
    for (const [k, c] of this.conns) {
      if (!want.has(k)) {
        this.drop(c);
        this.conns.delete(k);
      }
    }
    if (this.leader || !this.deps.share) {
      const on = new Set([...want.values()].flat());
      for (const t of this.last.keys()) if (!on.has(t)) this.last.delete(t);
    }
    for (const [k, topics] of want) {
      let c = this.conns.get(k);
      if (!c) {
        c = { topics, ctl: null, timer: null, due: 0, failures: 0, at: 0, down: false };
        this.conns.set(k, c);
      }
      if (c.ctl === null && c.timer === null) this.open(c);
    }
  }

  private open(c: Conn): void {
    const ctl = new AbortController();
    c.ctl = ctl;
    c.at = this.deps.now();
    const alive = () => {
      if (c.ctl === ctl) c.at = this.deps.now();
    };
    this.deps
      .open(c.topics, (e) => {
        if (c.ctl !== ctl) return;
        c.failures = 0;
        c.down = false;
        // 還有另一條斷線時不說已恢復
        if (![...this.conns.values()].some((x) => x.down)) this.setConn({ offline: false, retryAt: null });
        this.dispatch(e);
        if (this.leader) this.deps.share?.post({ t: "event", e });
      }, ctl.signal, alive)
      .then(
        () => this.ended(c, ctl, false, 0),
        (e: unknown) => this.ended(c, ctl, e instanceof DOMException && e.name === "AbortError", e),
      );
  }

  private ended(c: Conn, ctl: AbortController, aborted: boolean, err: unknown): void {
    if (aborted || c.ctl !== ctl) return;
    c.ctl = null;
    const wait = backoffMs(c.failures);
    c.due = this.deps.now() + wait;
    c.down = isOffline(err);
    if (c.down) this.setConn({ offline: true, retryAt: c.due });
    else if (![...this.conns.values()].some((x) => x.down)) this.setConn({ offline: false, retryAt: null });
    c.timer = this.deps.setTimeout(() => {
      c.timer = null;
      this.sync();
    }, wait);
    c.failures += 1;
    if (this.leader && !this.isolate && err instanceof ApiError && err.status === 400) {
      this.isolate = true;
      this.sync();
    }
  }
}

/** 拆成每條最多 MAX_TOPICS 個 */
export function chunk(topics: string[]): string[][] {
  const out: string[][] = [];
  for (let i = 0; i < topics.length; i += MAX_TOPICS) out.push(topics.slice(i, i + MAX_TOPICS));
  return out;
}

/** 瀏覽器的共用：要有 Web Locks 與 BroadcastChannel */
function browserShare(): Share | undefined {
  // 沒有 window 時 (Node 執行測試：有 navigator.locks 與 BroadcastChannel，但不是分頁) 不共用
  if (typeof window === "undefined" || typeof navigator === "undefined" || !navigator.locks || typeof BroadcastChannel === "undefined") return undefined;
  const ch = new BroadcastChannel("uran-stream");
  const id = typeof crypto !== "undefined" && "randomUUID" in crypto ? crypto.randomUUID() : String(Math.random());
  return {
    id,
    post: (m) => ch.postMessage(m),
    listen: (fn) => ch.addEventListener("message", (ev: MessageEvent) => fn(ev.data as ShareMsg)),
    lead: (fn) => {
      void navigator.locks.request("uran-stream", () => {
        fn();
        return new Promise<void>(() => {});
      });
    },
  };
}

const hub = new StreamHub({
  open: openStream,
  hidden: () => typeof document !== "undefined" && document.visibilityState === "hidden",
  loggedIn: canStream,
  setTimeout: (fn, ms) => globalThis.setTimeout(fn, ms) as unknown as number,
  clearTimeout: (id) => globalThis.clearTimeout(id),
  now: () => Date.now(),
  share: browserShare(),
});

if (typeof document !== "undefined") {
  document.addEventListener("visibilitychange", () => (document.visibilityState === "hidden" ? hub.visibilityChanged() : hub.resumed()));
  // 瀏覽器凍結的分頁解凍 (不一定會變成可見)
  document.addEventListener("resume", () => hub.resumed());
}
if (typeof window !== "undefined") {
  window.addEventListener("pagehide", () => hub.closing());
  window.addEventListener("online", () => hub.resumed());
}

/** 回到分頁、網路恢復、電腦喚醒時呼叫；回傳取消 */
export function onResume(fn: () => void): () => void {
  return hub.onResume(fn);
}

/** 訂閱一個 GET API 的即時更新；回傳取消訂閱 */
export function subscribe(topic: string, fn: StreamListener): () => void {
  return hub.subscribe(topic, fn);
}

/** 重新登入後立即恢復訂閱 (頁面沒有重新掛載時) */
export function resumeStream(): void {
  hub.visibilityChanged();
}

/** 與 uran 的連線狀態 (頁首的離線提示) */
export function useConnection(): ConnState {
  return useSyncExternalStore(
    (fn) => hub.onConnection(fn),
    () => hub.connection(),
    () => hub.connection(),
  );
}
