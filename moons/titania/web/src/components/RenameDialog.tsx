// 改名對話框 (Agent、Environment 共用)：名稱格式先在前端檢查，伺服器的錯誤顯示在欄位或表單下方

import { useState, type FormEvent } from "react";
import { api, ApiError } from "../api/client";
import { checkName, liveName, NAME_MAX, NAME_RULE } from "../lib/fields";
import { useBusy } from "../lib/useApi";
import { Btn, Dialog, Field, InlineError, RiskNote, type Fact } from "./ui";

export function RenameDialog({ open, kind, name, path, facts, onClose, onRenamed }: { open: boolean; kind: string; name: string; path: "/api/agents/rename" | "/api/environments/rename"; facts: readonly Fact[]; onClose: () => void; onRenamed: (to: string) => void }) {
  const [to, setTo] = useState("");
  const [errors, setErrors] = useState<{ to?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();
  const close = () => {
    setTo("");
    setErrors({});
    onClose();
  };
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const local = { to: checkName(to) ?? (to === name ? "與目前的名稱相同" : null) };
    setErrors(local);
    if (local.to) return;
    await run(async () => {
      try {
        await api(path, { method: "POST", body: { name, to } });
        onRenamed(to);
        close();
      } catch (err) {
        setErrors({ form: err instanceof ApiError ? err.message : "請求失敗" });
      }
    });
  };
  return (
    <Dialog open={open} title={`${kind} ${name} 改名`} onClose={close}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="dialog-b">
          <Field label="新名稱" error={errors.to ?? liveName(to)} help={NAME_RULE} htmlFor="rename-to">
            <input id="rename-to" name="to" className="mono" value={to} maxLength={NAME_MAX} onChange={(e) => setTo(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
          </Field>
          <RiskNote tone="plain" headline={`閒置時才能改名；改名後 ${kind} 的資料跟著搬移。`} facts={facts} />
          <InlineError error={errors.form ?? null} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            改名
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}
