import { describe, expect, it } from "vitest";
import { bladeDefault, bladeMax, clampBlade, parseBladeWidth } from "../src/lib/bladeWidth";

describe("右側面板的寬度", () => {
  it("存的值：420..=8000 的整數 px，其他用預設", () => {
    expect(parseBladeWidth("640")).toBe(640);
    expect(parseBladeWidth("420")).toBe(420);
    expect(parseBladeWidth("8000")).toBe(8000);
    for (const raw of [null, "", "419", "8001", "640.5", "-640", " 640", "640px", "1e3", "0640x", "NaN", "99999"]) expect(parseBladeWidth(raw), String(raw)).toBeNull();
  });
  it("最大值：min(75%, 總寬 - 360)，不小於 420", () => {
    // 1232 (1440 視窗 - 208 導覽)：75% = 924、1232 - 360 = 872 → 872
    expect(bladeMax(1232)).toBe(872);
    // 2000：75% = 1500、2000 - 360 = 1640 → 1500
    expect(bladeMax(2000)).toBe(1500);
    // 700：75% = 525、340 → 不小於 420
    expect(bladeMax(700)).toBe(420);
  });
  it("限制與預設 55%", () => {
    expect(clampBlade(100, 1232)).toBe(420);
    expect(clampBlade(5000, 1232)).toBe(872);
    expect(clampBlade(600.4, 1232)).toBe(600);
    // 1232 × 0.55 = 677.6 → 678
    expect(bladeDefault(1232)).toBe(678);
    // 2000 × 0.55 = 1100
    expect(bladeDefault(2000)).toBe(1100);
  });
});
