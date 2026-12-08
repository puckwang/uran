import { describe, expect, it } from "vitest";
import { popPlace } from "../src/components/Select";
import { placeTip } from "../src/components/TipLayer";

describe("浮動卡片與提示的位置 (固定定位，不撐大捲動範圍)", () => {
  it("下拉：預設在下方，高度依選項數 (上限 280)", () => {
    // 3 個選項：3 × 32 + 10 = 106
    expect(popPlace({ left: 10, top: 100, bottom: 132, width: 200 }, 3, 800, 1000)).toEqual({ x: 10, y: 136, w: 200, max: 106 });
    // 20 個選項：上限 280
    expect(popPlace({ left: 0, top: 100, bottom: 132, width: 200 }, 20, 800, 1000).max).toBe(280);
  });

  it("下拉：下方放不下且上方較寬時往上開；兩邊都窄時高度限制在可用空間", () => {
    // 下方 800 - 732 - 4 - 8 = 56 < 106，上方 700 - 4 - 8 = 688：往上，y = 700 - 4 - 106 = 590
    expect(popPlace({ left: 0, top: 700, bottom: 732, width: 100 }, 3, 800, 1000)).toEqual({ x: 0, y: 590, w: 100, max: 106 });
    // 視窗高 200：下方 200 - 132 - 12 = 56，上方 100 - 12 = 88：往上，高度 88
    expect(popPlace({ left: 0, top: 100, bottom: 132, width: 100 }, 10, 200, 1000)).toEqual({ x: 0, y: 8, w: 100, max: 88 });
    // 下方較寬：留在下方，高度為下方的空間 (200 - 52 - 12 = 136)，至少一列 (42)
    expect(popPlace({ left: 0, top: 20, bottom: 52, width: 100 }, 10, 200, 1000)).toEqual({ x: 0, y: 56, w: 100, max: 136 });
    expect(popPlace({ left: 0, top: 20, bottom: 52, width: 100 }, 10, 60, 1000).max).toBe(42);
  });

  it("下拉：靠右緣的窄按鈕以最小寬度 120 往左移，不超出視窗", () => {
    // 寬 60 的按鈕在 left 900，視窗寬 1000：x = 1000 - 8 - 120 = 872
    expect(popPlace({ left: 900, top: 100, bottom: 132, width: 60 }, 3, 800, 1000).x).toBe(872);
    // 寬的按鈕超出右緣：x = 1000 - 8 - 300 = 692
    expect(popPlace({ left: 800, top: 100, bottom: 132, width: 300 }, 3, 800, 1000).x).toBe(692);
    // 按鈕本身在 EDGE 內 (left 0)：不往右推
    expect(popPlace({ left: 0, top: 100, bottom: 132, width: 60 }, 3, 800, 1000).x).toBe(0);
  });

  it("提示：上方置中；靠右緣、左緣時限制在視窗內；上方放不下時放下方", () => {
    const view = { w: 1000, h: 600 };
    const tip = { w: 200, h: 24 };
    // 置中：(100 + 140) / 2 - 100 = 20；y = 300 - 6 - 24 = 270
    expect(placeTip({ left: 100, right: 140, top: 300, bottom: 320 }, tip, view)).toEqual({ x: 20, y: 270 });
    // 右緣：1000 - 200 - 8 = 792
    expect(placeTip({ left: 980, right: 996, top: 300, bottom: 320 }, tip, view).x).toBe(792);
    // 左緣：8
    expect(placeTip({ left: 0, right: 10, top: 300, bottom: 320 }, tip, view).x).toBe(8);
    // 頂端：放下方 20 + 6 = 26
    expect(placeTip({ left: 100, right: 140, top: 4, bottom: 20 }, tip, view).y).toBe(26);
    // 長條的左半、右半：對齊左緣、右緣
    expect(placeTip({ left: 100, right: 110, top: 300, bottom: 320 }, tip, view, "l").x).toBe(100);
    expect(placeTip({ left: 500, right: 510, top: 300, bottom: 320 }, tip, view, "r").x).toBe(310);
  });
});
