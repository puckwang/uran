// 使用者送到 GitLab 的文字含 key 形狀：伺服器先不送出並回報位置，使用者確認後以同一份內容重送 (docs/web/gitlab.md)。
// 已設定的秘密由伺服器直接拒絕，不會走到這裡。

import { useSyncExternalStore } from "react";
import { api, ApiError } from "../api/client";
import type { KeyWarning } from "../api/types";

interface Asking {
  warning: KeyWarning;
  answer: (send: boolean) => void;
}

let current: Asking | null = null;
const listeners = new Set<() => void>();
const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
};
const show = (a: Asking | null) => {
  current = a;
  for (const l of listeners) l();
};

/** 回答目前的警告 (沒有時不做事)；換頁、登出時以 false 呼叫 */
export function answerKeyWarning(send: boolean): void {
  const a = current;
  if (a === null) return;
  show(null);
  a.answer(send);
}

/** 顯示中的警告 (components/KeyWarningDialog) */
export const useKeyWarning = (): KeyWarning | null => useSyncExternalStore(subscribe, () => current?.warning ?? null);

const ask = (warning: KeyWarning) =>
  new Promise<boolean>((answer) => {
    answerKeyWarning(false);
    show({ warning, answer });
  });

export const NOT_SENT = "沒有送出，內容保留在畫面上";

/** 送出使用者寫的文字 (POST)：含 key 形狀時先詢問，確認後以同一份 body 重送；取消時丟出 ApiError (呼叫端照失敗處理，草稿保留) */
export async function sendText<T>(path: string, body: Record<string, unknown>): Promise<T> {
  try {
    return await api<T>(path, { method: "POST", body });
  } catch (e) {
    if (!(e instanceof ApiError) || e.keyWarning === undefined) throw e;
    if (!(await ask(e.keyWarning))) throw new ApiError(e.status, NOT_SENT);
    return api<T>(path, { method: "POST", body: { ...body, confirm: e.keyWarning.confirm } });
  }
}

const FIELD: Record<string, string> = { body: "留言", title: "標題", description: "描述", branch: "分支", reply: "回覆" };

/** 列出的位置：`留言第 3 行` 與類別；同一處的多個類別合併，超過 20 處時最後註明其餘 */
export function keyWarningRows(w: KeyWarning): [string, string][] {
  const rows = new Map<string, string[]>();
  for (const h of w.hits) {
    const at = `${FIELD[h.field] ?? h.field}第 ${h.line} 行`;
    rows.set(at, [...(rows.get(at) ?? []), h.kind]);
  }
  const out: [string, string][] = [...rows].map(([at, kinds]) => [at, kinds.join("、")]);
  if (w.total > w.hits.length) out.push(["其他", `還有 ${w.total - w.hits.length} 處`]);
  return out;
}
