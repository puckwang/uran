// 對話頁的側欄 (docs/web/chats.md「側欄」)：Thread、背景、瀏覽器、檔案、待辦共用一塊，以分頁切換，只列有內容的。

import { useRef, type KeyboardEvent, type ReactNode } from "react";
import { Icon, type IconName } from "./Icon";

export type SideKey = "thread" | "jobs" | "browser" | "file" | "inbox";

export interface SideTab {
  key: SideKey;
  /** 數量；讀不到時為 `?`，不需要時為空 */
  n: string;
  /** 等你處理；瀏覽器是 Agent 打開了，你還沒看 */
  dot: boolean;
}

const LOOK: Record<SideKey, { icon: IconName; label: string }> = {
  thread: { icon: "org", label: "Thread" },
  jobs: { icon: "term", label: "背景" },
  browser: { icon: "globe", label: "瀏覽器" },
  file: { icon: "doc", label: "檔案" },
  inbox: { icon: "bell", label: "待辦" },
};

const nameOf = (t: SideTab): string => [LOOK[t.key].label, t.n].filter(Boolean).join(" ");
const dotText = (t: SideTab): string => (t.key === "browser" ? "有新的畫面" : "等你處理");
/** `Thread 5、背景 2` */
export const sideSummary = (tabs: readonly SideTab[]): string => tabs.map(nameOf).join("、");

/** 標題列右邊的按鈕：打開側欄 */
export function SideToggle({ tabs, onOpen }: { tabs: readonly SideTab[]; onOpen: () => void }) {
  const dots = tabs.filter((t) => t.dot);
  const dot = dots.length > 0;
  const why = dots.some((t) => t.key !== "browser") ? "，有等你處理的" : dot ? "，瀏覽器有新的畫面" : "";
  return (
    <button type="button" className="icon-btn cs-toggle" aria-label={`打開側欄：${sideSummary(tabs)}${why}`} title={sideSummary(tabs)} aria-expanded={false} onClick={onOpen}>
      <span className="cs-toggle-i">
        <Icon name="splitRight" />
        {dot && <span className="co-dot" aria-hidden="true" />}
      </span>
    </button>
  );
}

/** cover：蓋滿對話 (窄螢幕、放大的檔案)；narrow：窄螢幕 (關閉在左邊，寫成回到對話)；hidden：收著，內容還在 (瀏覽器畫面) */
export function ChatSide({ tabs, active, cover, narrow, hidden, onPick, onClose, children }: { tabs: readonly SideTab[]; active: SideKey; cover: boolean; narrow: boolean; hidden: boolean; onPick: (k: SideKey) => void; onClose: () => void; children: ReactNode }) {
  const list = useRef<HTMLDivElement>(null);
  const key = (e: KeyboardEvent) => {
    const i = tabs.findIndex((t) => t.key === active);
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    const next = tabs[(to + tabs.length) % tabs.length]!.key;
    onPick(next);
    list.current?.querySelector<HTMLElement>(`#cs-tab-${next}`)?.focus();
  };
  return (
    <section
      id="ch-side"
      className={cover ? "cs cover" : "cs"}
      aria-label="側欄"
      hidden={hidden}
      onKeyDown={(e) => {
        if (narrow && e.key === "Escape" && !e.defaultPrevented) onClose();
      }}
    >
      <div className="cs-h">
        {narrow && (
          <button type="button" className="icon-btn" aria-label="回到對話" title="回到對話" onClick={onClose}>
            <Icon name="prev" />
          </button>
        )}
        <div ref={list} className={tabs.length > 3 ? "cs-tabs many" : "cs-tabs"} role="tablist" aria-label="側欄" onKeyDown={key}>
          {tabs.map((t) => {
            const on = t.key === active;
            return (
              <button key={t.key} id={`cs-tab-${t.key}`} type="button" role="tab" aria-selected={on} aria-controls="cs-panel" tabIndex={on ? 0 : -1} className={on ? "cs-tab on" : "cs-tab"} aria-label={`${nameOf(t)}${t.dot ? `，${dotText(t)}` : ""}`} title={LOOK[t.key].label} onClick={() => onPick(t.key)}>
                <Icon name={LOOK[t.key].icon} size={14} />
                <span className="cs-tab-t">{LOOK[t.key].label}</span>
                {t.n !== "" && <span className="num">{t.n}</span>}
                {t.dot && !on && <span className="cs-dot" aria-hidden="true" />}
              </button>
            );
          })}
        </div>
        {!narrow && (
          <button type="button" className="icon-btn" aria-label="收起側欄" title="收起側欄" onClick={onClose}>
            <Icon name="splitRight" />
          </button>
        )}
      </div>
      <div id="cs-panel" className="cs-b" role="tabpanel" aria-labelledby={`cs-tab-${active}`}>
        {children}
      </div>
    </section>
  );
}
