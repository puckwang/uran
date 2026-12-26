import proto from "../../proto/src/agents.rs?raw";
import { describe, expect, it } from "vitest";
import { AGENT_COLORS, AGENT_EMOJI, AGENT_EMOJI_LABEL, AGENT_ICONS, agentInitial, agentTone, AGENT_TONES, lookTone } from "../src/lib/agentColor";
import { composerRows, sendsOnEnter } from "../src/components/Composer";

describe("Agent 的顏色", () => {
  it("FNV-1a 32-bit (UTF-8) 除以色票數的餘數；值以 Python 獨立計算", () => {
    // fnv1a32("a") = 0xe40c292c = 3826002220 (公開的測試向量)，3826002220 % 8 = 4
    expect(agentTone("a")).toBe(4);
    expect(agentTone("main")).toBe(3935363592 % AGENT_TONES);
    expect(agentTone("main")).toBe(0);
    expect(agentTone("reviewer")).toBe(2);
    expect(agentTone("日誌")).toBe(1);
    // 空字串為 offset basis 2166136261，% 8 = 5
    expect(agentTone("")).toBe(5);
  });

  it("同一個名稱永遠同一色，結果在色票範圍內", () => {
    for (const n of ["main", "x", "rev-1", "a-very-long-agent-name-32-chars"]) {
      expect(agentTone(n)).toBe(agentTone(n));
      expect(agentTone(n)).toBeGreaterThanOrEqual(0);
      expect(agentTone(n)).toBeLessThan(AGENT_TONES);
    }
  });

  it("頭像的字：第一個字元 (英文大寫)，空白為 ?", () => {
    expect(agentInitial("main")).toBe("M");
    expect(agentInitial("日誌")).toBe("日");
    expect(agentInitial("😀bot")).toBe("😀");
    expect(agentInitial("  ")).toBe("?");
  });
});

describe("頭像的設定", () => {
  it("圖示與顏色的名稱和 proto 相同 (順序也相同)", () => {
    const list = (name: string) => [...new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`).exec(proto)![1]!.matchAll(/"([a-z]+)"/g)].map((m) => m[1]);
    expect(AGENT_ICONS).toEqual(list("AGENT_ICONS"));
    expect(AGENT_COLORS).toEqual(list("AGENT_COLORS"));
    expect([AGENT_ICONS.length, AGENT_COLORS.length]).toEqual([56, 16]);
    // 表情符號：同樣的清單，每個都有不重複的名稱 (選項靠名稱分辨)
    const emoji = [.../pub const AGENT_EMOJI: &\[&str\] = &\[([^\]]*)\]/.exec(proto)![1]!.matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    expect(AGENT_EMOJI).toEqual(emoji);
    expect(new Set(Object.values(AGENT_EMOJI_LABEL)).size).toBe(64);
  });

  it("選的顏色優先；沒選或不認得時由名稱決定", () => {
    expect(lookTone("main", "blue")).toBe(0);
    expect(lookTone("main", "gray")).toBe(15);
    expect(lookTone("reviewer", null)).toBe(2);
    expect(lookTone("reviewer", "Blue")).toBe(2);
  });
});

describe("輸入框", () => {
  const ev = (key: string, shiftKey = false, isComposing = false, keyCode?: number) => ({ key, shiftKey, nativeEvent: { isComposing } as KeyboardEvent, keyCode });

  it("Enter 送出；Shift+Enter、輸入法組字中 (isComposing、keyCode 229) 不送出", () => {
    expect(sendsOnEnter(ev("Enter"))).toBe(true);
    expect(sendsOnEnter(ev("Enter", true))).toBe(false);
    expect(sendsOnEnter(ev("Enter", false, true))).toBe(false);
    expect(sendsOnEnter(ev("Enter", false, false, 229))).toBe(false);
    expect(sendsOnEnter(ev("a"))).toBe(false);
  });

  it("行數隨內容增加，1 到 10 行", () => {
    expect(composerRows("")).toBe(1);
    expect(composerRows("a\nb\nc")).toBe(3);
    expect(composerRows("\n".repeat(30))).toBe(10);
  });
});
