// 瀏覽器畫面 (docs/web/chats.md)：Agent 正在用的 Chromium，只能看。打開時才讀，關閉或切到別的分頁就停。
// 內容是 Agent 提供的：只收 JPEG，只放進 <img>。

import { useEffect, useRef, useState } from "react";
import { api, ApiError } from "../api/client";
import type { BrowserView } from "../api/types";
import { frameUrl, LATEST, pageLabel, POLL_IDLE_MS, POLL_MS, tabOptions } from "../lib/browserView";
import { query } from "../lib/format";
import { chatBrowserHeight } from "../lib/prefs";
import { clean } from "../lib/text";
import { useNarrow } from "../lib/viewport";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { Splitter } from "./Splitter";
import { Dialog, InlineError } from "./ui";

/** 剛按了換位置 */
let moved = false;
/** 最後一張畫面：換位置會重新掛載，瀏覽器已關閉時 core 不會再送 */
let last: { chat: string; image: string } | null = null;

/** 在上方時最高到哪：視窗的 70% (同 CSS)，也不超過圖片以這個寬度顯示的高度 (再高也不會變大) */
const topRoom = (pane: HTMLElement) => {
  const img = pane.querySelector<HTMLImageElement>(".ch-browser-v img");
  const limit = Math.floor(window.innerHeight * 0.7);
  if (!img?.naturalWidth) return limit;
  const wide = Math.min(img.naturalWidth, pane.clientWidth - 34);
  return Math.min(limit, Math.floor((wide * img.naturalHeight) / img.naturalWidth));
};

/** side：在對話的右邊 (否則在上方)；onMove：換到另一邊，沒有時不能換 (窄螢幕、右分割的 Thread) */
export function BrowserPane({ chat, side = false, onMove, onClose }: { chat: string; side?: boolean; onMove?: () => void; onClose: () => void }) {
  const [view, setView] = useState<BrowserView | null>(null);
  /** 最後一張畫面：瀏覽器關閉後還看得到 */
  const [image, setImage] = useState<string | null>(() => (last?.chat === chat ? last.image : null));
  const [error, setError] = useState<string | null>(null);
  const [zoom, setZoom] = useState(false);
  /** 剛選、還沒送到的分頁 */
  const [choice, setChoice] = useState<string | null>(null);
  const want = useRef<string | null>(null);
  const now = useRef(() => {});

  useEffect(() => {
    let timer = 0;
    let stop = false;
    let after = 1;
    const read = async () => {
      timer = 0;
      let wait = POLL_IDLE_MS;
      if (!document.hidden) {
        try {
          const tab = want.current;
          const v = await api<BrowserView>(`/api/chats/browser${query({ id: chat, after, tab: tab ?? "" })}`, { poll: true });
          if (stop) return;
          if (tab !== null && tab === want.current) want.current = null;
          // 送到後要等下一次讀取才看得到換過去
          else if (want.current === null) setChoice(null);
          setError(null);
          setView(v);
          const url = frameUrl(v.data);
          if (url !== null) {
            setImage(url);
            last = { chat, image: url };
            after = v.seq;
          }
          if (v.open) wait = POLL_MS;
        } catch (e) {
          if (stop) return;
          setError(e instanceof ApiError ? e.message : "畫面讀取失敗");
        }
      }
      timer = window.setTimeout(() => void read(), wait);
    };
    now.current = () => {
      // 正在讀時由下一次送出 (150 ms 內)
      if (timer === 0) return;
      window.clearTimeout(timer);
      void read();
    };
    void read();
    return () => {
      stop = true;
      window.clearTimeout(timer);
    };
  }, [chat]);

  // 換位置時整塊重新掛載：焦點留在換位置的按鈕
  const box = useRef<HTMLElement>(null);
  const narrow = useNarrow();
  useEffect(() => {
    if (moved) box.current?.querySelector<HTMLElement>(".ch-browser-mv")?.focus();
    moved = false;
  }, []);
  const move = side ? "移到對話上方" : "移到對話右邊";
  const live = view?.open ?? false;
  const tab = view?.tabs.find((t) => t.id === view.shown) ?? null;
  const label = live && tab ? pageLabel(tab) : null;
  const options = live && view ? tabOptions(view) : [];
  return (
    <section ref={box} id={side ? "ch-side" : undefined} className={side ? "ch-browser ch-main ch-side" : "ch-browser"} aria-label="瀏覽器畫面">
      <div className="ch-browser-h">
        {/* 放在左邊：換到上方後，原本的位置會變成對話的「停止」，連點兩下才不會按到 */}
        {onMove ? (
          <button type="button" className="icon-btn sm ch-browser-mv" aria-label={move} title={move} onClick={() => ((moved = true), onMove())}>
            <Icon name={side ? "splitTop" : "splitRight"} size={14} />
          </button>
        ) : (
          <Icon name="globe" size={14} />
        )}
        {options.length > 0 && view !== null ? (
          <Select
            label="要看的分頁"
            className="ch-browser-tabs"
            value={choice ?? (view.picked ? view.shown : LATEST)}
            options={options}
            onChange={(v) => {
              want.current = v;
              setChoice(v);
              now.current();
            }}
          />
        ) : (
          <span className="ch-browser-url" title={label === null ? undefined : clean(tab?.title ?? "")}>
            {label ?? (image === null ? "Agent 目前沒有開瀏覽器，開了就會顯示" : "瀏覽器已關閉，這是最後的畫面")}
          </span>
        )}
        <button type="button" className="icon-btn sm" aria-label="關閉瀏覽器畫面" title="關閉" onClick={() => ((last = null), onClose())}>
          <Icon name="x" size={14} />
        </button>
      </div>
      <InlineError error={error} />
      {image !== null && (
        <button type="button" className={live ? "ch-browser-v" : "ch-browser-v off"} aria-label="放大瀏覽器畫面" onClick={() => setZoom(true)}>
          <img src={image} alt="" />
        </button>
      )}
      {!side && !narrow && image !== null && <Splitter store={chatBrowserHeight} name="--ch-browser-h" axis="y" grow={1} room={topRoom} label="瀏覽器畫面的高度" />}
      <Dialog open={zoom && image !== null} title={label ?? "瀏覽器畫面"} full onClose={() => setZoom(false)}>
        <div className="ch-img-full">{image !== null && zoom && <img src={image} alt="Agent 正在操作的頁面" />}</div>
      </Dialog>
    </section>
  );
}
