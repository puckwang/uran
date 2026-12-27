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
      el.className = h.matches(".tipb, .set-info-btn") ? "tip-layer wide" : h.classList.contains("tipl") ? "tip-layer lines" : "tip-layer";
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
    const point = (t: EventTarget | null) => {
      const h = hostOf(t);
      if (h === host) return;
      if (h) show(h);
      else hide();
    };
    // 滑鼠沒動、版面在它下面移動 (例如開啟對話框) 時，瀏覽器也會送 pointerover：不收焦點所在的提示，等滑鼠真的移動才處理
    let last: { x: number; y: number } | null = null;
    let pending = false;
    const over = (e: PointerEvent) => {
      const still = last !== null && last.x === e.clientX && last.y === e.clientY;
      last = { x: e.clientX, y: e.clientY };
      pending = still && host !== null && host === document.activeElement;
      if (!pending) point(e.target);
    };
    const move = (e: PointerEvent) => {
      const still = last !== null && last.x === e.clientX && last.y === e.clientY;
      last = { x: e.clientX, y: e.clientY };
      if (!pending || still) return;
      pending = false;
      point(e.target);
    };
    const focusIn = (e: Event) => {
      const h = hostOf(e.target);
      // 只有鍵盤 focus 顯示 (同 :focus-visible)；ⓘ 只有說明一個用途，focus 就顯示
      if (h && e.target instanceof Element && e.target.matches(":focus-visible, .set-info-btn")) show(h);
    };
    // ⓘ 按一下也顯示：觸控時焦點離開原本的欄位 (focusout) 會把剛顯示的收起
    const click = (e: Event) => {
      const h = hostOf(e.target);
      if (h?.matches(".set-info-btn")) show(h);
    };
    // 捲動後位置已不對：焦點或滑鼠還在上面的跟著移動 (移到焦點時瀏覽器會先捲動)，其他與捲出視窗的收起
    const moved = () => {
      if (!host) return;
      const r = host.getBoundingClientRect();
      if ((host === document.activeElement || host.matches(":hover")) && r.bottom > 0 && r.top < document.documentElement.clientHeight) show(host);
      else hide();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !host) return;
      // 只收提示：不讓同一個 Esc 關閉所在的對話框、側邊面板
      e.preventDefault();
      hide();
    };
    document.addEventListener("pointerover", over);
    document.addEventListener("pointermove", move, { passive: true });
    document.addEventListener("focusin", focusIn);
    document.addEventListener("focusout", hide);
    document.addEventListener("click", click);
    document.addEventListener("keydown", key);
    window.addEventListener("scroll", moved, true);
    window.addEventListener("resize", hide);
    return () => {
      document.removeEventListener("pointerover", over);
      document.removeEventListener("pointermove", move);
      document.removeEventListener("focusin", focusIn);
      document.removeEventListener("focusout", hide);
      document.removeEventListener("click", click);
      document.removeEventListener("keydown", key);
      window.removeEventListener("scroll", moved, true);
      window.removeEventListener("resize", hide);
      hide();
    };
  }, []);
  return <div ref={ref} popover="manual" className="tip-layer" aria-hidden="true" />;
}
