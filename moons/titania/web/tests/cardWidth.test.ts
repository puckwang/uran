import { describe, expect, it } from "vitest";
import { CARD_DEFAULT, parseCardMin } from "../src/lib/cardWidth";

describe("parseCardMin", () => {
  it("200..=600 且為 20 的倍數才接受，其他用預設值", () => {
    expect(parseCardMin("200")).toBe(200);
    expect(parseCardMin("320")).toBe(320);
    expect(parseCardMin("600")).toBe(600);
    for (const raw of [null, "", "180", "620", "310", "0300", "300.0", " 300", "3e2", "1000", "-300", "abc"]) {
      expect(parseCardMin(raw)).toBe(CARD_DEFAULT);
    }
  });
});
