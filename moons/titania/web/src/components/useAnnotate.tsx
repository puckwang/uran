// 標註畫面後放進輸入框 (docs/web/artifacts.md「標註」)。放在對話頁：畫面換位置時會重新掛載，標記不能跟著不見

import { useState, type ReactNode } from "react";
import type { ElementList } from "../api/types";
import { describe, type Noted } from "../lib/annotate";
import { addAttachments, isSending } from "../lib/attachments";
import { chatDraft, setChatDraft } from "../lib/chatDrafts";
import { Annotate } from "./Annotate";

/** 要標註的畫面。page：哪一頁，沒有名稱時為 null */
export interface Shot {
  image: string;
  page: string | null;
  elements: ElementList | null;
  /** 圖片的檔名 */
  name: string;
}

export function useAnnotate(chat: string): { mark: (shot: Shot) => void; dialog: ReactNode } {
  /** 按下時的那一張與那一頁：畫的時候 Agent 可能已換頁 */
  const [marking, setMarking] = useState<(Shot & { chat: string }) | null>(null);
  const now = marking?.chat === chat ? marking : null;
  /** 圖片放進輸入框，並寫上是哪一頁與每個標記；由你補上要說的再送出 */
  const attach = (file: File, marks: readonly Noted[]): string | null => {
    // 送出後會清空附加的檔案
    if (isSending(chat)) return "上一則訊息還在送出，請稍後再加入";
    const why = addAttachments(chat, [file]);
    if (why !== null) return why;
    const add = describe(now?.page ?? null, marks);
    const text = chatDraft(chat);
    if (!text.includes(add)) setChatDraft(chat, text === "" ? add : `${text}\n${add}`);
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
    mark: (shot) => setMarking({ ...shot, chat }),
    dialog: <Annotate image={now?.image ?? null} elements={now?.elements ?? null} title="標註畫面" name={now?.name ?? ""} onDone={attach} onClose={() => setMarking(null)} />,
  };
}
