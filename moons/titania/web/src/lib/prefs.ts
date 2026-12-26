// 瀏覽器只存畫面偏好 (導覽收合、主題、每頁筆數)；讀寫失敗 (隱私模式、被封鎖) 時用預設值。
// 偏好以小型 store 保存：同一分頁內的元件 (例如所有清單的每頁筆數) 一起更新。

import { useSyncExternalStore } from "react";
import { BROWSER_WIDTH, SIDE_WIDTH } from "./chat";
import { parseSize, type SplitRange } from "./split";

/** localStorage 讀取；例外時回 null */
export function loadPref(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** localStorage 寫入；例外時忽略 (只是偏好) */
export function savePref(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // 忽略
  }
}

/**
 * 一個偏好：讀入時以 parse 驗證 (不認得的值用預設值)，寫入時存回 localStorage 並通知訂閱者。
 * `shared`：別的分頁改了也立即跟著改
 */
export function prefStore<T extends string | number>(key: string, parse: (raw: string | null) => T, shared = false) {
  let value: T | null = null;
  const listeners = new Set<() => void>();
  const get = (): T => {
    if (value === null) value = parse(loadPref(key));
    return value;
  };
  const set = (v: T) => {
    value = v;
    savePref(key, String(v));
    for (const l of listeners) l();
  };
  if (shared && typeof window !== "undefined") {
    window.addEventListener("storage", (e) => {
      // key 為 null：全部清除
      if (e.key !== key && e.key !== null) return;
      value = parse(e.newValue);
      for (const l of listeners) l();
    });
  }
  const subscribe = (l: () => void) => {
    listeners.add(l);
    return () => {
      listeners.delete(l);
    };
  };
  const use = (): [T, (v: T) => void] => [useSyncExternalStore(subscribe, get, get), set];
  return { get, set, use };
}

const NAV_KEY = "uran.nav";

export function loadNavCollapsed(): boolean {
  return loadPref(NAV_KEY) === "collapsed";
}

export function saveNavCollapsed(collapsed: boolean): void {
  savePref(NAV_KEY, collapsed ? "collapsed" : "open");
}

/** 可拖曳的分割的大小 (components/Splitter) */
const sizePref = (key: string, range: SplitRange) => ({ ...prefStore<number>(key, (raw) => parseSize(raw, range)), range });
export type SizePref = ReturnType<typeof sizePref>;
/** 對話頁右分割：Thread 與核准、瀏覽器畫面分開記 */
export const chatSideWidth = sizePref("uran.chats.side", SIDE_WIDTH);
export const chatBrowserWidth = sizePref("uran.chats.browser-side", BROWSER_WIDTH);
export const chatFileWidth = sizePref("uran.chats.file", BROWSER_WIDTH);
/** 看 Artifact 時右邊的對話 */
export const artifactChatWidth = sizePref("uran.artifact.chat", { min: 320, max: 900, initial: 440 });
/** 瀏覽器畫面在對話上方時的高度 */
export const chatBrowserHeight = sizePref("uran.chats.browser-top", { min: 120, max: 1200, initial: 360 });
/** 左側導覽、追認的側欄、流程右側的面板 */
export const navWidth = sizePref("uran.nav.width", { min: 200, max: 800, initial: 248 });
export const confirmWidth = sizePref("uran.confirm.width", { min: 320, max: 640, initial: 400 });
export const flowPanelWidth = sizePref("uran.flows.panel", { min: 240, max: 640, initial: 300 });
/** 瀏覽器畫面放在對話的右邊或上方 (docs/web/chats.md#瀏覽器畫面) */
export const chatBrowserAt = prefStore<string>("uran.chats.browser", (raw) => (raw === "top" ? "top" : "right"));
/** 對話頁右側的 Thread 面板：你收起 (`hidden`)、打開 (`shown`)；沒選過為 `auto` (有 Thread 等你處理時才打開) (docs/web/threads.md#對話頁) */
export const threadBoardShown = prefStore<string>("uran.chats.threads", (raw) => (raw === "hidden" || raw === "shown" ? raw : "auto"));

/** 左側導覽的對話清單：只列這個 Agent 的 (空字串為全部) */
export const navAgentFilter = prefStore<string>("uran.nav.agent", (raw) => (raw && /^[a-z][a-z0-9-]{0,31}$/.test(raw) ? raw : ""));

/** 左側導覽的對話清單依 Agent 分群 (預設不分) */
export const navGrouped = prefStore<string>("uran.nav.grouped", (raw) => (raw === "on" ? "on" : "off"));

/** 分群時收合的群：`<Agent>` 或 `<主機>/<Agent>`，以逗號分隔 (空字串為都展開) */
export const parseFolded = (raw: string | null): string =>
  [...new Set((raw ?? "").split(",").filter((k) => /^([a-z][a-z0-9-]{0,31}\/)?[a-z][a-z0-9-]{0,31}$/.test(k)))].slice(0, 200).join(",");
export const navFolded = prefStore<string>("uran.nav.folded", parseFolded);

/** 指派 MR、Issue 與批次分派上次選的 Agent (空字串為沒有) */
export const lastAssigned = prefStore<string>("uran.gitlab.agent", (raw) => (raw && /^[a-z][a-z0-9-]{0,31}$/.test(raw) ? raw : ""));

/** 全部對話頁的已封存群組：預設收起 */
export const archivedOpen = prefStore<string>("uran.chats.archived", (raw) => (raw === "open" ? "open" : "closed"));

/** GitLab 頁的檢視：列表或卡片 */
export const gitlabView = prefStore<string>("uran.gitlab.view", (raw) => (raw === "cards" ? "cards" : "list"));

/** 對話內容的寬度 (窄、標準、寬、全寬) */
export const CHAT_WIDTHS = ["narrow", "normal", "wide", "full"] as const;
export type ChatWidth = (typeof CHAT_WIDTHS)[number];
export const chatWidth = prefStore<ChatWidth>("uran.chats.contentWidth", (raw) => (CHAT_WIDTHS as readonly string[]).includes(raw ?? "") ? (raw as ChatWidth) : "normal");

/** 對話中的圖片自動顯示 (預設按了才讀取) */
export const chatImagesAuto = prefStore<string>("uran.chats.images", (raw) => (raw === "auto" ? "auto" : "click"));

/** 對話中顯示所有 tool 呼叫 (預設只顯示正在執行的) */
export const chatToolsShown = prefStore<string>("uran.chats.tools", (raw) => (raw === "shown" ? "shown" : "hidden"));
