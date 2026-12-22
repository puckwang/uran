import { describe, expect, it } from "vitest";
import { clean, REPLACEMENT as R } from "../src/lib/text";

describe("clean", () => {
  it("一般文字不變，換行保留", () => {
    expect(clean("修正登入流程")).toBe("修正登入流程");
    expect(clean("第一行\n第二行")).toBe("第一行\n第二行");
    expect(clean("<img src=x onerror=alert(1)>")).toBe("<img src=x onerror=alert(1)>");
  });

  it("控制字元 (Cc，換行除外) 換成 �", () => {
    expect(clean("a\u0000b")).toBe(`a${R}b`);
    expect(clean("a\tb\rc")).toBe(`a${R}b${R}c`);
    expect(clean("\u001b[31mred")).toBe(`${R}[31mred`);
    expect(clean("x\u007fy\u0085z\u009f")).toBe(`x${R}y${R}z${R}`);
  });

  it("bidi 控制字元換成 �", () => {
    const bidi = ["\u202a", "\u202b", "\u202c", "\u202d", "\u202e", "\u2066", "\u2067", "\u2068", "\u2069", "\u200e", "\u200f", "\u061c"];
    for (const c of bidi) expect(clean(`a${c}b`)).toBe(`a${R}b`);
    expect(clean("invoice\u202egpj.exe")).toBe(`invoice${R}gpj.exe`);
  });

  it("零寬字元換成 �", () => {
    for (const c of ["\u200b", "\u200c", "\u200d", "\u2060", "\ufeff"]) expect(clean(`a${c}b`)).toBe(`a${R}b`);
  });

  it("其他看不見的字元 (含 tag 字元) 換成 �，emoji 的 variation selector 保留", () => {
    expect(clean("a\u00ADb\u2028c\u2029d")).toBe("a�b�c�d");
    expect(clean("ok\u{E0001}\u{E0068}")).toBe("ok��");
    expect(clean("\u3164\u115F")).toBe("��");
    expect(clean("\u2764\uFE0F")).toBe("\u2764\uFE0F");
  });

  it("邊界外的字元不受影響", () => {
    // U+00A0 (NBSP)、U+2029、U+2065、U+206A、U+202F 不在清單內
    expect(clean("a b⁥c⁪d e")).toBe("a b⁥c⁪d e");
    expect(clean("😀é")).toBe("😀é");
  });

  it("非字串與 null", () => {
    expect(clean(null)).toBe("");
    expect(clean(undefined)).toBe("");
    expect(clean(42)).toBe("42");
  });
});
