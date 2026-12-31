// 設定的新增對話框 (網路白名單、套件白名單、私有 registry)：送出、伺服器錯誤對應到欄位、放寬時先確認。

import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import { errorText } from "../lib/coreText";
import { useLeft } from "../lib/useApi";
import { Btn, Confirm, Dialog, InlineError, MessageBar, type Fact } from "./ui";

export type Errors = Record<string, string | null | undefined>;

/** 送出前的確認：一句話與後果 (同 Confirm) */
export interface AddAsk {
  message: string;
  facts?: readonly Fact[];
  danger?: boolean;
}

/**
 * 新增對話框的共用外框：送出、伺服器錯誤對應到欄位。
 * `wide` 回傳確認內容時 (含子網域、萬用字元、私有 registry 等放寬的項目)，先跳出確認對話框，確認後才送出 (與 CLI 的 `--yes` 一致)。
 */
export function AddDialog({
  open,
  title,
  onClose,
  validate,
  wide,
  confirmTitle = "確認範圍",
  send,
  children,
  errors,
  setErrors,
  large = false,
  submitLabel = "新增",
}: {
  open: boolean;
  title: string;
  onClose: () => void;
  validate: () => Errors;
  wide?: () => string | AddAsk | null;
  confirmTitle?: string;
  send: () => Promise<unknown>;
  children: ReactNode;
  errors: Errors;
  setErrors: (e: Errors) => void;
  /** 寬的對話框 (有多行輸入) */
  large?: boolean;
  submitLabel?: string;
}) {
  const [busy, setBusy] = useState(false);
  const [ask, setAsk] = useState<AddAsk | null>(null);
  // 送出中關閉對話框後才失敗：顯示在頁面的訊息列
  const [late, setLate] = useState<string | null>(null);
  const { leave, mark } = useLeft();
  // 不是按關閉而離開 (上一頁、換頁)：結果到達時一樣不再關閉或換頁
  useEffect(() => leave, [open]);
  const close = () => {
    leave();
    setAsk(null);
    onClose();
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const local = validate();
    setErrors(local);
    if (Object.values(local).some(Boolean)) return;
    const scope = wide?.() ?? null;
    if (scope !== null) setAsk(typeof scope === "string" ? { message: scope } : scope);
    else void commit(local);
  };
  const commit = async (local: Errors) => {
    setBusy(true);
    setLate(null);
    const gone = mark();
    try {
      await send();
      if (!gone()) close();
    } catch (err) {
      const msg = err instanceof ApiError ? err.message : "請求失敗";
      if (gone()) {
        setLate(msg);
        return;
      }
      const field = err instanceof ApiError ? err.field : undefined;
      setErrors(field && field in local ? { [field]: msg } : { form: msg });
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <MessageBar error={late && `${title}：${errorText(late) ?? late}`} onClose={() => setLate(null)} />
      <Dialog open={open} title={title} onClose={close} wide={large}>
        <form onSubmit={submit} noValidate>
          <div className="dialog-b">
            {children}
            <InlineError error={errors.form ?? null} />
          </div>
          <div className="dialog-f">
            <Btn type="submit" primary busy={busy}>
              {submitLabel}
            </Btn>
            <button type="button" className="btn" onClick={close}>
              取消
            </button>
          </div>
        </form>
      </Dialog>
      <Confirm
        message={open && ask ? ask.message : null}
        facts={ask?.facts}
        danger={ask?.danger}
        title={confirmTitle}
        confirmLabel="確認新增"
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          setAsk(null);
          void commit(validate());
        }}
      />
    </>
  );
}
