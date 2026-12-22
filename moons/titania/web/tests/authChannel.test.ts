import { afterEach, expect, it, vi } from "vitest";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

it("登入的訊息先到、localStorage 後同步：token 寫入的 storage 事件再通知一次", async () => {
  const on = new Map<string, (e: unknown) => void>();
  const target = { addEventListener: (k: string, f: (e: unknown) => void) => void on.set(k, f), removeEventListener: (k: string) => void on.delete(k) };
  vi.stubGlobal("window", target);
  vi.stubGlobal(
    "BroadcastChannel",
    class {
      addEventListener = target.addEventListener;
      removeEventListener = target.removeEventListener;
      postMessage() {}
    },
  );
  const { onOtherAuth } = await import("../src/lib/authChannel");
  const news: string[] = [];
  const off = onOtherAuth((n) => news.push(n));
  on.get("message")!({ data: "login" });
  on.get("storage")!({ key: "uran.csrf", newValue: "a".repeat(64) });
  expect(news).toEqual(["login", "login"]);
  // token 清掉、其他 key 不算；未知的訊息不理
  on.get("storage")!({ key: "uran.csrf", newValue: null });
  on.get("storage")!({ key: "uran.theme", newValue: "dark" });
  on.get("message")!({ data: "other" });
  expect(news).toHaveLength(2);
  off();
  expect(on.size).toBe(0);
});
