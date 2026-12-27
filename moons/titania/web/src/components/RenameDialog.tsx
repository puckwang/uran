// 改名對話框 (Agent、環境共用)：名稱格式先在前端檢查，伺服器的錯誤顯示在欄位或表單下方

import { useHostApi } from "../lib/hosts";
import { useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import { checkName, liveName, NAME_MAX, NAME_RULE } from "../lib/fields";
import { errorText } from "../lib/coreText";
import { useLeaving } from "../lib/unsaved";
import { useBusy, useLeft } from "../lib/useApi";
import { Btn, Dialog, Field, InlineError, MessageBar } from "./ui";

export function RenameDialog({ open, kind, name, path, facts, onClose, onRenamed }: { open: boolean; kind: string; name: string; path: "/api/agents/rename" | "/api/environments/rename"; facts: readonly (readonly [string, string])[]; onClose: () => void; onRenamed: (to: string) => void }) {
  const api = useHostApi();
  const [to, setTo] = useState("");
  const [errors, setErrors] = useState<{ to?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();
  // 改名後換到新名稱的頁面：這一頁未儲存的修改不會留下
  const { count } = useLeaving();
  // 送出中關閉對話框後才失敗：顯示在頁面的訊息列
  const [late, setLate] = useState<string | null>(null);
  const { leave, mark } = useLeft();
  const close = () => {
    leave();
    setTo("");
    setErrors({});
    onClose();
  };
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const local = { to: checkName(to) ?? (to === name ? "與目前的名稱相同" : null) };
    setErrors(local);
    if (local.to) return;
    setLate(null);
    const gone = mark();
    await run(async () => {
      try {
        await api(path, { method: "POST", body: { name, to } });
        onRenamed(to);
        if (!gone()) close();
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : "請求失敗";
        if (gone()) setLate(msg);
        else setErrors({ form: msg });
      }
    });
  };
  return (
    <>
      <MessageBar error={late && `${kind} ${name} 改名：${errorText(late) ?? late}`} onClose={() => setLate(null)} />
      <Dialog open={open} title={`${kind} ${name} 改名`} onClose={close}>
        <form onSubmit={(e) => void submit(e)} noValidate>
          <div className="dialog-b">
            <Field label="新名稱" error={errors.to ?? liveName(to)} help={[`${NAME_RULE}。`, ...facts.map(([k, v]) => `${k}：${v}。`)].join("\n")} htmlFor="rename-to">
              <input id="rename-to" name="to" className="mono" value={to} maxLength={NAME_MAX} onChange={(e) => setTo(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
            </Field>
            {count > 0 && <InlineError error={`這一頁有 ${count} 項未儲存的變更，改名後會捨棄。要保留時先取消並儲存。`} />}
            <InlineError error={errors.form ?? null} />
          </div>
          <div className="dialog-f">
            <Btn type="submit" primary={count === 0} className={count > 0 ? "danger" : undefined} busy={busy}>
              {count > 0 ? "放棄變更並改名" : "改名"}
            </Btn>
            <Btn onClick={close}>取消</Btn>
          </div>
        </form>
      </Dialog>
    </>
  );
}
