// 登入與登出通知同一個瀏覽器的其他分頁。登出：那些分頁也清掉草稿並回登入頁；登入：停在登入框的分頁確認 session 後恢復。
// session 到期不通知 (每個分頁自己收到 401，保留自己的草稿)。訊息不含任何資料 (收到後以 GET /api/session 確認)。

// 收到訊息時，這個分頁的 localStorage 可能還沒同步到新的 token (讀不到就無法確認 session)：
// token 寫入時的 storage 事件也當成登入，較晚到的那一個才讀得到。

import { CSRF_KEY } from "../api/client";

const NAME = "uran-auth";
export type AuthNews = "login" | "logout";

const channel = typeof window !== "undefined" && typeof BroadcastChannel !== "undefined" ? new BroadcastChannel(NAME) : null;

export function tellAuth(news: AuthNews): void {
  channel?.postMessage(news);
}

/** 其他分頁登入或登出時呼叫；回傳取消 */
export function onOtherAuth(fn: (news: AuthNews) => void): () => void {
  const on = (e: MessageEvent) => {
    if (e.data === "login" || e.data === "logout") fn(e.data);
  };
  const synced = (e: StorageEvent) => {
    if (e.key === CSRF_KEY && e.newValue !== null) fn("login");
  };
  channel?.addEventListener("message", on);
  window.addEventListener("storage", synced);
  return () => {
    channel?.removeEventListener("message", on);
    window.removeEventListener("storage", synced);
  };
}
