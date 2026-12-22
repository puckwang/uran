// 就地處理的清單 (核准頁、總覽的核准)：一筆處理完就從清單消失。
// 下一筆補到同一個位置時，按鈕暫停一下 (連按兩下不會處理還沒看過的那一筆)；焦點所在的項目消失時移到下一筆，不掉回頁首。

import { useEffect, useLayoutEffect, useRef, useState, type FocusEvent } from "react";

/** 位移後按鈕暫停的時間 */
export const SHIFT_MS = 500;

/** 已經在畫面上的位置換成別的項目 (接在最後的、從最後拿掉的不算) */
export function shifted(before: readonly string[], now: readonly string[]): boolean {
  return now.some((k, i) => i < before.length && before[i] !== k);
}

/** 項目消失後焦點要去的位置：還在時為它自己，否則為補上來的下一筆 (沒有下一筆時為最後一筆)；清單空了為 -1 */
export function nextRow(before: readonly string[], gone: string, now: readonly string[]): number {
  const same = now.indexOf(gone);
  return same >= 0 ? same : Math.min(Math.max(before.indexOf(gone), 0), now.length - 1);
}

/**
 * `keys`：項目 (同 `data-row`) 的順序；`slots`：每個位置按下去處理的對象 (預設同 keys)。
 * 容器放 `box` 與 `tabIndex={-1}`，項目放 `data-row`，其中要接焦點的元素放 `data-row-focus`。
 */
export function useRowGuard(keys: readonly string[], slots: readonly string[] = keys) {
  const sig = slots.join("\n");
  const [last, setLast] = useState({ sig, slots, since: 0 });
  if (last.sig !== sig) setLast({ sig, slots, since: shifted(last.slots, slots) ? last.since + 1 : last.since });
  const [released, setReleased] = useState(0);
  const { since } = last;
  useEffect(() => {
    const id = window.setTimeout(() => setReleased(since), SHIFT_MS);
    return () => window.clearTimeout(id);
  }, [since]);

  const focus = useRef<{ el: Element; key: string; box: HTMLElement } | null>(null);
  const before = useRef(keys);
  useLayoutEffect(() => {
    const prev = before.current;
    before.current = keys;
    const f = focus.current;
    if (!f || f.el.isConnected) return;
    focus.current = null;
    if ((document.activeElement !== null && document.activeElement !== document.body) || !f.box.isConnected) return;
    const rows = [...f.box.querySelectorAll<HTMLElement>("[data-row]")];
    const to = rows[nextRow(prev, f.key, rows.map((r) => r.dataset.row ?? ""))];
    (to?.querySelector<HTMLElement>("[data-row-focus]") ?? f.box).focus();
  });
  const box = {
    onFocus: (e: FocusEvent<HTMLElement>) => {
      const key = e.target.closest<HTMLElement>("[data-row]")?.dataset.row;
      focus.current = key === undefined ? null : { el: e.target, key, box: e.currentTarget };
    },
    // 焦點自己離開；元素消失時沒有這個事件
    onBlur: () => {
      focus.current = null;
    },
  };
  return { paused: released !== since, box };
}
