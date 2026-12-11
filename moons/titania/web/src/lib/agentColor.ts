// Agent 的顏色：同一個名稱永遠同一色 (清單、對話標題、回覆、輸入框都用它來區分 Agent)。
// 顏色只是輔助：名稱一律另外以文字顯示 (色盲、螢幕閱讀器)。

/** 色票數量 (styles/pages.css 的 .av-0 … .av-7) */
export const AGENT_TONES = 8;

/** 名稱 → 色票 (FNV-1a 32-bit，UTF-8 位元組) */
export function agentTone(name: string): number {
  let h = 0x811c9dc5;
  for (const b of new TextEncoder().encode(name)) {
    h ^= b;
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  return h % AGENT_TONES;
}

/** 頭像的字：第一個字元 (英文轉大寫)；空字串為 ? */
export function agentInitial(name: string): string {
  const first = Array.from(name.trim())[0];
  return first === undefined ? "?" : first.toUpperCase();
}
