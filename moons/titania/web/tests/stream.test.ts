import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError, openStream, parseStreamBlock, setCsrf, setUnauthorizedHandler, type StreamEvent } from "../src/api/client";
import { BACKOFF, backoffMs, isOffline, olderThan, SETTLE_MS, StreamHub, topicSet } from "../src/lib/stream";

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

/** 假的連線與計時器 */
function harness() {
  const opened: { topics: string[]; emit: (e: StreamEvent) => void; end: (err?: unknown) => void; signal: AbortSignal }[] = [];
  const timers = new Map<number, { fn: () => void; at: number }>();
  let now = 0;
  let next = 1;
  let hidden = false;
  let loggedIn = true;
  const hub = new StreamHub({
    open: (topics, onEvent, signal) =>
      new Promise<void>((resolve, reject) => {
        const end = (err?: unknown) => (err === undefined ? resolve() : reject(err));
        signal.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
        opened.push({ topics, emit: onEvent, end, signal });
      }),
    hidden: () => hidden,
    loggedIn: () => loggedIn,
    setTimeout: (fn, ms) => {
      const id = next++;
      timers.set(id, { fn, at: now + ms });
      return id;
    },
    clearTimeout: (id) => {
      timers.delete(id);
    },
    now: () => now,
  });
  const advance = async (ms: number) => {
    now += ms;
    for (;;) {
      const due = [...timers.entries()].filter(([, t]) => t.at <= now).sort((a, b) => a[1].at - b[1].at)[0];
      if (!due) break;
      timers.delete(due[0]);
      due[1].fn();
      await Promise.resolve();
    }
    // 讓 promise 的結束處理跑完
    for (let i = 0; i < 5; i++) await Promise.resolve();
  };
  return {
    hub,
    opened,
    advance,
    setHidden: (v: boolean) => {
      hidden = v;
    },
    setLoggedIn: (v: boolean) => {
      loggedIn = v;
    },
  };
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
