import { describe, expect, it } from "vitest";
import { formatRemaining, formatTime, query } from "../src/lib/format";

describe("format", () => {
  it("formatRemaining 的精確值", () => {
    const now = Date.parse("2026-12-01T00:00:00Z");
    expect(formatRemaining("2026-12-01T23:30:00Z", now)).toBe("23 小時");
    expect(formatRemaining("2026-12-01T00:15:00Z", now)).toBe("15 分鐘");
    expect(formatRemaining("2026-12-01T00:00:20Z", now)).toBe("1 分鐘");
    expect(formatRemaining("2026-12-03T00:00:00Z", now)).toBe("2 天");
    expect(formatRemaining("2026-11-30T23:59:59Z", now)).toBe("已到期");
  });

  it("formatTime：非 ISO 的值清洗後原樣顯示", () => {
    expect(formatTime(null)).toBe("—");
    expect(formatTime("yesterday\u202e")).toBe("yesterday�");
    expect(formatTime("2026-12-01T14:20:05Z")).toMatch(/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/);
  });

  it("query 只用 encodeURIComponent", () => {
    expect(query({ source: "host", days: 7, q: "a&b=c ä", page: 1 })).toBe("?source=host&days=7&q=a%26b%3Dc%20%C3%A4&page=1");
  });
});
