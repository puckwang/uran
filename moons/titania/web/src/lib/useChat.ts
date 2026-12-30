// 一段對話的事件：開啟時從最新的往前讀 (每頁最多 200 筆、約 768 KiB)，更早的要看時才讀 (loadOlder)；之後訂閱 `after=<起點>` 的即時更新 (3 秒)。
// 起點只在落後最後一筆 REBASE 個以上時才前進 (lib/chat 的 streamBase)：不會每來一批就重新連線串流。
// 推送與 GET 以 seq 合併 (lib/chat 的 mergeEvents)，重複或較舊的不重複顯示。
// 最近開過的幾段對話留在記憶體 (lib/chat 的 ChatCache)：再開時先顯示，只讀之後的事件，不必每次重讀與顯示載入中。

import { hostKey, hostPath, useHost, useHostApi, type HostApi } from "./hosts";
import { clearImages } from "./chatImages";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApiError } from "../api/client";
import type { ChatEvent, ChatEventsPage, ChatView } from "../api/types";
import { keepNewest, LIVE_CHARS, LIVE_EVENTS, CACHED_CHARS, CACHED_CHATS, CACHED_EVENTS, ChatCache, lastSeq, missesAfter, mergeEvents, prependEvents, streamBase, textLength } from "./chat";
import { query } from "./format";
import { onResume, subscribe } from "./stream";

/** 往前讀到幾筆，最多幾頁 (tool 輸出多時一頁約 768 KiB 就滿，只有幾筆) */
interface Amount {
  events: number;
  pages: number;
}
/** 開啟時：對話再長，開啟的時間也差不多 (約 15 MiB 以內)。再開記住的對話時落後超過這麼多，也改為從最新的讀 */
const OPEN: Amount = { events: 2000, pages: 20 };
/** 按一次「讀取更早的內容」 */
const OLDER: Amount = { events: 200, pages: 10 };
/** `before` 的最大值：從最新的開始往前 */
const LATEST = Number.MAX_SAFE_INTEGER;
/** 讀取失敗 (連不上、5xx、忙碌) 時多久再讀一次：沒有新事件的對話不會再有推送 */
const RETRY_MS = 3000;

export interface ChatEvents {
  chat: ChatView | null;
  events: ChatEvent[];
  error: string | null;
  /** 第一次讀取中 */
  loading: boolean;
  /** 開啟後讀到最新的了 (最近開過的先顯示記住的，之後的還沒讀) */
  synced: boolean;
  /** 前面還有沒讀的較舊事件 */
  older: boolean;
  /** 手上的換成另一段時增加 (從最新的重讀、放掉最舊的)：以位置記的捲動狀態不再有效 */
  replaced: number;
  /** 往前讀一段；有加入時回 true，加入前呼叫 before (記下捲動位置) */
  loadOlder: (before: () => void) => Promise<boolean>;
  /** 一直開著的對話累積太多時放掉最舊的 (要看時再讀)；只在停在最新的內容時呼叫，不移走正在看的 */
  release: () => void;
  /** 立即讀取新的事件 (操作之後)；讀完時回是否成功 (已換到別的對話也算) */
  refresh: () => Promise<boolean>;
}

/** 最近開過的對話 (登出時清除：clearChatCache) */
const cache = new ChatCache<ChatView, ChatEvent>(CACHED_CHATS, CACHED_EVENTS, (events) => textLength(events) <= CACHED_CHARS);

/** 登出、session 失效時清除記憶體裡的對話 (草稿另見 chatDrafts) */
export function clearChatCache(): void {
  cache.clear();
  clearImages();
}

const path = (id: string, after: number) => `/api/chats/events${query({ id, after, before: "" })}`;
const pathBefore = (id: string, before: number) => `/api/chats/events${query({ id, after: 0, before })}`;

/** 稍後再讀可能就好的失敗：連不上、5xx、daemon 忙碌；其他 4xx (登出、對話已刪除) 不再試 */
/** 等一頁的上限：連線停住時放棄再讀，不會一直卡在這次讀取 */
const READ_MS = 60_000;

const transient = (e: unknown): boolean => !(e instanceof ApiError) || e.status === 0 || e.status >= 500 || e.message === "the core daemon is busy; try again";

const message = (e: unknown): string => (e instanceof ApiError ? e.message : "請求失敗");

/** 由 `before` 往前讀 (不含)，讀到的一定接著 `before`。中途失敗時回傳已讀到的與原因；chat 為 null 是一頁都沒讀到 */
async function readBack(api: HostApi, id: string, before: number, want: Amount, r: { live: boolean }, poll: boolean): Promise<{ chat: ChatView | null; events: ChatEvent[]; more: boolean; failed: unknown }> {
  let events: ChatEvent[] = [];
  let chat: ChatView | null = null;
  let more = false;
  try {
    for (let i = 0; i < want.pages && events.length < want.events; i++) {
      const page = await api<ChatEventsPage>(pathBefore(id, events[0]?.seq ?? before), { poll, signal: AbortSignal.timeout(READ_MS) });
      if (!r.live) break;
      events = prependEvents(events, page.events);
      chat ??= page.chat;
      more = page.more && page.events.length > 0;
      if (!more) break;
    }
  } catch (failed) {
    return { chat, events, more, failed: failed ?? new Error() };
  }
  return { chat, events, more, failed: null };
}

export function useChatEvents(id: string): ChatEvents {
  const api = useHostApi();
  const host = useHost();
  // 其他主機為這台的主對話留的一段，編號和這台的相同
  const key = hostKey(host, id);
  const [chat, setChat] = useState<ChatView | null>(null);
  const [events, setEvents] = useState<ChatEvent[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [synced, setSynced] = useState(false);
  const [older, setOlder] = useState(false);
  const [replaced, setReplaced] = useState(0);
  // 讀取失敗，稍後再讀
  const [retry, setRetry] = useState(false);
  // 即時更新的起點 (null：還沒讀完第一次)
  const [base, setBase] = useState<number | null>(null);
  // 目前的事件 (非同步讀取時用最新的值)
  const ref = useRef<ChatEvent[]>([]);
  // 這次開啟的讀取狀態：同時只讀一次 (讀取中又被要求時讀完再讀一次)；換對話或卸載後 (live 為 false) 的結果丟掉。
  // paging：往前讀一段中；asked：使用者往前讀了多少 (放掉最舊的時不算在上限內)
  const run = useRef<{ busy: boolean; again: boolean; paging: boolean; asked: { events: number; chars: number }; live: boolean; task: Promise<boolean> } | null>(null);

  // 目前的對話資訊、前面還有沒有較舊的 (寫入快取用)
  const chatRef = useRef<ChatView | null>(null);
  const olderRef = useRef(false);
  const markOlder = useCallback((more: boolean) => {
    olderRef.current = more;
    setOlder(more);
  }, []);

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
      cache.put(key, { chat: chatRef.current ?? page.chat, events: ref.current, older: olderRef.current });
    },
    [key],
  );

  // 第一次開啟，或手上的之後有一段已刪除、落後太多：從最新的往前讀，取代手上的，讀完才一次顯示；中途失敗時顯示已讀到的 (都接著最新的)
  const fetchLatest = useCallback(
    async (r: { live: boolean }, poll: boolean) => {
      const got = await readBack(api, id, LATEST, OPEN, r, poll);
      if (!r.live) return;
      if (got.chat) {
        markOlder(got.more);
        ref.current = [];
        setReplaced((n) => n + 1);
        apply({ chat: got.chat, events: got.events, more: false });
      }
      if (got.failed !== null) throw got.failed;
    },
    [api, id, key, apply, markOlder],
  );

  const fetchOnce = useCallback(
    async (r: NonNullable<typeof run.current>, poll: boolean): Promise<boolean> => {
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
          if (chatRef.current === null) {
            await fetchLatest(r, poll);
            if (!r.live) return true;
            setError(null);
            continue;
          }
          for (let i = 0; ; i++) {
            const last = Math.max(lastSeq(held), lastSeq(ref.current));
            const page = await api<ChatEventsPage>(path(id, last), { poll, signal: AbortSignal.timeout(READ_MS) });
            if (!r.live) return true;
            const far = page.more && (i + 1 >= OPEN.pages || held.length + page.events.length >= OPEN.events);
            if (far || missesAfter(page.events, last)) {
              held = [];
              info = null;
              await fetchLatest(r, poll);
              if (!r.live) return true;
              setError(null);
              break;
            }
            held.push(...page.events);
            info = page.chat;
            setError(null);
            if (!page.more || page.events.length === 0) break;
          }
          flush();
        } while (r.again && r.live);
        setRetry(false);
        setSynced(true);
        return true;
      } catch (e) {
        if (!r.live) return true;
        flush();
        setError(message(e));
        setRetry(transient(e));
        return false;
      } finally {
        r.busy = false;
        if (r.live) setLoading(false);
      }
    },
    [api, id, apply, fetchLatest],
  );
  // 讀取中又被要求：讀完再讀一次，等的是同一個結果
  const fetchNew = useCallback(
    (poll: boolean): Promise<boolean> => {
      const r = run.current;
      if (!r) return Promise.resolve(true);
      if (r.busy) r.again = true;
      else r.task = fetchOnce(r, poll);
      return r.task;
    },
    [fetchOnce],
  );

  const loadOlder = useCallback(
    async (before: () => void) => {
      const r = run.current;
      const first = ref.current[0]?.seq;
      if (!r || r.paging || first === undefined) return false;
      r.paging = true;
      const got = await readBack(api, id, first, OLDER, r, false);
      r.paging = false;
      // 讀的時候手上的已換掉 (從最新的重讀、放掉最舊的)：讀到的接不上，丟掉
      if (!r.live || ref.current[0]?.seq !== first) return false;
      const all = prependEvents(ref.current, got.events);
      const added = all.length > ref.current.length;
      if (got.chat) markOlder(got.more);
      if (added) {
        before();
        r.asked = { events: r.asked.events + got.events.length, chars: r.asked.chars + textLength(got.events) };
        ref.current = all;
        setEvents(all);
      }
      if (chatRef.current) cache.put(key, { chat: chatRef.current, events: all, older: olderRef.current });
      setError(got.failed === null ? null : message(got.failed));
      return added;
    },
    [api, id, key, markOlder],
  );

  // 開啟：最近開過的先顯示，讀之後的事件；沒有時從最新的往前讀
  useEffect(() => {
    const r = { busy: false, again: false, paging: false, asked: { events: 0, chars: 0 }, live: true, task: Promise.resolve(true) };
    run.current = r;
    const kept = cache.get(key);
    ref.current = kept?.events ?? [];
    chatRef.current = kept?.chat ?? null;
    setEvents(ref.current);
    setChat(chatRef.current);
    markOlder(kept?.older ?? false);
    setError(null);
    setRetry(false);
    setSynced(false);
    setLoading(kept === undefined);
    setBase(null);
    void fetchNew(false);
    return () => {
      r.live = false;
    };
  }, [id, key, fetchNew, markOlder]);

  useEffect(() => {
    if (!retry) return;
    const t = setInterval(() => void fetchNew(true), RETRY_MS);
    return () => clearInterval(t);
  }, [retry, fetchNew]);

  // 即時更新：起點之後的事件；還有更多時接著讀
  const last = lastSeq(events);
  useEffect(() => {
    if (!loading) setBase((b) => streamBase(b, last));
  }, [last, loading]);
  useEffect(() => {
    if (loading || base === null) return;
    return subscribe(hostPath(host, path(id, base)), (e) => {
      if (e.status >= 200 && e.status < 300 && typeof e.body === "object" && e.body !== null) {
        const page = e.body as ChatEventsPage;
        // 第一次讀取失敗 (推送的是從頭開始的)、中間有一段已刪除：重新從最新的往前讀
        if (chatRef.current === null || missesAfter(page.events, lastSeq(ref.current))) {
          void fetchNew(true);
          return;
        }
        apply(page);
        setError(null);
        if (page.more) void fetchNew(true);
        return;
      }
      const msg = typeof e.body === "object" && e.body !== null && typeof (e.body as { error?: unknown }).error === "string" ? (e.body as { error: string }).error : "請求失敗";
      setError(msg);
    });
  }, [id, host, base, loading, apply, fetchNew]);

  // 回到分頁、網路恢復、電腦喚醒：不等即時更新，從最後一筆之後補抓
  useEffect(() => onResume(() => void fetchNew(true)), [fetchNew]);

  const release = useCallback(() => {
    const r = run.current;
    if (!r) return;
    const kept = keepNewest(ref.current, LIVE_EVENTS + r.asked.events, LIVE_CHARS + r.asked.chars);
    if (kept === ref.current) return;
    r.asked = { events: 0, chars: 0 };
    ref.current = kept;
    setEvents(kept);
    setReplaced((n) => n + 1);
    markOlder(true);
  }, [markOlder]);

  const refresh = useCallback(() => fetchNew(false), [fetchNew]);
  return useMemo(() => ({ chat, events, error, loading, synced, older, replaced, loadOlder, release, refresh }), [chat, events, error, loading, synced, older, replaced, loadOlder, release, refresh]);
}
