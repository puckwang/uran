// 頂列的主機燈號：短暫斷線先閃黃燈，滿 30 秒才算連不上

import { describe, expect, it } from "vitest";
import type { HostView } from "../src/api/types";
import { GRACE_MS, hostRows, lampOf, lampText, lasted, summarize } from "../src/lib/hostStatus";

const NOW = 1_800_000_000_000;
const host = (name: string, x: Partial<HostView> = {}): HostView => ({ name, destination: `user@${name}:22`, state: "connected", since_ms: NOW - 60_000, unsent: 0, ...x });
const cut = (name: string, ms: number, x: Partial<HostView> = {}) => host(name, { state: "failed", since_ms: NOW - ms, ...x });

describe("燈號", () => {
  it("30 秒內是黃燈，滿 30 秒是紅燈；重試中的狀態不重新計算", () => {
    expect(GRACE_MS).toBe(30_000);
    expect(lampOf(host("vm"), NOW)).toBe("on");
    for (const state of ["failed", "connecting"] as const) {
      expect(lampOf(cut("vm", 29_999, { state }), NOW)).toBe("try");
      expect(lampOf(cut("vm", 30_000, { state }), NOW)).toBe("off");
    }
    expect(lampOf(cut("vm", 0, { state: "version" }), NOW)).toBe("off");
    expect(lampText(cut("vm", 0, { state: "version" }), NOW)).toBe("版本不同");
  });

  it("合成一個：紅燈才寫字，一台寫名稱，兩台以上與窄螢幕寫幾台", () => {
    expect(summarize([host("a"), host("b")], NOW, false)).toEqual({ lamp: "on", text: "", label: "a 已連上、b 已連上" });
    expect(summarize([host("a"), cut("b", 5_000)], NOW, false)).toEqual({ lamp: "try", text: "", label: "a 已連上、b 重新連線中" });
    expect(summarize([cut("a", 5_000), cut("b", 60_000)], NOW, false)).toMatchObject({ lamp: "off", text: "b" });
    expect(summarize([cut("a", 60_000), cut("b", 60_000)], NOW, false).text).toBe("2 台");
    expect(summarize([cut("a", 60_000), host("b")], NOW, true).text).toBe("1");
  });

  it("過了多久", () => {
    expect([-5, 59_999, 60_000, 3_599_999, 3_600_000, 86_399_999, 90_000_000].map(lasted)).toEqual(["0 秒", "59 秒", "1 分鐘", "59 分鐘", "1 小時 0 分", "23 小時 59 分", "1 天 1 小時"]);
  });
});

describe("點開後的內容", () => {
  const rows = (h: HostView, seen: number | null = null) => Object.fromEntries(hostRows(h, NOW, seen));
  it("連上的：多久、延遲、設定與缺的 Secret", () => {
    expect(rows(host("vm"))).toEqual({ 已連上: "1 分鐘", 設定: "各自設定" });
    const follow = { done: true, missing: ["A", "B"] } as unknown as HostView["follow"];
    const r = rows(host("vm", { latency_ms: 18, follow, synced_ms: NOW }));
    expect(r).toMatchObject({ 延遲: "18 ms", 還缺: "2 個 Secret 或金鑰" });
    expect(r["設定"]).toMatch(/^已跟上，\d\d:\d\d 確認$/);
    expect(rows(host("vm", { follow: { done: false } as unknown as HostView["follow"] }))["設定"]).toBe("正在套用");
  });
  it("連不上的：斷線多久、幾秒後重試、資料停在幾點、等待送出的訊息", () => {
    const r = rows(cut("vm", 90_000, { retry_ms: NOW + 4_200, unsent: 3 }), NOW - 90_000);
    expect(r).toMatchObject({ 已斷線: "1 分鐘", 下次重試: "5 秒後", 等待送出: "3 則 Agent 之間的訊息" });
    expect(r["資料停在"]).toMatch(/^\d\d:\d\d$/);
    // 沒有收過資料、正在重試、沒有等待送出的
    expect(rows(cut("vm", 90_000))).toEqual({ 已斷線: "1 分鐘", 下次重試: "正在重試" });
  });
});
