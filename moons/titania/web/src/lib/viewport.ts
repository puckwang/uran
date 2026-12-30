// 視窗：窄螢幕 (手機) 的判斷、手機鍵盤彈出時的可見高度。
// 窄螢幕的寬度與 CSS 的 `@media (max-width: 720px)` 相同。

import { useLayoutEffect, useState, useSyncExternalStore, type RefObject } from "react";
import { setRootVar } from "./rootVars";

export const NARROW_PX = 720;
/** 導覽與追認的側欄之外，內容不到約 390px 時：待追認改為蓋滿 */
export const COVER_PX = 960;

function media(px: number): MediaQueryList | null {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia(`(max-width: ${px}px)`) : null;
}

const watch = (px: number) => ({
  subscribe: (fn: () => void): (() => void) => {
    const m = media(px);
    if (!m) return () => {};
    m.addEventListener("change", fn);
    return () => m.removeEventListener("change", fn);
  },
  matches: () => media(px)?.matches ?? false,
});
/** 主機選單在標題旁展開成並排按鈕，仍放得下一列的寬度 */
export const WIDE_PX = 1100;
const narrowWidth = watch(NARROW_PX);
const coverWidth = watch(COVER_PX);
const belowWide = watch(WIDE_PX - 1);

export const isNarrow = narrowWidth.matches;

/** 窄螢幕 (寬度 ≤ 720px) */
export function useNarrow(): boolean {
  return useSyncExternalStore(narrowWidth.subscribe, narrowWidth.matches, () => false);
}

/** 追認的側欄放在旁邊會擠到內容 (寬度 ≤ 960px)：蓋滿 */
export function useCover(): boolean {
  return useSyncExternalStore(coverWidth.subscribe, coverWidth.matches, () => false);
}

/** 寬螢幕 (寬度 ≥ 1100px) */
export function useWide(): boolean {
  return !useSyncExternalStore(belowWide.subscribe, belowWide.matches, () => false);
}

/** 元素的寬度小於 `min` (側欄佔去寬度時比視窗窄很多)；第一次畫面就是量過的 */
export function useTight(ref: RefObject<HTMLElement | null>, min: number): boolean {
  const [tight, setTight] = useState(false);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () => setTight(el.clientWidth < min);
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [ref, min]);
  return tight;
}

/**
 * 版面高度跟著可見區域 (`--vvh`)：手機鍵盤彈出時 visualViewport 變矮，輸入框留在鍵盤上方。
 * 網頁放大 (macOS 觸控板點兩下、兩指縮放) 也會讓 height 除以 scale，乘回來，版面才不跟著變矮。
 * 不支援 visualViewport 時由 CSS 的 100dvh 代替。回傳停止追蹤。
 */
export function trackVisualViewport(): () => void {
  const vv = typeof window !== "undefined" ? window.visualViewport : undefined;
  if (!vv) return () => {};
  const update = () => setRootVar("--vvh", vv.height * vv.scale);
  update();
  vv.addEventListener("resize", update);
  return () => {
    vv.removeEventListener("resize", update);
    setRootVar("--vvh", null);
  };
}
