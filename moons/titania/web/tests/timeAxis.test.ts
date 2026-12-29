import { describe, expect, it } from "vitest";
import { momentText, nearest, spanText, tickBox, timeTicks } from "../src/lib/timeAxis";

const at = (d: number, h: number, m = 0, s = 0) => new Date(2026, 11, d, h, m, s).getTime();
const NOW = at(29, 18, 50);
const labels = (from: number, to: number, px: number) => timeTicks(from, to, px, NOW).map((t) => t.label);

describe("timeTicks", () => {
  it("落在整點，今天的不寫日期", () => {
    expect(labels(at(29, 13, 52), at(29, 18, 52), 900)).toEqual(["14:00", "14:30", "15:00", "15:30", "16:00", "16:30", "17:00", "17:30", "18:00", "18:30"]);
    expect(labels(at(29, 13, 52), at(29, 18, 52), 300)).toEqual(["14:00", "15:00", "16:00", "17:00", "18:00"]);
  });
  it("不是今天的第一個與換日的加上日期", () => {
    expect(labels(at(28, 19), at(29, 19), 400)).toEqual(["12/29", "06:00", "12:00", "18:00"]);
    expect(labels(at(28, 9, 10), at(28, 12), 400)).toEqual(["12/28 09:30", "10:00", "10:30", "11:00", "11:30", "12:00"]);
  });
  it("一天以上只寫日期", () => {
    expect(labels(at(22, 19), at(29, 19), 600)).toEqual(["12/23", "12/24", "12/25", "12/26", "12/27", "12/28", "12/29"]);
    expect(labels(at(22, 19), at(29, 19), 300)).toEqual(["12/24", "12/26", "12/28"]);
  });
  it("短的範圍寫到秒；只有一個時刻時標起點", () => {
    expect(labels(at(29, 13, 0, 2), at(29, 13, 0, 32), 200)).toEqual(["13:00:15", "13:00:30"]);
    expect(labels(at(29, 13, 0, 2), at(29, 13, 0, 2), 200)).toEqual(["13:00:02"]);
  });
  it("文字不互相蓋到：昨天開始的 24 小時，每種寬度", () => {
    for (let px = 200; px <= 1400; px += 20)
      for (let m = 0; m < 1440; m += 25) {
        const [from, to] = [at(28, 0, m), at(29, 0, m)];
        const boxes = timeTicks(from, to, px, NOW).filter((t) => t.label !== "").map((t) => tickBox(((t.ms - from) / (to - from)) * px, t.label, 0, px));
        expect(boxes.length).toBeGreaterThan(1);
        for (let i = 1; i < boxes.length; i++) expect(boxes[i]!.left).toBeGreaterThan(boxes[i - 1]!.right);
      }
    // 換日的日期優先
    expect(labels(at(28, 19, 40), at(29, 19, 40), 700)).toEqual(["12/28 20:00", "", "12/29", "02:00", "04:00", "06:00", "08:00", "10:00", "12:00", "14:00", "16:00", "18:00"]);
  });
  it("任何期間與寬度都不擠在一起、不超出範圍", () => {
    for (const span of [1000, 60_000, 3_600_000, 5 * 3_600_000, 86_400_000, 7 * 86_400_000, 90 * 86_400_000])
      for (const px of [240, 700, 1400]) {
        const from = at(3, 7, 13, 9);
        const t = timeTicks(from, from + span, px, NOW);
        expect(t.length).toBeGreaterThan(0);
        for (const x of t) expect(x.ms >= from && x.ms <= from + span).toBe(true);
        for (let i = 1; i < t.length; i++) expect(((t[i]!.ms - t[i - 1]!.ms) / span) * px).toBeGreaterThanOrEqual(50);
      }
  });
});

describe("提示的標題與選取", () => {
  it("一段時間與一個時刻都帶日期", () => {
    expect(spanText(at(29, 13), at(29, 13, 30))).toBe("12/29 13:00–13:30");
    expect(spanText(at(28, 23), at(29, 1))).toBe("12/28 23:00–12/29 01:00");
    expect(spanText(at(28, 8), at(29, 8))).toBe("12/28 08:00 – 12/29 08:00");
    expect(momentText(at(29, 13, 4, 5))).toBe("12/29 13:04:05");
  });
  it("選最近的一個", () => {
    expect(nearest([], 5)).toBeNull();
    expect(nearest([10], 500)).toBe(0);
    expect([-5, 14, 16, 29, 99].map((x) => nearest([10, 20, 30], x))).toEqual([0, 0, 1, 2, 2]);
  });
});
