// 對話中的「瀏覽器 Live」(docs/web/chats.md「瀏覽器畫面」)：Agent 操作瀏覽器時的小畫面，用完後收成一行

import { createContext, useContext, useEffect, useRef, useState } from "react";
import type { BrowserTab, BrowserView } from "../api/types";
import { addressOf, frameUrl, pageLabel, POLL_IDLE_MS, type BrowserRun } from "../lib/browserView";
import { query } from "../lib/format";
import { formatDuration } from "../lib/usage";
import { useHostApi } from "../lib/hosts";
import { Icon } from "./Icon";

/** 卡片很小：不必和側欄一樣快 */
const POLL_MS = 400;

/** 打開側欄 (或上方) 的瀏覽器畫面；正看得到時 `on` 為 true。不能看時 (關掉了) 為 null */
export const BrowserOpener = createContext<{ on: boolean; open: () => void } | null>(null);

export function LiveTag() {
  return (
    <span className="lv-tag">
      <i aria-hidden="true" />
      瀏覽器 Live
    </span>
  );
}

/** 網址 (不含參數)；主機加粗，假的網站較容易看出來 */
export function Address({ tab }: { tab: Pick<BrowserTab, "url" | "title"> }) {
  const a = addressOf(tab.url);
  const text = a === null ? pageLabel(tab) : a.scheme + a.host + a.path;
  return (
    <span className="lv-url" title={text}>
      {a === null ? (
        text
      ) : (
        <>
          <span className="dim">{a.scheme}</span>
          <strong>{a.host}</strong>
          <span className="dim">{a.path}</span>
        </>
      )}
    </span>
  );
}

/** 看得到時才讀畫面 */
function LivePeek({ chat, open }: { chat: string; open: () => void }) {
  const api = useHostApi();
  const box = useRef<HTMLElement>(null);
  const [view, setView] = useState<BrowserView | null>(null);
  const [image, setImage] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let timer = 0;
    let stop = false;
    let seen = false;
    let after = 1;
    const read = async () => {
      timer = 0;
      let wait = POLL_IDLE_MS;
      if (!document.hidden) {
        try {
          const v = await api<BrowserView>(`/api/chats/browser${query({ id: chat, after, tab: "", site: "" })}`, { poll: true });
          if (stop) return;
          setFailed(false);
          setView(v);
          const url = frameUrl(v.data);
          if (url !== null) {
            setImage(url);
            after = v.seq;
          }
          if (v.open) wait = POLL_MS;
        } catch {
          if (stop) return;
          setFailed(true);
        }
      }
      if (seen) timer = window.setTimeout(() => void read(), wait);
    };
    const io = new IntersectionObserver(([e]) => {
      const was = seen;
      seen = e?.isIntersecting ?? false;
      if (seen && !was && timer === 0) timer = window.setTimeout(() => void read(), 0);
      if (!seen) {
        window.clearTimeout(timer);
        timer = 0;
      }
    });
    io.observe(box.current!);
    return () => {
      stop = true;
      io.disconnect();
      window.clearTimeout(timer);
    };
  }, [chat]);
  const tab = (view?.open && view.tabs.find((t) => t.id === view.shown)) || null;
  return (
    <section ref={box} className="lv-card" aria-label="瀏覽器 Live">
      <button type="button" className="lv-open" aria-label="放大看瀏覽器畫面" title="放大看" onClick={open}>
        <span className="lv-h">
          <LiveTag />
          <span className="sp" />
          <Icon name="expand" size={14} />
        </span>
        {tab === null ? <span className="lv-url dim">{failed ? "畫面讀取失敗，重試中" : "等 Agent 打開網頁"}</span> : <Address tab={tab} />}
        <span className="lv-img">{image !== null && <img src={image} alt="" />}</span>
      </button>
    </section>
  );
}

export function BrowserLive({ chat, run, live }: { chat: string; run: BrowserRun; live: boolean }) {
  const opener = useContext(BrowserOpener);
  // 側欄開著時不重複顯示同一個畫面
  if (live && opener !== null && !opener.on) return <LivePeek chat={chat} open={opener.open} />;
  if (live || run.pages.length === 0) return null;
  return (
    <details className="lv-done">
      <summary>
        <Icon name="next" size={12} />
        <Icon name="globe" size={14} />
        瀏覽器
        <span className="dim">
          看了 {run.pages.length} 頁 · {formatDuration((run.endedMs - run.startedMs) / 1000)}
        </span>
      </summary>
      <ol>
        {run.pages.map((p, i) => (
          <li key={i}>{p}</li>
        ))}
      </ol>
    </details>
  );
}
