// 下拉 (select-only combobox，WAI-ARIA APG) 的鍵盤行為：純函式，元件只依結果更新狀態。

export interface SelectKeyState {
  open: boolean;
  /** 展開時反白的選項 */
  active: number;
  /** 目前的值所在位置 (-1：不在選項中) */
  selected: number;
  count: number;
}

export type SelectKeyResult =
  /** 不處理 (交給瀏覽器) */
  | { kind: "none" }
  | { kind: "open"; active: number }
  | { kind: "move"; active: number }
  | { kind: "pick"; index: number; prevent: boolean }
  | { kind: "close" };

const clamp = (i: number, n: number) => Math.min(Math.max(i, 0), n - 1);

/** 找下一個以 `ch` 開頭的選項 (從目前位置之後循環)；找不到時 -1 */
export function typeAhead(labels: readonly string[], from: number, ch: string): number {
  const c = ch.toLocaleLowerCase();
  for (let k = 1; k <= labels.length; k++) {
    const i = (from + k) % labels.length;
    if (labels[i]!.toLocaleLowerCase().startsWith(c)) return i;
  }
  return -1;
}

export function selectKey(s: SelectKeyState, key: string, labels: readonly string[] = []): SelectKeyResult {
  if (s.count === 0) return { kind: "none" };
  const start = s.selected >= 0 ? s.selected : 0;
  if (!s.open) {
    switch (key) {
      case "ArrowDown":
      case "ArrowUp":
      case "Enter":
      case " ":
        return { kind: "open", active: start };
      case "Home":
        return { kind: "open", active: 0 };
      case "End":
        return { kind: "open", active: s.count - 1 };
      default: {
        if (key.length !== 1 || key === " ") return { kind: "none" };
        const i = typeAhead(labels, start, key);
        return i < 0 ? { kind: "none" } : { kind: "open", active: i };
      }
    }
  }
  switch (key) {
    case "ArrowDown":
      return { kind: "move", active: clamp(s.active + 1, s.count) };
    case "ArrowUp":
      return { kind: "move", active: clamp(s.active - 1, s.count) };
    case "Home":
      return { kind: "move", active: 0 };
    case "End":
      return { kind: "move", active: s.count - 1 };
    case "PageDown":
      return { kind: "move", active: clamp(s.active + 10, s.count) };
    case "PageUp":
      return { kind: "move", active: clamp(s.active - 10, s.count) };
    case "Enter":
    case " ":
      return { kind: "pick", index: clamp(s.active, s.count), prevent: true };
    // APG：Tab 選取反白的選項並關閉，焦點照常移動
    case "Tab":
      return { kind: "pick", index: clamp(s.active, s.count), prevent: false };
    case "Escape":
      return { kind: "close" };
    default: {
      if (key.length !== 1) return { kind: "none" };
      const i = typeAhead(labels, s.active, key);
      return i < 0 ? { kind: "none" } : { kind: "move", active: i };
    }
  }
}
