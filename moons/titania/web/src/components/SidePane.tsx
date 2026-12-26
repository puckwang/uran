// 對話旁邊的面板 (瀏覽器畫面、專案網站、Artifact)：在對話右邊或上方，可以換邊、拖曳調整高度、關閉。
// 在右邊時的寬度由對話頁的分隔線調整。

import { useEffect, useRef, type ReactNode, type RefObject } from "react";
import { chatBrowserHeight } from "../lib/prefs";
import { useNarrow } from "../lib/viewport";
import { Icon } from "./Icon";
import { Splitter } from "./Splitter";

/** side：在對話的右邊 (否則在上方)；onMove：換到另一邊，沒有時不能換 (窄螢幕、右分割的 Thread) */
export interface PaneProps {
  side?: boolean;
  onMove?: () => void;
  onClose: () => void;
}

/** 剛按了換位置 */
let moved = false;

/** 在上方時最高到哪：視窗的 70% (同 CSS)，也不超過圖片以這個寬度顯示的高度 (再高也不會變大) */
const topRoom = (pane: HTMLElement) => {
  const img = pane.querySelector<HTMLImageElement>(".ch-browser-v img");
  const limit = Math.floor(window.innerHeight * 0.7);
  if (!img?.naturalWidth) return limit;
  const wide = Math.min(img.naturalWidth, pane.clientWidth - 34);
  return Math.min(limit, Math.floor((wide * img.naturalHeight) / img.naturalWidth));
};

/** head：標題列中間的內容；resize：有內容可以調整高度 */
export function SidePane({ label, icon, side = false, onMove, onClose, head, resize, box: outer, children }: PaneProps & { label: string; icon: Parameters<typeof Icon>[0]["name"]; head: ReactNode; resize: boolean; box?: RefObject<HTMLElement | null>; children: ReactNode }) {
  const own = useRef<HTMLElement>(null);
  const box = outer ?? own;
  const narrow = useNarrow();
  // 換位置時整塊重新掛載：焦點留在換位置的按鈕
  useEffect(() => {
    if (moved) box.current?.querySelector<HTMLElement>(".ch-browser-mv")?.focus();
    moved = false;
  }, [box]);
  // 中英文之間的空格
  const named = /^[A-Za-z]/.test(label) ? ` ${label} ` : label;
  const move = side ? "移到對話上方" : "移到對話右邊";
  return (
    <section ref={box} id={side ? "ch-side" : undefined} className={side ? "ch-browser ch-main ch-side" : "ch-browser"} aria-label={label}>
      <div className="ch-browser-h">
        {/* 放在左邊：換到上方後，原本的位置會變成對話的「停止」，連點兩下才不會按到 */}
        {onMove ? (
          <button type="button" className="icon-btn sm ch-browser-mv" aria-label={move} title={move} onClick={() => ((moved = true), onMove())}>
            <Icon name={side ? "splitTop" : "splitRight"} size={14} />
          </button>
        ) : (
          <Icon name={icon} size={14} />
        )}
        {head}
        <button type="button" className="icon-btn sm" aria-label={`關閉${named}`.trim()} title="關閉" onClick={onClose}>
          <Icon name="x" size={14} />
        </button>
      </div>
      {children}
      {!side && !narrow && resize && <Splitter store={chatBrowserHeight} name="--ch-browser-h" axis="y" grow={1} room={topRoom} label={`${named}的高度`.trim()} />}
    </section>
  );
}
