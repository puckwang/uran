import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, openStream, parseStreamBlock, setCsrf, setUnauthorizedHandler, type StreamEvent } from "../src/api/client";
import { asShareMsg, BACKOFF, backoffMs, BEAT_MS, chunk, MAX_TOPICS, isOffline, LEADER_TTL_MS, olderThan, SETTLE_MS, type Share, type ShareMsg, StreamHub, topicSet, STALL_MS, WANT_TTL_MS, WATCH_MS } from "../src/lib/stream";

describe("SSE 事件的解析", () => {
  it("只取 event: data 的一行 JSON", () => {
    expect(parseStreamBlock('event: data\ndata: {"topic":"/api/agents","age":0,"status":200,"body":[1]}')).toEqual({ topic: "/api/agents", status: 200, age: 0, body: [1] });
    // 冒號後的一個空白可省略
    expect(parseStreamBlock('event:data\ndata:{"topic":"t","age":0,"status":409,"body":{"error":"x"}}')).toEqual({ topic: "t", status: 409, age: 0, body: { error: "x" } });
    // body 為 null 也是資料
    expect(parseStreamBlock('event: data\ndata: {"topic":"t","age":0,"status":200,"body":null}')).toEqual({ topic: "t", status: 200, age: 0, body: null });
  });

  it("註解、未知事件、格式不符的忽略", () => {
    for (const b of [
      ": ping",
      "",
      'data: {"topic":"t","age":0,"status":200,"body":1}', // 沒有 event: data
      'event: other\ndata: {"topic":"t","age":0,"status":200,"body":1}',
      "event: data",
      "event: data\ndata: not json",
      'event: data\ndata: {"topic":1,"age":0,"status":200,"body":1}',
      'event: data\ndata: {"topic":"t","age":0,"status":"200","body":1}',
      'event: data\ndata: {"topic":"t","age":0,"status":200.5,"body":1}',
      'event: data\ndata: {"topic":"t","age":0,"status":200}',
      'event: data\ndata: {"topic":"t","status":200,"body":1}', // 沒有 age
      'event: data\ndata: {"topic":"t","age":-1,"status":200,"body":1}',
      'event: data\ndata: {"topic":"t","age":1.5,"status":200,"body":1}',
      'event: data\ndata: {"topic":"t","age":"0","status":200,"body":1}',
      "event: data\ndata: null",
      'event: data\ndata: ["t",200,1]',
    ]) {
      expect(parseStreamBlock(b), b).toBeNull();
    }
  });
});

describe("重試與訂閱的集合", () => {
  it("1、2、4、8、16、30 秒，之後每 30 秒", () => {
    expect(BACKOFF).toEqual([1000, 2000, 4000, 8000, 16000, 30000]);
    expect([0, 1, 2, 3, 4, 5, 6, 50].map(backoffMs)).toEqual([1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
  });

  it("比畫面上 GET 的請求更早抓的推送不套用", () => {
    const e = (age: number) => ({ topic: "t", status: 200, age, body: null });
    // GET 在 1000 開始；現在 1500
    expect(olderThan(e(600), 1000, 1500)).toBe(true); // 900 開始抓
    expect(olderThan(e(500), 1000, 1500)).toBe(false); // 同時
    expect(olderThan(e(0), 1000, 1500)).toBe(false);
    // 還沒有 GET 的結果
    expect(olderThan(e(10_000_000), -Infinity, 1500)).toBe(false);
  });

  it("排序、去重", () => {
    expect(topicSet(["/api/system", "/api/agents", "/api/system"])).toEqual(["/api/agents", "/api/system"]);
  });
});

type Opened = { topics: string[]; emit: (e: StreamEvent) => void; end: (err?: unknown) => void; signal: AbortSignal; done?: boolean };

/** 假的時鐘與計時器 (多個分頁共用) */
function clock() {
  const timers = new Map<number, { fn: () => void; at: number }>();
  let now = 0;
  let next = 1;
  const advance = async (ms: number) => {
    const end = now + ms;
    for (;;) {
      const due = [...timers.entries()].filter(([, t]) => t.at <= end).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      now = Math.max(now, due[1].at);
      timers.delete(due[0]);
      due[1].fn();
      await Promise.resolve();
    }
    now = end;
    // 讓 promise 的結束處理跑完
    for (let i = 0; i < 5; i++) await Promise.resolve();
  };
  return {
    advance,
    /** 電腦休眠：時間過去，計時器都沒跑 */
    sleep: (ms: number) => {
      now += ms;
    },
    setTimeout: (fn: () => void, ms: number) => {
      const id = next++;
      timers.set(id, { fn, at: now + ms });
      return id;
    },
    clearTimeout: (id: number) => {
      timers.delete(id);
    },
    now: () => now,
  };
}

/** 假的連線：一個分頁的 */
function harness(c = clock(), share?: Share) {
  const opened: Opened[] = [];
  let hidden = false;
  let loggedIn = true;
  let silent = false;
  const hub = new StreamHub({
    open: (topics, onEvent, signal, onAlive) =>
      new Promise<void>((resolve, reject) => {
        const o: Opened = { topics, emit: onEvent, end: () => {}, signal };
        o.end = (err?: unknown) => {
          o.done = true;
          if (err === undefined) resolve();
          else reject(err);
        };
        signal.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
        opened.push(o);
        // 伺服器每秒的 `: ping`
        const ping = () => {
          if (o.done || signal.aborted) return;
          if (!silent) onAlive?.();
          c.setTimeout(ping, 1000);
        };
        c.setTimeout(ping, 1000);
      }),
    hidden: () => hidden,
    loggedIn: () => loggedIn,
    setTimeout: c.setTimeout,
    clearTimeout: c.clearTimeout,
    now: c.now,
    share,
  });
  return {
    hub,
    opened,
    advance: c.advance,
    setHidden: (v: boolean) => {
      hidden = v;
    },
    /** 連線還在，但不再收到任何資料 */
    setSilent: (v: boolean) => {
      silent = v;
    },
    setLoggedIn: (v: boolean) => {
      loggedIn = v;
    },
  };
}

/** 假的 BroadcastChannel 與 Web Locks：訊息不送回自己；鎖依要求的順序給，分頁關閉時交給下一個 */
function browser() {
  const c = clock();
  const tabs: { id: string; listeners: ((m: ShareMsg) => void)[]; closed: boolean; frozen: boolean }[] = [];
  const queue: { id: string; fn: () => void }[] = [];
  let holder: string | null = null;
  const log: ShareMsg[] = [];
  const grant = () => {
    if (holder !== null) return;
    const w = queue.shift();
    if (!w) return;
    holder = w.id;
    w.fn();
  };
  const open = () => {
    const tab = { id: `tab${tabs.length + 1}`, listeners: [] as ((m: ShareMsg) => void)[], closed: false, frozen: false };
    tabs.push(tab);
    const share: Share = {
      id: tab.id,
      post: (m) => {
        if (tab.closed) return;
        // structured clone 的效果：收到的是複本
        const copy = JSON.parse(JSON.stringify(m)) as ShareMsg;
        log.push(copy);
        for (const t of tabs) if (t !== tab && !t.closed && !t.frozen) for (const l of t.listeners) l(copy);
      },
      listen: (fn) => tab.listeners.push(fn),
      lead: (fn) => {
        queue.push({ id: tab.id, fn });
        grant();
      },
    };
    const h = harness(c, share);
    return {
      ...h,
      id: tab.id,
      /** 被瀏覽器凍結：收不到訊息 */
      setFrozen: (v: boolean) => {
        tab.frozen = v;
      },
      /** 關閉分頁；crash 為 true 時不送撤回 (當掉或被系統終止) */
      close: (crash = false) => {
        if (!crash) h.hub.closing();
        tab.closed = true;
        for (const o of h.opened) o.signal.dispatchEvent(new Event("abort"));
        const i = queue.findIndex((w) => w.id === tab.id);
        if (i >= 0) queue.splice(i, 1);
        if (holder === tab.id) {
          holder = null;
          grant();
        }
      },
    };
  };
  return { open, advance: c.advance, log };
}

describe("每個分頁一條串流", () => {
  it("同一次 render 的訂閱合併成一條連線，事件交給該 topic 的訂閱者", async () => {
    const h = harness();
    const got: string[] = [];
    h.hub.subscribe("/api/agents", (e) => got.push(`a:${String(e.body)}`));
    h.hub.subscribe("/api/system", (e) => got.push(`s:${String(e.body)}`));
    h.hub.subscribe("/api/agents", (e) => got.push(`a2:${String(e.body)}`));
    expect(h.opened).toHaveLength(0);
    await h.advance(SETTLE_MS);
    expect(h.opened.map((o) => o.topics)).toEqual([["/api/agents", "/api/system"]]);
    h.opened[0]!.emit({ topic: "/api/agents", status: 200, age: 0, body: 1 });
    h.opened[0]!.emit({ topic: "/api/other", status: 200, age: 0, body: 2 });
    expect(got).toEqual(["a:1", "a2:1"]);
    expect(h.hub.connected()).toEqual(["/api/agents", "/api/system"]);
  });

  it("訂閱改變時重新連線 (舊的中止)；集合相同時不重連；沒有訂閱時關閉", async () => {
    const h = harness();
    const offA = h.hub.subscribe("/api/agents", () => {});
    await h.advance(SETTLE_MS);
    const offS = h.hub.subscribe("/api/system", () => {});
    await h.advance(SETTLE_MS);
    expect(h.opened).toHaveLength(2);
    expect(h.opened[0]!.signal.aborted).toBe(true);
    expect(h.opened[1]!.topics).toEqual(["/api/agents", "/api/system"]);
    // 另一個元件訂閱同一個 topic：集合不變
    const offA2 = h.hub.subscribe("/api/agents", () => {});
    await h.advance(SETTLE_MS);
    expect(h.opened).toHaveLength(2);
    offA2();
    offS();
    await h.advance(SETTLE_MS);
    expect(h.opened).toHaveLength(3);
    expect(h.opened[2]!.topics).toEqual(["/api/agents"]);
    offA();
    await h.advance(SETTLE_MS);
    expect(h.opened[2]!.signal.aborted).toBe(true);
    expect(h.hub.connected()).toEqual([]);
    expect(h.opened).toHaveLength(3);
  });

  it("斷線後依 1、2、4… 秒重試；收到事件後重新計算", async () => {
    const h = harness();
    h.hub.subscribe("/api/agents", () => {});
    await h.advance(SETTLE_MS);
    h.opened[0]!.end();
    await h.advance(0);
    await h.advance(999);
    expect(h.opened).toHaveLength(1);
    await h.advance(1);
    expect(h.opened).toHaveLength(2);
    h.opened[1]!.end(new ApiError(503, "too many streams"));
    await h.advance(0);
    await h.advance(1999);
    expect(h.opened).toHaveLength(2);
    await h.advance(1);
    expect(h.opened).toHaveLength(3);
    // 連上並收到事件：下一次斷線又從 1 秒開始
    h.opened[2]!.emit({ topic: "/api/agents", status: 200, age: 0, body: null });
    h.opened[2]!.end();
    await h.advance(0);
    await h.advance(1000);
    expect(h.opened).toHaveLength(4);
  });

  it("分頁隱藏時關閉，回到前景時重新連線；未登入時不連線", async () => {
    const h = harness();
    h.hub.subscribe("/api/agents", () => {});
    await h.advance(SETTLE_MS);
    h.setHidden(true);
    h.hub.visibilityChanged();
    expect(h.opened[0]!.signal.aborted).toBe(true);
    await h.advance(60_000);
    expect(h.opened).toHaveLength(1);
    h.setHidden(false);
    h.hub.visibilityChanged();
    await h.advance(0);
    expect(h.opened).toHaveLength(2);
    // 401 之後 token 已清掉：重試時不連線
    h.setLoggedIn(false);
    h.opened[1]!.end(new ApiError(401, "login required"));
    await h.advance(0);
    await h.advance(120_000);
    expect(h.opened).toHaveLength(2);
  });
});

describe("openStream", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    setCsrf(null);
  });

  const T = "c".repeat(64);

  function sse(chunks: string[], status = 200, type = "text/event-stream") {
    const calls: { url: string; init: RequestInit }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit) => {
        calls.push({ url, init });
        const enc = new TextEncoder();
        const body = new ReadableStream<Uint8Array>({
          start(c) {
            for (const x of chunks) c.enqueue(enc.encode(x));
            c.close();
          },
        });
        return new Response(body, { status, headers: { "Content-Type": type } });
      }),
    );
    return calls;
  }

  it("POST /api/stream：token、X-Uran-Poll、JSON；事件跨 chunk 也能組回", async () => {
    vi.stubGlobal("localStorage", undefined);
    setCsrf(T);
    const calls = sse([": ping\n\nevent: data\ndata: {\"topic\":\"/api/agents\",\"age\":12,\"sta", 'tus":200,"body":["中文"]}\n', "\n: ping\n\n"]);
    const got: StreamEvent[] = [];
    await openStream(["/api/agents"], (e) => got.push(e), new AbortController().signal);
    expect(got).toEqual([{ topic: "/api/agents", status: 200, age: 12, body: ["中文"] }]);
    expect(calls[0]!.url).toBe("/api/stream");
    const init = calls[0]!.init;
    expect(init.method).toBe("POST");
    expect(init.body).toBe(JSON.stringify({ topics: ["/api/agents"] }));
    expect(init.headers).toMatchObject({ "X-Uran-CSRF": T, "X-Uran-Poll": "1", "Content-Type": "application/json" });
    expect(init.mode).toBe("same-origin");
    expect(init.redirect).toBe("error");
  });

  it("不合格的 topic 不送出", async () => {
    const calls = sse([]);
    for (const t of [["https://evil.example/api/agents"], ["//evil/api"], ["/api/../x"], []]) {
      await expect(openStream(t, () => {}, new AbortController().signal)).rejects.toBeInstanceOf(ApiError);
    }
    expect(calls).toHaveLength(0);
  });

  it("401：清掉 token 並回登入頁；不是 event-stream 時以錯誤結束", async () => {
    vi.stubGlobal("localStorage", undefined);
    setCsrf(T);
    let redirected = 0;
    setUnauthorizedHandler(() => redirected++);
    sse(['{"error":"login required"}'], 401, "application/json");
    await expect(openStream(["/api/agents"], () => {}, new AbortController().signal)).rejects.toMatchObject({ status: 401, message: "login required" });
    expect(redirected).toBe(1);
    sse(["<html>"], 200, "text/html");
    await expect(openStream(["/api/agents"], () => {}, new AbortController().signal)).rejects.toBeInstanceOf(ApiError);
    setUnauthorizedHandler(() => {});
  });
});

describe("連線狀態 (頁首的離線提示)", () => {
  it("連不上或 5xx 時離線並記下次重試的時間；收到事件後恢復；4xx 與正常結束不算離線", async () => {
    const h = harness();
    h.hub.subscribe("/api/agents", () => {});
    await h.advance(SETTLE_MS);
    expect(h.hub.connection()).toEqual({ offline: false, retryAt: null });
    h.opened[0]!.end(new ApiError(0, "無法連線"));
    await h.advance(0);
    // now = 50，第一次失敗等 1 秒
    expect(h.hub.connection()).toEqual({ offline: true, retryAt: SETTLE_MS + 1000 });
    await h.advance(1000);
    h.opened[1]!.end(new ApiError(503, "伺服器錯誤"));
    await h.advance(0);
    expect(h.hub.connection()).toEqual({ offline: true, retryAt: SETTLE_MS + 1000 + 2000 });
    await h.advance(2000);
    h.opened[2]!.emit({ topic: "/api/agents", status: 200, age: 0, body: 1 });
    expect(h.hub.connection()).toEqual({ offline: false, retryAt: null });
    h.opened[2]!.end(new ApiError(400, "bad"));
    await h.advance(0);
    expect(h.hub.connection().offline).toBe(false);
  });

  it("isOffline：status 0 與 5xx", () => {
    expect([0, 500, 503, 400, 401, 404].map((s) => isOffline(new ApiError(s, "x")))).toEqual([true, true, true, false, false, false]);
    expect(isOffline(new Error("x"))).toBe(false);
  });
});

describe("分頁與視窗共用一條串流", () => {
  const live = (o: Opened[]) => o.filter((x) => !x.signal.aborted && !x.done);

  it("只有 leader 連線，訂閱是所有分頁的聯集，事件分給有訂閱的分頁", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    expect(a.hub.leading()).toBe(true);
    expect(c.hub.leading()).toBe(false);
    const gotA: string[] = [];
    const gotC: string[] = [];
    a.hub.subscribe("/api/agents", (e) => gotA.push(String(e.body)));
    c.hub.subscribe("/api/chats", (e) => gotC.push(String(e.body)));
    c.hub.subscribe("/api/agents", (e) => gotC.push(`a${String(e.body)}`));
    await b.advance(SETTLE_MS);
    expect(c.opened).toHaveLength(0);
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/agents", "/api/chats"]]);
    const conn = live(a.opened)[0]!;
    conn.emit({ topic: "/api/chats", status: 200, age: 0, body: 1 });
    conn.emit({ topic: "/api/agents", status: 200, age: 0, body: 2 });
    expect(gotA).toEqual(["2"]);
    expect(gotC).toEqual(["1", "a2"]);
  });

  it("分頁取消訂閱或隱藏時從聯集移除；沒人要時 leader 關閉連線", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    a.hub.subscribe("/api/agents", () => {});
    const off = c.hub.subscribe("/api/chats", () => {});
    await b.advance(SETTLE_MS);
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/agents", "/api/chats"]]);
    off();
    await b.advance(SETTLE_MS);
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/agents"]]);
    // leader 隱藏：自己的不要了，別的分頁的仍要
    c.hub.subscribe("/api/tasks", () => {});
    await b.advance(SETTLE_MS);
    a.setHidden(true);
    a.hub.visibilityChanged();
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/tasks"]]);
    c.setHidden(true);
    c.hub.visibilityChanged();
    expect(live(a.opened)).toHaveLength(0);
  });

  it("leader 關閉時下一個分頁接手，用已知的訂閱立即連線", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    const d = b.open();
    a.hub.subscribe("/api/agents", () => {});
    c.hub.subscribe("/api/chats", () => {});
    d.hub.subscribe("/api/tasks", () => {});
    await b.advance(SETTLE_MS);
    a.close();
    expect(c.hub.leading()).toBe(true);
    expect(live(c.opened).map((o) => o.topics)).toEqual([["/api/chats", "/api/tasks"]]);
    expect(d.opened).toHaveLength(0);
  });

  it("分頁沒有撤回就消失：超過時限後從聯集移除；還在的分頁定期重送", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    const d = b.open();
    a.hub.subscribe("/api/agents", () => {});
    c.hub.subscribe("/api/chats", () => {});
    d.hub.subscribe("/api/tasks", () => {});
    await b.advance(SETTLE_MS);
    // c 當掉：沒有撤回，也不再重送
    c.close(true);
    await b.advance(WANT_TTL_MS);
    expect(live(a.opened).at(-1)!.topics).toEqual(["/api/agents", "/api/chats", "/api/tasks"]);
    await b.advance(BEAT_MS);
    expect(live(a.opened).at(-1)!.topics).toEqual(["/api/agents", "/api/tasks"]);
  });

  it("後來才訂閱已連線的 topic：補上最後的內容，不等下一次改變", async () => {
    const b = browser();
    const a = b.open();
    a.hub.subscribe("/api/system", () => {});
    await b.advance(SETTLE_MS);
    live(a.opened)[0]!.emit({ topic: "/api/system", status: 200, age: 5, body: 1 });
    await b.advance(1000);
    const c = b.open();
    const got: StreamEvent[] = [];
    c.hub.subscribe("/api/system", (e) => got.push(e));
    // 同一個分頁的另一個元件
    a.hub.subscribe("/api/system", (e) => got.push(e));
    await b.advance(SETTLE_MS);
    expect(a.opened).toHaveLength(1);
    expect(got.map((e) => [e.body, e.age]).sort()).toEqual([[1, 1005], [1, 1055]]);
    // 沒有人要之後不留著
    a.setHidden(true);
    a.hub.visibilityChanged();
    c.setHidden(true);
    c.hub.visibilityChanged();
    a.hub.subscribe("/api/system", (e) => got.push(e));
    await b.advance(SETTLE_MS);
    expect(got).toHaveLength(2);
  });

  it("leader 沒有回覆 (被凍結)：自己連線；它回來後再共用", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    a.setFrozen(true);
    const got: unknown[] = [];
    c.hub.subscribe("/api/agents", (e) => got.push(e.body));
    await b.advance(SETTLE_MS);
    expect(c.opened).toHaveLength(0);
    await b.advance(LEADER_TTL_MS);
    expect(live(c.opened).map((o) => o.topics)).toEqual([["/api/agents"]]);
    live(c.opened)[0]!.emit({ topic: "/api/agents", status: 200, age: 0, body: 1 });
    expect(got).toEqual([1]);
    a.setFrozen(false);
    await b.advance(BEAT_MS);
    expect(live(c.opened)).toHaveLength(0);
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/agents"]]);
  });

  it("連線狀態由 leader 分給其他分頁", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    c.hub.subscribe("/api/agents", () => {});
    await b.advance(SETTLE_MS);
    live(a.opened)[0]!.end(new ApiError(0, "無法連線"));
    await b.advance(0);
    expect(c.hub.connection()).toEqual({ offline: true, retryAt: SETTLE_MS + 1000 });
    await b.advance(1000);
    live(a.opened)[0]!.emit({ topic: "/api/agents", status: 200, age: 0, body: null });
    expect(c.hub.connection()).toEqual({ offline: false, retryAt: null });
  });

  it("聯集超過一條連線的上限 (32) 時拆成多條", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    const topics = (p: string, n: number) => Array.from({ length: n }, (_, i) => `/api/chats/events?id=${p}${String(i).padStart(2, "0")}`);
    for (const t of topics("a", 20)) a.hub.subscribe(t, () => {});
    for (const t of topics("c", 20)) c.hub.subscribe(t, () => {});
    await b.advance(SETTLE_MS);
    const all = topicSet([...topics("a", 20), ...topics("c", 20)]);
    expect(live(a.opened).map((o) => o.topics)).toEqual([all.slice(0, 32), all.slice(32)]);
    expect(chunk([])).toEqual([]);
    expect(chunk(all).map((x) => x.length)).toEqual([MAX_TOPICS, 8]);
  });

  it("共用的連線被拒絕 (400) 後改為每個分頁分開：有問題的分頁單獨重試，不拖累其他分頁", async () => {
    const b = browser();
    const a = b.open();
    const c = b.open();
    const gotA: unknown[] = [];
    a.hub.subscribe("/api/agents", (e) => gotA.push(e.body));
    c.hub.subscribe("/api/agents", () => {});
    c.hub.subscribe("/api/old-topic", () => {});
    await b.advance(SETTLE_MS);
    live(a.opened)[0]!.end(new ApiError(400, "invalid topic"));
    await b.advance(0);
    // 自己的與另一個分頁其餘的分開；已由別條連線取得的 topic 不重複
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/agents"], ["/api/old-topic"]]);
    const bad = live(a.opened)[1]!;
    bad.end(new ApiError(400, "invalid topic"));
    await b.advance(0);
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/agents"]]);
    live(a.opened)[0]!.emit({ topic: "/api/agents", status: 200, age: 0, body: 1 });
    expect(gotA).toEqual([1]);
    // 有問題的那條依退避重試
    await b.advance(1000);
    expect(live(a.opened).map((o) => o.topics)).toEqual([["/api/agents"], ["/api/old-topic"]]);
  });

  it("收到的訊息只接受預期的形狀", () => {
    expect(asShareMsg({ t: "want", id: "x", topics: ["/api/agents"] })).toEqual({ t: "want", id: "x", topics: ["/api/agents"] });
    expect(asShareMsg({ t: "want", id: "x", topics: [1] })).toBeNull();
    expect(asShareMsg({ t: "want", topics: [] })).toBeNull();
    expect(asShareMsg({ t: "conn", c: { offline: "yes", retryAt: null } })).toBeNull();
    expect(asShareMsg({ t: "conn", c: { offline: true, retryAt: "1" } })).toBeNull();
    expect(asShareMsg({ t: "conn", c: { offline: true, retryAt: 5, extra: 1 } })).toEqual({ t: "conn", c: { offline: true, retryAt: 5 } });
    expect(asShareMsg({ t: "event", e: { topic: 1, age: 0 } })).toBeNull();
    expect(asShareMsg({ t: "nope" })).toBeNull();
    expect(asShareMsg(null)).toBeNull();
    expect(asShareMsg("want")).toBeNull();
  });
});

const ev = (topic: string): StreamEvent => ({ topic, status: 200, age: 0, body: [] });

describe("連線停住", () => {
  it("沒有資料時顯示斷線並重連，收到資料後恢復", async () => {
    const h = harness();
    h.hub.subscribe("/api/chats", () => {});
    await h.advance(SETTLE_MS);
    h.opened[0]!.emit(ev("/api/chats"));
    await h.advance(60_000);
    expect(h.opened).toHaveLength(1);
    h.setSilent(true);
    await h.advance(STALL_MS + 2 * WATCH_MS);
    expect(h.opened[0]!.signal.aborted).toBe(true);
    expect(h.opened).toHaveLength(2);
    expect(h.hub.connection().offline).toBe(true);
    h.setSilent(false);
    h.opened[1]!.emit(ev("/api/chats"));
    expect(h.hub.connection()).toEqual({ offline: false, retryAt: null });
  });

  it("電腦喚醒：立即重連並通知補抓；連線正常時回到分頁只通知", async () => {
    const c = clock();
    const h = harness(c);
    const got = vi.fn();
    h.hub.onResume(got);
    h.hub.subscribe("/api/chats", () => {});
    await h.advance(SETTLE_MS);
    await h.advance(5000);
    h.hub.resumed();
    expect(got).toHaveBeenCalledTimes(1);
    expect(h.opened).toHaveLength(1);
    h.setSilent(true);
    c.sleep(3600_000);
    await h.advance(WATCH_MS);
    expect(got.mock.calls.length).toBeGreaterThan(1);
    expect(h.opened).toHaveLength(2);
  });

  it("等待重試時網路恢復：立即重連", async () => {
    const h = harness();
    h.hub.subscribe("/api/chats", () => {});
    await h.advance(SETTLE_MS);
    for (let i = 0; i < 6; i++) {
      h.opened.at(-1)!.end(new ApiError(0, "無法連線"));
      await h.advance(i < 5 ? 17_000 : 1000);
    }
    const n = h.opened.length;
    h.hub.resumed();
    expect(h.opened).toHaveLength(n + 1);
  });

  it("隱藏的 leader 停住：其他分頁送來訂閱時就重連，並告訴它們斷線", async () => {
    const b = browser();
    const a = b.open();
    const t = b.open();
    a.setHidden(true);
    a.hub.visibilityChanged();
    t.hub.subscribe("/api/chats", () => {});
    await b.advance(SETTLE_MS + 10);
    expect(a.opened).toHaveLength(1);
    a.setSilent(true);
    await b.advance(STALL_MS + BEAT_MS);
    expect(a.opened.length).toBeGreaterThan(1);
    expect(t.hub.connection().offline).toBe(true);
  });
});
