// 使用者按「登出」時通知同一個瀏覽器的其他分頁：那些分頁也清掉草稿並回登入頁。
// session 到期不通知 (每個分頁自己收到 401，保留自己的草稿)。訊息不含任何資料。

const NAME = "uran-auth";
const LOGOUT = "logout";

const channel = typeof window !== "undefined" && typeof BroadcastChannel !== "undefined" ? new BroadcastChannel(NAME) : null;

export function tellLogout(): void {
  channel?.postMessage(LOGOUT);
}

/** 其他分頁登出時呼叫；回傳取消 */
export function onOtherLogout(fn: () => void): () => void {
  const on = (e: MessageEvent) => {
    if (e.data === LOGOUT) fn();
  };
  channel?.addEventListener("message", on);
  return () => channel?.removeEventListener("message", on);
}
