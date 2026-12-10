// 回覆 (propose_reply) 的編輯：送出前的檢查與正規化 (core 以同樣的規則再檢查一次)

import { clean } from "./text";

/** 回覆的上限 (bytes，UTF-8)：與 core 相同 */
export const MAX_REPLY = 64 * 1024;

export interface ReplyDraft {
  /** 送出的內容 (CRLF 換成 LF、NFC) */
  text: string;
  /** 與 agent 提出的不同 (兩邊都正規化後比較) */
  edited: boolean;
  /** 不能送出的原因 */
  error: string | null;
}

/** textarea 的內容與比較用的原文：CRLF、CR 換成 LF、NFC */
const normalize = (s: string) => s.replace(/\r\n?/g, "\n").normalize("NFC");

export function replyDraft(original: string, input: string): ReplyDraft {
  const text = normalize(input);
  // 原文同樣正規化後比較：沒有改過的內容不會因為 NFC、換行而算成編輯
  const edited = text !== normalize(original);
  let error: string | null = null;
  if (edited) {
    if (text.trim() === "") error = "回覆不可空白";
    else if (new TextEncoder().encode(text).length > MAX_REPLY) error = "回覆超過 64 KiB";
    // 隱藏字元 (tab 與換行以外的控制字元、bidi、零寬等)：與顯示時換成 � 的相同
    else if (clean(text.replace(/[\t\n]/g, " ")) !== text.replace(/[\t\n]/g, " ")) error = "回覆含隱藏字元";
  }
  return { text, edited, error };
}
