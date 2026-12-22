// 會在別處改變的內容 (CLI、Agent、另一個分頁) 的草稿：沒改過的欄位跟著伺服器，改過的保留；
// 同一個欄位兩邊都改過時列為衝突，由使用者決定蓋掉或讀入最新內容。

import { useState } from "react";
import { useUnsaved } from "./unsaved";

/** base：草稿的起點 (上次採用的伺服器內容) */
export interface ServerDraft<T> {
  base: T;
  draft: T;
}

const keysOf = <T extends object>(v: T) => Object.keys(v) as (keyof T)[];

/** 伺服器的內容改變後的草稿；沒有要改的時回同一個物件 */
export function rebase<T extends object>(s: ServerDraft<T>, server: T): ServerDraft<T> {
  const base = { ...s.base };
  const draft = { ...s.draft };
  let moved = false;
  for (const k of keysOf(server)) {
    if (server[k] === s.base[k]) continue;
    if (s.draft[k] === s.base[k]) draft[k] = server[k];
    else if (s.draft[k] !== server[k]) continue;
    base[k] = server[k];
    moved = true;
  }
  return moved ? { base, draft } : s;
}

/** 兩邊都改過、而且不同的欄位 */
export const conflicts = <T extends object>(s: ServerDraft<T>, server: T): (keyof T)[] => keysOf(server).filter((k) => server[k] !== s.base[k] && s.draft[k] !== s.base[k] && s.draft[k] !== server[k]);

/** 存好之後：以存進去的內容為起點；送出之後又改的欄位保留 */
export function stored<T extends object>(s: ServerDraft<T>, sent: T, saved: T): ServerDraft<T> {
  const draft = { ...s.draft };
  for (const k of keysOf(saved)) if (draft[k] === sent[k]) draft[k] = saved[k];
  return { base: { ...s.base, ...saved }, draft };
}

/**
 * `server` 為讀到的內容，`at` 為讀取開始的時間 (performance.now，同 useApi 的 at)：
 * 比存檔完成更早開始的讀取可能是存檔前的內容，不採用。未儲存的修改登記在 useUnsaved；
 * 外層已登記 (例如對話框的 useDirtyClose) 時 `register` 為 false，避免算兩次。
 */
export function useServerDraft<T extends object>(server: T, at: number, register = true) {
  const [state, setState] = useState<ServerDraft<T>>({ base: server, draft: server });
  const [savedAt, setSavedAt] = useState(-Infinity);
  const fresh = at >= savedAt;
  let s = state;
  if (fresh) {
    s = rebase(state, server);
    if (s !== state) setState(s);
  }
  const current = fresh ? server : s.base;
  const dirty = keysOf(current).some((k) => s.draft[k] !== current[k]);
  useUnsaved(register && dirty ? 1 : 0);
  return {
    base: s.base,
    draft: s.draft,
    dirty,
    conflicts: fresh ? conflicts(s, server) : [],
    edit: (patch: Partial<T>) => setState((x) => ({ ...x, draft: { ...x.draft, ...patch } })),
    /** 放棄修改，讀入最新內容 */
    reset: () => setState({ base: current, draft: current }),
    /** 存檔成功後呼叫：送出時的草稿與實際存進去的內容 */
    saved: (sent: T, saved: T) => {
      setState((x) => stored(x, sent, saved));
      setSavedAt(performance.now());
    },
  };
}
