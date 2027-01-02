import { describe, expect, it } from "vitest";
import type { CleanupView } from "../src/api/types";
import { errorText } from "../src/lib/coreText";
import { freedText, nextText } from "../src/pages/Cleanup";

const NOW = new Date(2027, 0, 1, 12, 0).getTime();
const v = (x: Partial<CleanupView>): CleanupView => ({ item: "tmp", usable: true, running: false, last_ms: null, freed: null, left: null, next_ms: null, waiting: null, problem: null, ...x });

describe("定期清理", () => {
  it("下次", () => {
    expect(nextText(v({}), NOW)).toBe("不自動清");
    expect(nextText(v({ running: true }), NOW)).toBe("清理中");
    expect(nextText(v({ next_ms: NOW }), NOW)).toBe("一分鐘內");
    expect(nextText(v({ next_ms: new Date(2027, 0, 8, 9, 5).getTime() }), NOW)).toBe("01/08 09:05");
  });
  it("釋放：沒清過、引擎沒有回報、還不用清", () => {
    expect(freedText(v({ freed: 5 }))).toBe("—");
    expect(freedText(v({ last_ms: 1 }))).toBe("—");
    expect(freedText(v({ last_ms: 1, freed: 0 }))).toBe("0 B");
    expect(freedText(v({ last_ms: 1, freed: 0, left: 2 ** 30 }))).toBe("1.0 GiB，還不用清");
  });
  it("沒清的原因", () => {
    expect(errorText("2 session(s) are running and may be using the cache; try again when they finish")).toBe("有 2 個 session 可能正在用，結束後才能清");
  });
});
