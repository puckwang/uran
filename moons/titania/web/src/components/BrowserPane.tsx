// 瀏覽器畫面 (docs/web/chats.md)：Agent 正在用的 Chromium。打開時才讀，關閉或切到別的分頁就停；接手時才能操作。
// 專案網站 (docs/web/artifacts.md) 用同一個畫面：瀏覽器由 uran 啟動，多了改網址、重新載入與手機寬度。
// 內容是 Agent 提供的：只收 JPEG，只放進 <img>。

import { useHostApi } from "../lib/hosts";
import { useEffect, useRef, useState } from "react";
import { ApiError } from "../api/client";
import type { BrowserView, ElementList } from "../api/types";
import { addressOf, frameUrl, LATEST, pageLabel, pageUrl, parseSite, POLL_IDLE_MS, POLL_MS, siteOf, tabOptions } from "../lib/browserView";
import { useSending } from "../lib/attachments";
import { query } from "../lib/format";
import { chatBrowserHeight } from "../lib/prefs";
import { clean } from "../lib/text";
import { useNarrow } from "../lib/viewport";
import { errorText } from "../lib/coreText";
import { useBusy } from "../lib/useApi";
import { Address, LiveTag } from "./BrowserLive";
import { BrowserControl } from "./BrowserControl";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { Splitter } from "./Splitter";
import { Btn, Confirm, CopyButton, Dialog, InlineError } from "./ui";
import type { Shot } from "./useAnnotate";

/** 剛按了換位置 */
let moved = false;
/** 最後一張畫面：換位置會重新掛載，瀏覽器已關閉時 core 不會再送 */
let last: { key: string; image: string } | null = null;

/** 在上方時最高到哪：視窗的 70% (同 CSS)，也不超過圖片以這個寬度顯示的高度 (再高也不會變大) */
const topRoom = (pane: HTMLElement) => {
  const img = pane.querySelector<HTMLImageElement>(".ch-browser-v img");
  const limit = Math.floor(window.innerHeight * 0.7);
  if (!img?.naturalWidth) return limit;
  const wide = Math.min(img.naturalWidth, pane.clientWidth - 34);
  return Math.min(limit, Math.floor((wide * img.naturalHeight) / img.naturalWidth));
};

/** onMark：標註這張畫面；不能標註時沒有 (對話已封存) */
/** site：專案網站一開始的 `<port>[/路徑]`，沒有時是 Agent 的瀏覽器 */
/** hidden：側欄收著或在看別的分頁，不讀畫面 (接手中的照讀，停下來就會自動交還) */
/** side：在對話的側欄 (否則在上方)；onMove：換到另一邊，沒有時不能換 (窄螢幕、右分割的 Thread) */
export function BrowserPane({ chat, side = false, hidden = false, site, onMark, onMove, onClose }: { chat: string; side?: boolean; hidden?: boolean; site?: string; onMark?: (shot: Shot) => void; onMove?: () => void; onClose?: () => void }) {
  const api = useHostApi();
  const isSite = site !== undefined;
  const key = `${chat} ${site ?? ""}`;
  const name = isSite ? "專案網站" : "瀏覽器畫面";
  const [view, setView] = useState<BrowserView | null>(null);
  /** 最後一張畫面：瀏覽器關閉後還看得到 */
  const [image, setImage] = useState<string | null>(() => (last?.key === key ? last.image : null));
  const [error, setError] = useState<string | null>(null);
  const [zoom, setZoom] = useState(false);
  /** 剛選、還沒送到的分頁 */
  const [choice, setChoice] = useState<string | null>(null);
  const want = useRef<string | null>(null);
  const now = useRef(() => {});
  const [asking, setAsking] = useState(false);
  const { busy, run } = useBusy();
  const [failed, setFailed] = useState<string | null>(null);
  const held = view?.held ?? false;
  const holding = useRef(held);
  holding.current = held;
  const away = useRef(hidden);
  away.current = hidden;
  const hold = (on: boolean) =>
    run(async () => {
      setFailed(null);
      try {
        await api("/api/chats/browser/hold", { method: "POST", body: { id: chat, hold: on, ...(isSite ? { site: true } : {}) } });
        now.current();
      } catch (e) {
        setFailed(e instanceof ApiError ? e.message : "請求失敗");
      }
    });

  useEffect(() => {
    let timer = 0;
    let stop = false;
    let after = 1;
    const read = async () => {
      timer = 0;
      let wait = POLL_IDLE_MS;
      // 接手時去別的分頁拿驗證碼也繼續讀：停下來就會自動交還
      if (!(document.hidden || away.current) || holding.current) {
        try {
          const tab = want.current;
          const v = await api<BrowserView>(`/api/chats/browser${query({ id: chat, after, tab: tab ?? "", site: site ?? "" })}`, { poll: true });
          if (stop) return;
          if (tab !== null && tab === want.current) want.current = null;
          // 送到後要等下一次讀取才看得到換過去
          else if (want.current === null) setChoice(null);
          setError(null);
          setView(v);
          const url = frameUrl(v.data);
          if (url !== null) {
            setImage(url);
            last = { key, image: url };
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
  }, [chat, site]);

  useEffect(() => {
    if (!hidden) now.current();
  }, [hidden]);

  // 換位置時整塊重新掛載：焦點留在換位置的按鈕
  const box = useRef<HTMLElement>(null);
  const narrow = useNarrow();
  useEffect(() => {
    if (moved) box.current?.querySelector<HTMLElement>(".ch-browser-mv")?.focus();
    moved = false;
  }, []);
  const move = side ? "移到對話上方" : "移到側欄";
  /** 換網址或寬度，都沒有時重新載入 */
  const visit = async (body: { site?: string; phone?: boolean }) => {
    setFailed(null);
    try {
      await api("/api/chats/browser/go", { method: "POST", body: { id: chat, ...body } });
      now.current();
    } catch (e) {
      setFailed(e instanceof ApiError ? e.message : "請求失敗");
    }
  };
  const [marking, setMarking] = useState(false);
  const mark = async (image: string, page: string | null) => {
    setMarking(true);
    let elements: ElementList | null = null;
    // 讀不到元素時照樣可以標註
    if (live && view !== null) {
      try {
        const list = await api<ElementList>("/api/chats/browser/elements", { method: "POST", body: { id: chat, ...(isSite ? { site: true } : {}) } });
        // 等的時候頁面可能變了：還在同一頁就改用新的畫面，換頁了就不用元素
        const v = await api<BrowserView>(`/api/chats/browser${query({ id: chat, after: view.seq, tab: "", site: site ?? "" })}`, { poll: true });
        if (v.open && v.shown === view.shown && v.tabs.find((t) => t.id === v.shown)?.url === tab?.url) {
          elements = list;
          image = frameUrl(v.data) ?? image;
        }
      } catch {
        elements = null;
      }
    }
    setMarking(false);
    onMark?.({ image, page, elements, name: isSite ? "site.png" : "browser.png" });
  };
  const live = view?.open ?? false;
  // 手機寬度的畫面是直的
  const phone = view !== null && view.height > view.width;
  const sending = useSending(chat);
  const tab = view?.tabs.find((t) => t.id === view.shown) ?? null;
  const label = live && tab ? pageLabel(tab) : null;
  const options = live && view ? tabOptions(view) : [];
  const empty = isSite ? (view?.problem === "chromium" ? "Agent 的環境沒有 Chromium，要先安裝" : image === null ? "正在開啟網站" : "連線中斷，正在重新開啟") : image === null ? "Agent 目前沒有開瀏覽器，開了就會顯示" : "瀏覽器已關閉，這是最後的畫面";
  // 隨所在的畫面關掉時交還：沒有地方按「交還」
  useEffect(
    () => () => {
      if (isSite && holding.current) void api("/api/chats/browser/hold", { method: "POST", body: { id: chat, hold: false, site: true } }).catch(() => {});
    },
    [chat, isSite],
  );
  return (
    <section ref={box} hidden={hidden} className={side ? "ch-browser cs-browser" : "ch-browser"} aria-label={name}>
      <div className="ch-browser-h">
        {onMove ? (
          <button type="button" className="icon-btn sm ch-browser-mv" aria-label={move} title={move} onClick={() => ((moved = true), onMove())}>
            <Icon name={side ? "splitTop" : "splitRight"} size={14} />
          </button>
        ) : (
          <Icon name="globe" size={14} />
        )}
        {live ? <LiveTag /> : <span className="ch-browser-none">{empty}</span>}
        <span className="sp" />
        {isSite && live && (
          <div className="seg sm" role="group" aria-label="寬度">
            {[false, true].map((p) => (
              <button key={String(p)} type="button" className={phone === p ? "on" : ""} aria-pressed={phone === p} onClick={() => void visit({ phone: p })}>
                {p ? "手機" : "桌面"}
              </button>
            ))}
          </div>
        )}
        {image !== null && onMark && (
          <Btn className="sm" title="在這張畫面上圈出位置，給 Agent 看" busy={marking} disabled={sending || marking} onClick={() => void mark(image, live && tab ? pageUrl(tab) : null)}>
            標註
          </Btn>
        )}
        {live && (
          <Btn
            className="sm ch-browser-hold"
            primary={held}
            busy={busy}
            disabled={!held && !view?.holdable}
            title={!held && !view?.holdable ? "不能接手：找不到操作這個瀏覽器的程式" : undefined}
            onClick={() => (held ? void hold(false) : setAsking(true))}
          >
            {isSite ? (held ? "停止操作" : "操作") : held ? "交還" : "接手"}
          </Btn>
        )}
        {onClose && (
          <button type="button" className="icon-btn sm" aria-label="關閉瀏覽器畫面" title="關閉" onClick={() => (held && void hold(false), (last = null), onClose())}>
            <Icon name="x" size={14} />
          </button>
        )}
      </div>
      {live && view !== null && tab !== null && (
        <div className="lv-bar">
          {isSite ? (
            <>
              <button type="button" className="icon-btn sm" aria-label="重新載入" title="重新載入" onClick={() => void visit({})}>
                <Icon name="refresh" size={14} />
              </button>
              <SiteAddress url={tab.url} onGo={(to) => void visit({ site: to })} />
            </>
          ) : (
            <span className="lv-box">
              <Icon name="globe" size={14} />
              <Address tab={tab} />
              {addressOf(tab.url) !== null && <CopyButton text={clean(tab.url)} label="網址" />}
            </span>
          )}
          {options.length > 0 && (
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
          )}
        </div>
      )}
      <InlineError error={error ?? (failed && (errorText(failed) ?? failed))} />
      {held && (
        <p className="ch-browser-held" role="status">
          {isSite ? "你在操作這個網站" : "你在操作，Agent 的瀏覽器暫停中"}
        </p>
      )}
      {image !== null && held && view !== null && <BrowserControl chat={chat} site={isSite} tab={view.shown} image={image} onError={setFailed} onLeave={() => box.current?.querySelector<HTMLElement>(".ch-browser-hold")?.focus()} />}
      {image !== null && !held && (
        <button type="button" className={live ? "ch-browser-v" : "ch-browser-v off"} aria-label={`放大${name}`} onClick={() => setZoom(true)}>
          <img src={image} alt="" />
        </button>
      )}
      {!side && !isSite && !narrow && image !== null && <Splitter store={chatBrowserHeight} name="--ch-browser-h" axis="y" grow={1} room={topRoom} label="瀏覽器畫面的高度" />}
      <Confirm
        title={isSite ? "操作專案網站" : "接手瀏覽器"}
        message={asking ? (isSite ? "網站在 Agent 的容器裡執行，Agent 讀得到你輸入的內容 (包括密碼)。只用測試帳號。" : "交還後，Agent 讀得到你輸入的內容 (包括密碼)，也能用你的登入狀態操作。只用測試帳號。") : null}
        notes={isSite ? ["頁面和網址由 Agent 的容器提供，可能是假的登入頁。"] : ["Agent 的瀏覽器會暫停，等你按「交還」。", "頁面和網址由 Agent 的容器提供，可能是假的登入頁。"]}
        danger
        confirmLabel={isSite ? "操作" : "接手"}
        onCancel={() => setAsking(false)}
        onConfirm={() => (setAsking(false), void hold(true))}
      />
      <Dialog open={zoom && image !== null} title={label ?? name} full onClose={() => setZoom(false)}>
        <div className="ch-img-full">{image !== null && zoom && <img src={image} alt={isSite ? "網站的頁面" : "Agent 正在操作的頁面"} />}</div>
      </Dialog>
    </section>
  );
}

/** 網址：主機固定是容器的 localhost，只改 port 與路徑。離開 localhost 時 (網站自己轉址) 顯示完整網址 */
function SiteAddress({ url, onGo }: { url: string; onGo: (site: string) => void }) {
  const at = siteOf(url);
  /** 正在改的文字；沒在改時為 null */
  const [text, setText] = useState<string | null>(null);
  const bad = text !== null && parseSite(text) === null;
  return (
    <form
      className="ch-browser-addr"
      onSubmit={(e) => {
        e.preventDefault();
        const to = parseSite(text ?? "");
        if (to === null) return;
        setText(null);
        e.currentTarget.querySelector("input")?.blur();
        if (to !== at) onGo(to);
      }}
    >
      {(text !== null || at !== null) && <span className="dim">localhost:</span>}
      <input aria-label="網站的 port 與路徑" title={bad ? "要像 5173/orders" : clean(url)} aria-invalid={bad || undefined} spellCheck={false} autoCapitalize="none" value={text ?? at ?? clean(url)} onFocus={(e) => (setText(at ?? ""), e.currentTarget.select())} onBlur={() => setText(null)} onChange={(e) => setText(e.currentTarget.value)} />
    </form>
  );
}
