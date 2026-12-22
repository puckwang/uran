import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, ApiError, CSRF_KEY, isApiPath, loadSession, login, logout, restoreCsrf, setCsrf, setUnauthorizedHandler } from "../src/api/client";

type Call = { url: string; init: RequestInit };

function mockFetch(status: number, body: unknown, contentType = "application/json") {
  const calls: Call[] = [];
  const fn = vi.fn(async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    return new Response(body === undefined ? null : JSON.stringify(body), { status, headers: { "Content-Type": contentType } });
  });
  vi.stubGlobal("fetch", fn);
  return calls;
}

const headers = (c: Call) => c.init.headers as Record<string, string>;

const T1 = "a".repeat(64);
const T2 = "0123456789abcdef".repeat(4);

/** 代替 localStorage (vitest 為 node 環境) */
class MemoryStorage {
  map = new Map<string, string>();
  getItem(k: string) {
    return this.map.get(k) ?? null;
  }
  setItem(k: string, v: string) {
    this.map.set(k, v);
  }
  removeItem(k: string) {
    this.map.delete(k);
  }
}

/** 每個操作都丟例外的 storage (私密模式、被封鎖) */
const throwing = {
  getItem() {
    throw new DOMException("denied", "SecurityError");
  },
  setItem() {
    throw new DOMException("denied", "SecurityError");
  },
  removeItem() {
    throw new DOMException("denied", "SecurityError");
  },
};

let store: MemoryStorage;

beforeEach(() => {
  store = new MemoryStorage();
  vi.stubGlobal("localStorage", store);
  setCsrf(null);
  setUnauthorizedHandler(() => {});
});
afterEach(() => vi.unstubAllGlobals());

describe("api()", () => {
  it("GET：同源、帶 cookie 與 CSRF、不帶 body", async () => {
    setCsrf(T1);
    const calls = mockFetch(200, [{ id: 1 }]);
    expect(await api("/api/tasks?status=open")).toEqual([{ id: 1 }]);
    const c = calls[0]!;
    expect(c.url).toBe("/api/tasks?status=open");
    expect(c.init.method).toBe("GET");
    expect(c.init.credentials).toBe("same-origin");
    expect(c.init.mode).toBe("same-origin");
    expect(c.init.redirect).toBe("error");
    expect(c.init.cache).toBe("no-store");
    expect(c.init.referrerPolicy).toBe("same-origin");
    expect(c.init.body).toBeUndefined();
    expect(headers(c)["X-Uran-CSRF"]).toBe(T1);
    expect(headers(c)["Content-Type"]).toBeUndefined();
    // token 不在 URL
    expect(c.url).not.toContain(T1);
  });

  it("背景輪詢才帶 X-Uran-Poll: 1 (一般請求不帶)", async () => {
    setCsrf(T1);
    const calls = mockFetch(200, {});
    await api("/api/overview", { poll: true });
    await api("/api/overview");
    await api("/api/overview", { poll: false });
    expect(headers(calls[0]!)["X-Uran-Poll"]).toBe("1");
    expect(headers(calls[0]!)["X-Uran-CSRF"]).toBe(T1);
    expect("X-Uran-Poll" in headers(calls[1]!)).toBe(false);
    expect("X-Uran-Poll" in headers(calls[2]!)).toBe(false);
  });

  it("POST：帶 X-Uran-CSRF 與 application/json", async () => {
    setCsrf(T2);
    const calls = mockFetch(200, { id: 7 });
    expect(await api("/api/tasks", { method: "POST", body: { title: "a", body: "" } })).toEqual({ id: 7 });
    const c = calls[0]!;
    expect(c.init.method).toBe("POST");
    expect(headers(c)["X-Uran-CSRF"]).toBe(T2);
    expect(c.url).toBe("/api/tasks");
    expect(c.init.body).not.toContain(T2);
    expect(headers(c)["Content-Type"]).toBe("application/json");
    expect(c.init.body).toBe('{"title":"a","body":""}');
    // no-referrer 會讓瀏覽器送 `Origin: null` (Fetch 規範)，伺服器的 Origin 檢查會拒絕
    expect(c.init.referrerPolicy).toBe("same-origin");
    expect(c.init.mode).toBe("same-origin");
  });

  it("POST 沒有 body 時送 {}", async () => {
    setCsrf(T1);
    const calls = mockFetch(200, {});
    await api("/api/tasks/3/cancel", { method: "POST" });
    expect(calls[0]!.init.body).toBe("{}");
  });

  for (const status of [401, 403]) {
    it(`${status}：清掉 token (記憶體與 localStorage) 並呼叫回登入頁`, async () => {
      setCsrf(T1);
      expect(store.getItem(CSRF_KEY)).toBe(T1);
      const handler = vi.fn();
      setUnauthorizedHandler(handler);
      mockFetch(status, { error: "denied" });
      await expect(api("/api/overview")).rejects.toMatchObject({ status });
      expect(handler).toHaveBeenCalledTimes(1);
      expect(store.getItem(CSRF_KEY)).toBeNull();
      // token 已清掉：之後的請求不帶 CSRF，重新整理也讀不回來
      const calls = mockFetch(200, {});
      await api("/api/logout", { method: "POST" });
      expect(headers(calls[0]!)["X-Uran-CSRF"]).toBeUndefined();
      expect(restoreCsrf()).toBe(false);
    });
  }

  it("錯誤 body 的 error 與 field", async () => {
    mockFetch(400, { error: "must be 1 to 200 characters", field: "title" });
    const e = await api("/api/tasks", { method: "POST", body: {} }).catch((x: unknown) => x);
    expect(e).toBeInstanceOf(ApiError);
    expect((e as ApiError).status).toBe(400);
    expect((e as ApiError).message).toBe("must be 1 to 200 characters");
    expect((e as ApiError).field).toBe("title");
  });

  it("非 JSON 的錯誤回應用預設訊息", async () => {
    mockFetch(500, undefined, "text/html");
    await expect(api("/api/overview")).rejects.toMatchObject({ status: 500, message: "伺服器錯誤" });
  });

  it("網路錯誤", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await expect(api("/api/overview")).rejects.toMatchObject({ status: 0 });
  });

  it("拒絕非本站 API 的路徑，不呼叫 fetch", async () => {
    const calls = mockFetch(200, {});
    for (const p of ["https://evil.example/api/x", "//evil.example/api/x", "/api/../login", "/other", "api/tasks", "/api//x", "/api/x#y", "/api/\u202ex"]) {
      expect(isApiPath(p)).toBe(false);
      await expect(api(p)).rejects.toBeInstanceOf(ApiError);
    }
    expect(calls).toHaveLength(0);
    expect(isApiPath("/api/audit?source=host&days=7&q=%E4%B8%AD..&page=1")).toBe(true);
  });
});

describe("session", () => {
  it("登入後 token 存在 localStorage；重新整理時讀回並以 /api/session 確認", async () => {
    const calls = mockFetch(200, { csrf: T1 });
    await login("uran", "correct horse battery");
    expect(JSON.parse(calls[0]!.init.body as string)).toEqual({ user: "uran", password: "correct horse battery" });
    expect(store.getItem(CSRF_KEY)).toBe(T1);

    // 重新整理：重新載入模組 (記憶體消失)，只剩 localStorage
    vi.resetModules();
    const fresh = await import("../src/api/client");
    const s = mockFetch(200, { user: "uran" });
    expect(await fresh.loadSession()).toEqual({ user: "uran" });
    expect(s[0]!.url).toBe("/api/session");
    expect(headers(s[0]!)["X-Uran-CSRF"]).toBe(T1);
    expect(s[0]!.url).not.toContain(T1);
    const w = mockFetch(200, {});
    await fresh.api("/api/tasks", { method: "POST" });
    expect(headers(w[0]!)["X-Uran-CSRF"]).toBe(T1);
  });

  it("分頁共用：別的分頁登入後，這個分頁的請求改帶新的 token", async () => {
    setCsrf(T1);
    // 別的分頁重新登入 (同一個 localStorage)
    store.setItem(CSRF_KEY, T2);
    const calls = mockFetch(200, {});
    await api("/api/overview");
    expect(headers(calls[0]!)["X-Uran-CSRF"]).toBe(T2);
  });

  it("新分頁：localStorage 有 token 時直接沿用登入", async () => {
    store.setItem(CSRF_KEY, T1);
    vi.resetModules();
    const fresh = await import("../src/api/client");
    const calls = mockFetch(200, { user: "uran" });
    expect(await fresh.loadSession()).toEqual({ user: "uran" });
    expect(headers(calls[0]!)["X-Uran-CSRF"]).toBe(T1);
  });

  it("舊 token 的請求在別的分頁換新 token 後才回 401：不清掉新的、不回登入頁", async () => {
    setCsrf(T1);
    const handler = vi.fn();
    setUnauthorizedHandler(handler);
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        // 請求送出後別的分頁重新登入
        store.setItem(CSRF_KEY, T2);
        return new Response(JSON.stringify({ error: "denied" }), { status: 401, headers: { "Content-Type": "application/json" } });
      }),
    );
    await expect(api("/api/overview")).rejects.toMatchObject({ status: 401 });
    expect(handler).not.toHaveBeenCalled();
    expect(store.getItem(CSRF_KEY)).toBe(T2);
    const calls = mockFetch(200, {});
    await api("/api/overview");
    expect(headers(calls[0]!)["X-Uran-CSRF"]).toBe(T2);
  });

  it("localStorage 沒有 token (新分頁)：不呼叫 API，直接未登入", async () => {
    const calls = mockFetch(200, { user: "uran" });
    expect(await loadSession()).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("localStorage 的值格式不符：視為未登入，不送出", async () => {
    for (const bad of ["", "x", T1.toUpperCase(), `${T1}\r\nX-Evil: 1`, `${T1}0`]) {
      store.setItem(CSRF_KEY, bad);
      const calls = mockFetch(200, { user: "uran" });
      expect(await loadSession()).toBeNull();
      expect(calls).toHaveLength(0);
    }
  });

  it("storage 例外：讀不到就回登入頁；登入仍可用 (只留在記憶體)", async () => {
    vi.stubGlobal("localStorage", throwing);
    const calls = mockFetch(200, { user: "uran" });
    expect(restoreCsrf()).toBe(false);
    expect(await loadSession()).toBeNull();
    expect(calls).toHaveLength(0);
    mockFetch(200, { csrf: T2 });
    await login("uran", "correct horse battery");
    const w = mockFetch(200, {});
    await api("/api/overview");
    expect(headers(w[0]!)["X-Uran-CSRF"]).toBe(T2);
    // 讀取 localStorage 屬性本身就丟例外 (被封鎖的情況)
    vi.unstubAllGlobals();
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      get() {
        throw new DOMException("denied", "SecurityError");
      },
    });
    try {
      setCsrf(null);
      expect(restoreCsrf()).toBe(false);
      const none = mockFetch(200, { user: "uran" });
      expect(await loadSession()).toBeNull();
      expect(none).toHaveLength(0);
    } finally {
      delete (globalThis as { localStorage?: unknown }).localStorage;
    }
  });

  for (const status of [401, 403]) {
    it(`loadSession：伺服器回 ${status} 時清掉 token、回 null，不觸發回登入頁`, async () => {
      const handler = vi.fn();
      setUnauthorizedHandler(handler);
      store.setItem(CSRF_KEY, T1);
      mockFetch(status, { error: "denied" });
      expect(await loadSession()).toBeNull();
      expect(handler).not.toHaveBeenCalled();
      expect(store.getItem(CSRF_KEY)).toBeNull();
      const calls = mockFetch(200, {});
      await api("/api/tasks", { method: "POST" });
      expect(headers(calls[0]!)["X-Uran-CSRF"]).toBeUndefined();
    });
  }

  it("login：密碼錯誤 (401) 不觸發回登入頁；回應沒有正確的 token 時失敗", async () => {
    const handler = vi.fn();
    setUnauthorizedHandler(handler);
    mockFetch(401, { error: "invalid" });
    await expect(login("uran", "wrong password!!")).rejects.toMatchObject({ status: 401 });
    expect(handler).not.toHaveBeenCalled();
    mockFetch(200, { csrf: "short" });
    await expect(login("uran", "correct horse battery")).rejects.toBeInstanceOf(ApiError);
    expect(store.getItem(CSRF_KEY)).toBeNull();
  });

  it("logout 後清掉 token (記憶體與 localStorage)", async () => {
    setCsrf(T1);
    const calls = mockFetch(200, {});
    await logout();
    expect(headers(calls[0]!)["X-Uran-CSRF"]).toBe(T1);
    expect(store.getItem(CSRF_KEY)).toBeNull();
    const after = mockFetch(200, {});
    await api("/api/tasks", { method: "POST" });
    expect(headers(after[0]!)["X-Uran-CSRF"]).toBeUndefined();
  });

  it("logout 失敗 (網路錯誤) 也清掉 token", async () => {
    setCsrf(T1);
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await expect(logout()).rejects.toBeInstanceOf(ApiError);
    expect(store.getItem(CSRF_KEY)).toBeNull();
    expect(restoreCsrf()).toBe(false);
  });
});
