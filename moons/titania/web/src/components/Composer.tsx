// 對話的輸入框 (同 Claude 網頁版)：Enter 送出、Shift+Enter 換行 (輸入法組字中的 Enter 不送出)；
// 高度隨內容增加 (最多 MAX_ROWS 行，自動折行的也算；CSS 的 field-sizing，不支援時只算換行)；下方左側放 Agent 等標籤，右側為送出按鈕。

import { useEffect, useRef, type FormEvent, type KeyboardEvent, type ReactNode } from "react";
import { Icon } from "./Icon";
import { Spinner, Txt } from "./ui";

const MAX_ROWS = 10;

/** 行數 (至少 1、最多 MAX_ROWS) */
export const composerRows = (text: string): number => Math.min(MAX_ROWS, Math.max(1, text.split("\n").length));

/** Enter 是否送出：沒有 Shift、不在輸入法組字中 (keyCode 229 為部分瀏覽器組字中的 Enter) */
export const sendsOnEnter = (e: Pick<KeyboardEvent, "key" | "shiftKey" | "nativeEvent"> & { keyCode?: number }): boolean =>
  e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode !== 229;

export function Composer({
  value,
  onChange,
  onSubmit,
  label,
  placeholder,
  disabled = false,
  busy = false,
  error,
  autoFocus,
  tools,
}: {
  value: string;
  onChange: (v: string) => void;
  onSubmit: () => void;
  label: string;
  placeholder: string;
  disabled?: boolean;
  busy?: boolean;
  error?: string | null;
  /** 字串：值改變時再 focus 一次 (同一個輸入框換了用途，例：沒有對話時的新對話 → 按「新對話」) */
  autoFocus?: boolean | string;
  /** 下方左側 (Agent、permission mode 等) */
  tools?: ReactNode;
}) {
  const area = useRef<HTMLTextAreaElement>(null);
  // autoFocus：變成可輸入時才 focus (例：Agent 清單讀到之前是停用的)
  useEffect(() => {
    if (autoFocus !== undefined && autoFocus !== false && !disabled) area.current?.focus();
  }, [autoFocus, disabled]);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (disabled || busy) return;
    onSubmit();
    // 送出後按鈕停用而失去焦點：移回輸入框接著打 (觸控裝置不移，避免彈出鍵盤)
    if (!matchMedia("(pointer: coarse)").matches) area.current?.focus();
  };
  return (
    <form className={disabled ? "cmp off" : "cmp"} onSubmit={submit} noValidate onClick={(e) => e.target === e.currentTarget && area.current?.focus()}>
      <textarea
        ref={area}
        name="text"
        rows={composerRows(value)}
        aria-label={label}
        placeholder={placeholder}
        disabled={disabled}
        value={value}
        aria-invalid={error ? true : undefined}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (sendsOnEnter(e)) {
            e.preventDefault();
            // 空白時不送出 (同送出按鈕停用)
            if (!disabled && !busy && value.trim() !== "") onSubmit();
          }
        }}
      />
      <div className="cmp-bar">
        <div className="cmp-tools">{tools}</div>
        <button type="submit" className="cmp-send" aria-label="送出" title="送出 (Enter)" disabled={disabled || busy || value.trim() === ""}>
          {busy ? <Spinner size={16} /> : <Icon name="up" size={18} />}
        </button>
      </div>
      {error && (
        <span className="field-e cmp-e" role="alert">
          <Txt value={error} />
        </span>
      )}
    </form>
  );
}
