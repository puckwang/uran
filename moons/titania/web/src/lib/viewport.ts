// 視窗：窄螢幕 (手機) 的判斷、手機鍵盤彈出時的可見高度。
// 窄螢幕的寬度與 CSS 的 `@media (max-width: 720px)` 相同。

import { useLayoutEffect, useState, useSyncExternalStore, type RefObject } from "react";
import { setRootVar } from "./rootVars";

export const NARROW_PX = 720;
const QUERY = `(max-width: ${NARROW_PX}px)`;

function media(): MediaQueryList | null {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia(QUERY) : null;
}

function subscribe(fn: () => void): () => void {
  const m = media();
  if (!m) return () => {};
  m.addEventListener("change", fn);
  return () => m.removeEventListener("change", fn);
}

const isNarrow = () => media()?.matches ?? false;

/** 窄螢幕 (寬度 ≤ 720px) */
export function useNarrow(): boolean {
  return useSyncExternalStore(subscribe, isNarrow, () => false);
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
 * 不支援 visualViewport 時由 CSS 的 100dvh 代替。回傳停止追蹤。
 */
export function trackVisualViewport(): () => void {
  const vv = typeof window !== "undefined" ? window.visualViewport : undefined;
  if (!vv) return () => {};
  const update = () => setRootVar("--vvh", vv.height);
  update();
  vv.addEventListener("resize", update);
  return () => {
    vv.removeEventListener("resize", update);
    setRootVar("--vvh", null);
  };
}
