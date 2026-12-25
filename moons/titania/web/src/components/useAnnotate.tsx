// 標註瀏覽器畫面後放進輸入框 (docs/web/chats.md「標註畫面」)。放在對話頁：瀏覽器畫面換位置時會重新掛載，標記不能跟著不見

import { useState, type ReactNode } from "react";
import { addAttachments, isSending } from "../lib/attachments";
import { chatDraft, setChatDraft } from "../lib/chatDrafts";
import { Annotate } from "./Annotate";

export function useAnnotate(chat: string): { mark: (image: string, page: string | null) => void; dialog: ReactNode } {
  /** 按下時的那一張與那一頁：畫的時候 Agent 可能已換頁 */
  const [marking, setMarking] = useState<{ chat: string; image: string; page: string | null } | null>(null);
  const now = marking?.chat === chat ? marking : null;
  /** 圖片放進輸入框，並寫上是哪一頁；由你補上要說的再送出 */
  const attach = (file: File): string | null => {
    // 送出後會清空附加的檔案
    if (isSending(chat)) return "上一則訊息還在送出，請稍後再加入";
    const why = addAttachments(chat, [file]);
    if (why !== null) return why;
    const page = now?.page ? `${now.page}：` : "";
    const text = chatDraft(chat);
    if (!text.includes(page)) setChatDraft(chat, text === "" ? page : `${text}\n${page}`);
    setMarking(null);
    // 對話框關閉後才移得過去
    window.setTimeout(() => {
      const el = document.querySelector<HTMLTextAreaElement>(`[data-composer="${CSS.escape(chat)}"] textarea`);
      el?.focus();
      el?.setSelectionRange(el.value.length, el.value.length);
    });
    return null;
  };
  return {
    mark: (image, page) => setMarking({ chat, image, page }),
    dialog: <Annotate image={now?.image ?? null} title="標註畫面" name="browser.png" onDone={attach} onClose={() => setMarking(null)} />,
  };
}
