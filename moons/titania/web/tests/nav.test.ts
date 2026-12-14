import { describe, expect, it } from "vitest";
import type { QuotaView } from "../src/api/types";
import { navChats } from "../src/components/NavChats";
import { quotaText } from "../src/components/Shell";

describe("左側導覽的對話清單", () => {
  const rows = [
    { id: "a", parent: null, state: "idle" },
    { id: "b", parent: "a", state: "waiting" },
    { id: "c", state: "running" },
    { id: "d", parent: null, state: "closed" },
  ];
  it("預設不列 Thread 與封存的對話；篩選打開時列出 Thread", () => {
    expect(navChats(rows, false).map((c) => c.id)).toEqual(["a", "c"]);
    expect(navChats(rows, true).map((c) => c.id)).toEqual(["a", "b", "c"]);
  });
});

describe("頂列的配額用量", () => {
  const now = 1_000_000;
  const q = (five: number | null, week: number | null, resets = now + 600): QuotaView => ({
    agent: "main",
    updated: now,
    five_hour: five === null ? null : { used: five, resets_at: resets },
    seven_day: week === null ? null : { used: week, resets_at: resets + 86400 },
  });
  it("沒有回報或都已重置時不顯示", () => {
    expect(quotaText(null, now)).toBeNull();
    expect(quotaText(q(null, null), now)).toBeNull();
    expect(quotaText(q(50, null, now - 1), now)).toBeNull();
  });
  it("5 小時與 7 天；色調依較高的一個 (75% 注意、90% 警告)", () => {
    expect(quotaText(q(12, 40), now)).toMatchObject({ text: "5h 12% · 7d 40%", tone: "ok" });
    expect(quotaText(q(74, null), now)).toMatchObject({ text: "5h 74%", tone: "ok" });
    expect(quotaText(q(75, 10), now)?.tone).toBe("warn");
    expect(quotaText(q(10, 90), now)?.tone).toBe("bad");
    expect(quotaText(q(12, null), now)?.tip).toContain("5 小時：已用 12%，10 分後重置");
  });
});
