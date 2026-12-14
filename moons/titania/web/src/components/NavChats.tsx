// 左側導覽下方的對話清單 (像 Claude 網頁版的「最近」)：最近有活動的在前，捲到底時再多顯示 STEP 段 (無限捲動)。
// 預設不列 Thread (子 Session)，以「Thread」篩選顯示；等你回答的對話標上點。

import { useEffect, useRef, useState } from "react";
import type { ChatList } from "../api/types";
import { chatLabel } from "../lib/labels";
import { navThreadsShown } from "../lib/prefs";
import { href } from "../lib/router";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { Icon } from "./Icon";
import { POLL } from "./OverviewContext";
import { Txt } from "./ui";

/** 一次多顯示的段數 */
export const STEP = 40;

/** 導覽清單要顯示的對話：預設不含 Thread (有主對話的)；封存的不列 */
export function navChats<T extends { parent?: string | null; state: string }>(rows: readonly T[], threads: boolean): T[] {
  return rows.filter((c) => c.state !== "closed" && (threads || (c.parent ?? null) === null));
}

export function NavChats({ current, onPick }: { current: string | null; onPick: () => void }) {
  const list = useApi<ChatList>("/api/chats?status=open", { ...POLL, keep: true });
  const [threads, setThreads] = navThreadsShown.use();
  const rows = navChats(list.data?.chats ?? [], threads === "shown");
  const [count, setCount] = useState(STEP);
  const end = useRef<HTMLLIElement>(null);
  // 捲到清單底部：再多顯示 STEP 段
  useEffect(() => {
    const el = end.current;
    if (!el || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver((es) => {
      if (es.some((e) => e.isIntersecting)) setCount((n) => n + STEP);
    });
    io.observe(el);
    return () => io.disconnect();
  }, [rows.length > count]);
  return (
    <div className="navc" aria-label="對話">
      <div className="navc-h">
        <a className="navc-t" href={href({ page: "chats", id: null })} onClick={onPick} title="全部對話">
          對話
        </a>
        <span className="sp" />
        <button
          type="button"
          className={threads === "shown" ? "navc-f on" : "navc-f"}
          aria-pressed={threads === "shown"}
          title={threads === "shown" ? "隱藏 Thread" : "顯示 Thread"}
          onClick={() => setThreads(threads === "shown" ? "hidden" : "shown")}
        >
          Thread
        </button>
      </div>
      <ul className="navc-rows">
        {list.data && rows.length === 0 && <li className="navc-empty">沒有對話</li>}
        {rows.slice(0, count).map((c) => {
          const on = c.id === current;
          const l = chatLabel(c.state);
          return (
            <li key={c.id}>
              <a href={href({ page: "chats", id: c.id })} className={on ? "navc-row on" : "navc-row"} aria-current={on ? "page" : undefined} title={clean(c.title)} onClick={onPick}>
                {(c.parent ?? null) !== null && <Icon name="branch" size={12} />}
                <span className="navc-row-t">
                  <Txt value={c.title} />
                </span>
                {(c.state === "waiting" || c.state === "running") && <span className={`navc-dot ${l.tone}`} aria-label={l.text} title={l.text} />}
              </a>
            </li>
          );
        })}
        {rows.length > count && <li ref={end} className="navc-more" aria-hidden="true" />}
      </ul>
    </div>
  );
}
