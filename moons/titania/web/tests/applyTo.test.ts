import { afterEach, describe, expect, it, vi } from "vitest";
import type { HostView } from "../src/api/types";
import { sendTo, sentText, targetsOf } from "../src/lib/applyTo";

const host = (name: string, more: Partial<HostView> = {}): HostView => ({ name, destination: "", state: "connected", since_ms: 0, unsent: 0, ...more }) as HostView;
const follow = (more = {}) => ({ done: true, restart: false, ...more });

describe("可以寫進的主機", () => {
  it("只列設定跟著的；連不上的列出但不能選；標出還沒有值與沒有加密", () => {
    const missing = [{ kind: "env_secret" as const, environment: "web", name: "TOKEN" }];
    const hosts = [host("a", { follow: follow({ missing, encrypted: false }) }), host("b"), host("c", { state: "failed" }), host("d", { follow: follow() })];
    expect(targetsOf(hosts, { kind: "env_secret", environment: "web", name: "TOKEN" })).toEqual([
      { host: "a", lacks: true, plain: true, down: false },
      { host: "c", lacks: false, plain: false, down: true },
      { host: "d", lacks: false, plain: false, down: false },
    ]);
    // 別的環境、別種同名的不算
    expect(targetsOf(hosts, { kind: "env_secret", environment: "dev", name: "TOKEN" })[0]!.lacks).toBe(false);
    expect(targetsOf(hosts, { kind: "env_secret_file", environment: "web", name: "TOKEN" })[0]!.lacks).toBe(false);
  });
});

describe("寫進幾台", () => {
  afterEach(() => vi.unstubAllGlobals());
  const answer = (f: (url: string) => [number, unknown]) => {
    const urls: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      urls.push(url);
      const [status, body] = f(url);
      return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
    });
    return urls;
  };
  it("一台失敗不影響其他台，說明是哪台、為什麼", async () => {
    const urls = answer((u) => (u.startsWith("/api/h/bad/") ? [409, { error: "the secrets of this uran are locked after a restart: enter the recovery code (uran encrypt unlock)" }] : [200, {}]));
    const s = await sendTo(["good", "bad"], (api) => api("/api/settings/secrets", { method: "POST", body: {} }));
    expect(urls.sort()).toEqual(["/api/h/bad/settings/secrets", "/api/h/good/settings/secrets"]);
    expect(s.ok).toEqual(["good"]);
    const t = sentText("已儲存", s);
    expect(t.notice).toBeNull();
    expect(t.error).toContain("已儲存，並同步至 good。沒有同步至 bad：Secret 鎖著，沒有寫入");
    // 只同步現有的值
    expect(sentText(null, { ok: ["vm"], failed: [] })).toEqual({ notice: "已同步至 vm；在那台套用後才會生效", error: null });
    expect(sentText(null, { ok: [], failed: [{ host: "vm", why: "連不上" }] })).toEqual({ notice: null, error: "沒有同步至 vm：連不上" });
    expect(sentText("已儲存", { ok: [], failed: [] })).toEqual({ notice: "已儲存", error: null });
  });
  it("新的名稱等那台的設定跟上才寫；等不到時仍送一次", async () => {
    let seen = 0;
    const urls = answer((u) => (u.endsWith("/list") ? [200, ++seen >= 3] : [200, {}]));
    await sendTo(["a"], (api) => api("/api/set", { method: "POST", body: {} }), (api) => api<boolean>("/api/list"), 1000, 1);
    expect(urls).toEqual(["/api/h/a/list", "/api/h/a/list", "/api/h/a/list", "/api/h/a/set"]);
    seen = -1000;
    const s = await sendTo(["a"], (api) => api("/api/set", { method: "POST", body: {} }), (api) => api<boolean>("/api/list"), 5, 1);
    expect(s.ok).toEqual(["a"]);
  });
});
