// CLAUDE.md、settings.json、status line 腳本的編輯 (設定 → Claude 的全域、環境層共用)：草稿、settings.json 的格式檢查、
// 高風險欄位的確認 (伺服器回 needs_confirm 時，確認後帶 confirmed 再送)

import { useState } from "react";
import { api } from "../api/client";
import type { ClaudeSaved, ClaudeUserFile } from "../api/types";
import { checkSettingsJson } from "../lib/fields";
import { useServerDraft } from "../lib/serverDraft";
import { useAction } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { Btn, Confirm } from "./ui";

export const FILE_TITLE: Record<ClaudeUserFile, string> = { memory: "CLAUDE.md", settings: "settings.json", statusline: "Status line" };

/**
 * text、at：讀到的內容與讀取開始的時間 (useApi 的 at)；path：儲存的 API；extra：body 的其他欄位 (例如環境的 name)。
 * onSaved 在伺服器寫入後呼叫 (重新讀取)。
 */
export function useClaudeFile({ file, text, at, path, extra, onSaved }: { file: ClaudeUserFile; text: string; at: number; path: string; extra?: Record<string, string>; onSaved: () => void }) {
  const d = useServerDraft({ text }, at);
  const draft = d.draft.text;
  const [risky, setRisky] = useState<string[] | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const act = useAction();
  const send = async (confirmed: boolean): Promise<boolean> => {
    const local = file === "settings" ? checkSettingsJson(draft) : null;
    setErr(local);
    if (local) return false;
    const sent = nfc(draft);
    let r: ClaudeSaved | null = null;
    const ok = await act.run(async () => {
      r = await api<ClaudeSaved>(path, { method: "POST", body: { ...extra, file, text: sent, ...(confirmed ? { confirmed: true } : {}) } });
    });
    const res = r as ClaudeSaved | null;
    if (!ok || res === null) return false;
    if (!res.saved && res.needs_confirm.length > 0) {
      setRisky(res.needs_confirm);
      return false;
    }
    if (res.saved) {
      d.saved({ text: draft }, { text: sent });
      act.setNotice(`已儲存 ${FILE_TITLE[file]}`);
      onSaved();
      return true;
    }
    return false;
  };
  return { draft, setDraft: (v: string) => d.edit({ text: v }), dirty: d.dirty, stale: d.conflicts.length > 0, reset: d.reset, err, act, risky, setRisky, save: () => send(false), confirm: () => send(true) };
}

export type ClaudeFileState = ReturnType<typeof useClaudeFile>;

/** 編輯期間內容在別處改過 (`what`：檔案或欄位)：草稿保留，由使用者決定儲存或讀入最新內容 */
export function StaleNote({ what, onReset }: { what: string; onReset: () => void }) {
  return (
    <span className="field-e" role="status">
      「{what}」在你編輯時已在別處改過；草稿保留，儲存會蓋掉那邊的修改。 <Btn onClick={onReset}>讀入最新內容</Btn>
    </span>
  );
}

/** 高風險欄位的確認對話框；impact 為套用的範圍 */
export function RiskyConfirm({ s, impact }: { s: ClaudeFileState; impact: string }) {
  return (
    <Confirm
      message={s.risky ? "這次變更包含高風險的欄位。" : null}
      facts={[
        ["欄位", s.risky?.join("、") ?? ""],
        ["影響", impact],
        ["可能", "執行指令、放寬權限或改變環境變數"],
      ]}
      title="確認高風險的變更"
      confirmLabel="確認儲存"
      danger
      onCancel={() => s.setRisky(null)}
      onConfirm={() => {
        s.setRisky(null);
        void s.confirm();
      }}
    />
  );
}
