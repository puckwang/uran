// `data-tip` 的提示：整個畫面共用一個 popover (top layer，固定定位)。
// 以前是各元素的 ::after (絕對定位)：在可捲動的容器 (widget、表格、對話框) 內會撐大捲動範圍而出現卷軸，
// 靠邊時也會超出視窗。位置寫在 :root 的 CSS 變數 (lib/rootVars，不產生 style 屬性)，並限制在視窗內。

import { useEffect, useRef } from "react";
import { setRootVar } from "../lib/rootVars";

/** 與視窗邊緣、元素之間的距離 */
const GAP = 6;
const EDGE = 8;

/** 提示的位置：預設在元素上方置中 (`align` 為 l、r 時對齊左、右緣)；上方放不下時放下方；左右限制在視窗內 */
export function placeTip(host: { left: number; right: number; top: number; bottom: number }, tip: { w: number; h: number }, view: { w: number; h: number }, align: "c" | "l" | "r" = "c"): { x: number; y: number } {
  const want = align === "l" ? host.left : align === "r" ? host.right - tip.w : (host.left + host.right) / 2 - tip.w / 2;
  const x = Math.max(EDGE, Math.min(want, view.w - tip.w - EDGE));
  const above = host.top - GAP - tip.h;
  const y = above >= EDGE ? above : Math.min(host.bottom + GAP, Math.max(EDGE, view.h - tip.h - EDGE));
  return { x, y };
}

function hostOf(t: EventTarget | null): Element | null {
  return t instanceof Element ? t.closest("[data-tip]") : null;
}

export function TipLayer() {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof el.showPopover !== "function") return;
    let host: Element | null = null;
    const isOpen = () => el.matches(":popover-open");
    const hide = () => {
      host = null;
      if (isOpen()) el.hidePopover();
    };
    const show = (h: Element) => {
      const text = h.getAttribute("data-tip") ?? "";
      if (text === "") return hide();
      host = h;
      el.textContent = text;
      el.className = h.classList.contains("tipb") ? "tip-layer wide" : h.classList.contains("tipl") ? "tip-layer lines" : "tip-layer";
      // 已開啟時重新開啟：移到 top layer 最上層 (開啟的對話框之上)
      if (isOpen()) el.hidePopover();
      el.showPopover();
      const r = h.getBoundingClientRect();
      const inBar = h.parentElement?.classList.contains("ov-bartips") === true;
      const align = inBar && h.classList.contains("l") ? "l" : inBar && h.classList.contains("r") ? "r" : "c";
      const p = placeTip(r, { w: el.offsetWidth, h: el.offsetHeight }, { w: document.documentElement.clientWidth, h: document.documentElement.clientHeight }, align);
      setRootVar("--tip-x", p.x);
      setRootVar("--tip-y", p.y);
    };
    const over = (e: Event) => {
      const h = hostOf(e.target);
      if (h === host) return;
      if (h) show(h);
      else hide();
    };
    const focusIn = (e: Event) => {
      const h = hostOf(e.target);
      // 只有鍵盤 focus 顯示 (同 :focus-visible)
      if (h && e.target instanceof Element && e.target.matches(":focus-visible")) show(h);
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !host) return;
      // 只收提示：不讓同一個 Esc 關閉所在的對話框、側邊面板
      e.preventDefault();
      hide();
    };
    document.addEventListener("pointerover", over);
    document.addEventListener("focusin", focusIn);
    document.addEventListener("focusout", hide);
    document.addEventListener("keydown", key);
    // 捲動或改變大小時位置已不對：收起
    window.addEventListener("scroll", hide, true);
    window.addEventListener("resize", hide);
    return () => {
      document.removeEventListener("pointerover", over);
      document.removeEventListener("focusin", focusIn);
      document.removeEventListener("focusout", hide);
      document.removeEventListener("keydown", key);
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("resize", hide);
      hide();
    };
  }, []);
  return <div ref={ref} popover="manual" className="tip-layer" aria-hidden="true" />;
}
