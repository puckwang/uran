import { describe, expect, it } from "vitest";
import { DEFAULT_REFRESH_S, parseRefreshSeconds } from "../src/lib/prefs";

describe("自動重新整理的間隔", () => {
  it("0 (關閉) 或 5..=300 的整數秒；其他用預設 10 秒", () => {
    expect(DEFAULT_REFRESH_S).toBe(10);
    expect(parseRefreshSeconds("0")).toBe(0);
    for (const [raw, v] of [["5", 5], ["30", 30], ["300", 300]] as const) expect(parseRefreshSeconds(raw)).toBe(v);
    for (const raw of [null, "", "4", "301", "00", "05", "10.5", "-10", " 10", "10s", "1e2", "off", "999"]) expect(parseRefreshSeconds(raw), String(raw)).toBe(10);
  });
});
