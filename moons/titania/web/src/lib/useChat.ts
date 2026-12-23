// 一段對話的事件：開啟時從頭讀 (每次最多 200 筆、約 768 KiB，more 時接著讀)，之後訂閱 `after=<起點>` 的即時更新 (3 秒)。
// 起點只在落後最後一筆 REBASE 個以上時才前進 (lib/chat 的 streamBase)：不會每來一批就重新連線串流。
// 推送與 GET 以 seq 合併 (lib/chat 的 mergeEvents)，重複或較舊的不重複顯示。
// 最近開過的幾段對話留在記憶體 (lib/chat 的 ChatCache)：再開時先顯示，只讀之後的事件，不必每次從頭讀與顯示載入中。

import { clearImages } from "./chatImages";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, ApiError } from "../api/client";
import type { ChatEvent, ChatEventsPage, ChatView } from "../api/types";
import { CACHED_CHARS, CACHED_CHATS, CACHED_EVENTS, ChatCache, lastSeq, mergeEvents, streamBase, textLength } from "./chat";
import { query } from "./format";
import { subscribe } from "./stream";

/** 一次開啟最多接著讀幾頁 (200 筆 × 400 = 80000 筆；對話上限 64 MiB，超過時下一次推送再讀) */
const MAX_PAGES = 400;

export interface ChatEvents {
  chat: ChatView | null;
  events: ChatEvent[];
  error: string | null;
  /** 第一次讀取中 */
  loading: boolean;
  /** 立即讀取新的事件 (操作之後) */
  refresh: () => void;
}

/** 最近開過的對話 (登出時清除：clearChatCache) */
const cache = new ChatCache<ChatView, ChatEvent>(CACHED_CHATS, CACHED_EVENTS, (events) => textLength(events) <= CACHED_CHARS);

/** 登出、session 失效時清除記憶體裡的對話 (草稿另見 chatDrafts) */
export function clearChatCache(): void {
  cache.clear();
  clearImages();
}

const path = (id: string, after: number) => `/api/chats/events${query({ id, after })}`;

export function useChatEvents(id: string): ChatEvents {
  const [chat, setChat] = useState<ChatView | null>(null);
  const [events, setEvents] = useState<ChatEvent[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  // 即時更新的起點 (null：還沒讀完第一次)
  const [base, setBase] = useState<number | null>(null);
  // 目前的事件 (非同步讀取時用最新的值)
  const ref = useRef<ChatEvent[]>([]);
  // 這次開啟的讀取狀態：同時只讀一次 (讀取中又被要求時讀完再讀一次)；換對話或卸載後 (live 為 false) 的結果丟掉
  const run = useRef<{ busy: boolean; again: boolean; live: boolean } | null>(null);

  // 目前的對話資訊 (寫入快取用)
  const chatRef = useRef<ChatView | null>(null);

  const apply = useCallback(
    (page: ChatEventsPage) => {
      const merged = mergeEvents(ref.current, page.events);
      if (merged.length !== ref.current.length) {
        ref.current = merged;
        setEvents(merged);
      }
      // 較舊的推送 (updated_ms 比畫面上的早) 不蓋過
      const c = chatRef.current;
      if (c === null || page.chat.updated_ms >= c.updated_ms) {
        chatRef.current = page.chat;
        setChat(page.chat);
      }
      cache.put(id, { chat: chatRef.current ?? page.chat, events: ref.current });
    },
    [id],
  );

  const fetchNew = useCallback(
    async (poll: boolean) => {
      const r = run.current;
      if (!r) return;
      if (r.busy) {
        r.again = true;
        return;
      }
      r.busy = true;
      // 讀到但還沒顯示的事件：全部讀完才一次顯示 (邊讀邊顯示的話，畫面會從最舊的一路捲到最新)
      let held: ChatEvent[] = [];
      let info: ChatView | null = null;
      const flush = () => {
        if (info) apply({ chat: info, events: held, more: false });
        held = [];
        info = null;
      };
      try {
        do {
          r.again = false;
          for (let i = 0; i < MAX_PAGES; i++) {
            const page = await api<ChatEventsPage>(path(id, Math.max(lastSeq(held), lastSeq(ref.current))), { poll });
            if (!r.live) return;
            held.push(...page.events);
            info = page.chat;
            setError(null);
            if (!page.more || page.events.length === 0) break;
          }
          flush();
        } while (r.again && r.live);
      } catch (e) {
        if (!r.live) return;
        flush();
        setError(e instanceof ApiError ? e.message : "請求失敗");
      } finally {
        r.busy = false;
        if (r.live) setLoading(false);
      }
    },
    [id, apply],
  );

  // 開啟：最近開過的先顯示，讀之後的事件；沒有時從頭讀
  useEffect(() => {
    const r = { busy: false, again: false, live: true };
    run.current = r;
    const kept = cache.get(id);
    ref.current = kept?.events ?? [];
    chatRef.current = kept?.chat ?? null;
    setEvents(ref.current);
    setChat(chatRef.current);
    setError(null);
    setLoading(kept === undefined);
    setBase(null);
    void fetchNew(false);
    return () => {
      r.live = false;
    };
  }, [id, fetchNew]);

  // 即時更新：起點之後的事件；還有更多時接著讀
  const last = lastSeq(events);
  useEffect(() => {
    if (!loading) setBase((b) => streamBase(b, last));
  }, [last, loading]);
  useEffect(() => {
    if (loading || base === null) return;
    return subscribe(path(id, base), (e) => {
      if (e.status >= 200 && e.status < 300 && typeof e.body === "object" && e.body !== null) {
        const page = e.body as ChatEventsPage;
        apply(page);
        setError(null);
        if (page.more) void fetchNew(true);
        return;
      }
      const msg = typeof e.body === "object" && e.body !== null && typeof (e.body as { error?: unknown }).error === "string" ? (e.body as { error: string }).error : "請求失敗";
      setError(msg);
    });
  }, [id, base, loading, apply, fetchNew]);

  const refresh = useCallback(() => void fetchNew(false), [fetchNew]);
  return useMemo(() => ({ chat, events, error, loading, refresh }), [chat, events, error, loading, refresh]);
}
