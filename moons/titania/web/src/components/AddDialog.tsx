// 設定的新增對話框 (網路白名單、套件白名單、私有 registry)：送出、伺服器錯誤對應到欄位、放寬時先確認。

import { useState, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import { Confirm, Dialog, InlineError, type Fact } from "./ui";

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
}) {
  const [busy, setBusy] = useState(false);
  const [ask, setAsk] = useState<AddAsk | null>(null);
  const close = () => {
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
    try {
      await send();
      close();
    } catch (err) {
      const msg = err instanceof ApiError ? err.message : "請求失敗";
      const field = err instanceof ApiError ? err.field : undefined;
      setErrors(field && field in local ? { [field]: msg } : { form: msg });
    } finally {
      setBusy(false);
    }
  };
  return (
    <>
      <Dialog open={open} title={title} onClose={close} wide={large}>
        <form onSubmit={submit} noValidate>
          <div className="dialog-b">
            {children}
            <InlineError error={errors.form ?? null} />
          </div>
          <div className="dialog-f">
            <button type="submit" className="btn pri" disabled={busy}>
              新增
            </button>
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
