// MR 任務上 bot 的 draft note：「全部送出」只送出使用者在清單上看過的 id (core 與 oberon 再確認屬於這個 MR)

import type { DraftList, Published } from "../api/types";

/** 清單的顯示上限，也是一次送出的上限 (與 core 相同) */
export const MAX_DRAFTS_SHOWN = 20;

/** 「全部送出」送出的 id：清單上看得到的全部；GitLab 上還有沒列出的 (超過上限) 時不送 (null) */
export function publishableIds(list: DraftList): number[] | null {
  if (list.drafts.length === 0 || list.total > list.drafts.length || list.drafts.length > MAX_DRAFTS_SHOWN) return null;
  const ids = list.drafts.map((d) => d.id);
  return new Set(ids).size === ids.length ? ids : null;
}

/** 送出的結果：全部送出為通知；中途失敗為錯誤 (已送出 n／N、原因，提示重新載入確認) */
export function publishMessage(p: Published): { notice?: string; error?: string } {
  if (p.failed === undefined) return p.published > 0 ? { notice: `已送出 ${p.published} 則 draft note` } : {};
  return { error: `已送出 ${p.published}／${p.total} 則，其餘未送出：${p.failed}。請重新載入清單確認 (失敗的那一則可能已送出)` };
}
