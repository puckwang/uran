// 對話的輸入框 (同 Claude 網頁版)：Enter 送出、Shift+Enter 換行 (輸入法組字中的 Enter 不送出)；
// 送出後離開輸入框；高度隨內容增加 (最多 MAX_ROWS 行，自動折行的也算；CSS 的 field-sizing，不支援時只算換行)；下方左側放 Agent 等標籤，右側為送出按鈕。

import { useEffect, useRef, useState, type FormEvent, type KeyboardEvent, type ReactNode } from "react";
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
  failed = 0,
  autoFocus,
  tools,
  menu,
}: {
  value: string;
  onChange: (v: string) => void;
  onSubmit: () => void;
  label: string;
  placeholder: string;
  disabled?: boolean;
  busy?: boolean;
  error?: string | null;
  /** 送出失敗的次數：增加時移回輸入框 */
  failed?: number;
  /** 字串：值改變時再 focus 一次 (同一個輸入框換了用途，例：沒有對話時的新對話 → 按「新對話」) */
  autoFocus?: boolean | string;
  /** 下方左側 (Agent、permission mode 等) */
  tools?: ReactNode;
  /** 輸入框上方的選單 (例：流程)；`onKey` 先處理按鍵，回傳是否已處理 */
  menu?: { list: ReactNode; onKey: (e: KeyboardEvent) => boolean; aria: { "aria-controls"?: string; "aria-activedescendant"?: string } };
}) {
  const area = useRef<HTMLTextAreaElement>(null);
  /** 按過幾次送出 (同樣的錯誤再出現時也移回輸入框) */
  const [tries, setTries] = useState(0);
  // autoFocus：變成可輸入時才 focus (例：Agent 清單讀到之前是停用的)
  useEffect(() => {
    if (autoFocus !== undefined && autoFocus !== false && !disabled) area.current?.focus();
  }, [autoFocus, disabled]);
  // 送出 (按鈕或 Enter)：空白時不送；送出後離開輸入框 (觸控裝置收起鍵盤)，有錯誤時由下面的 effect 移回來
  const submit = () => {
    if (disabled || busy || value.trim() === "") return;
    area.current?.blur();
    setTries((n) => n + 1);
    onSubmit();
  };
  useEffect(() => {
    if (tries > 0 && error) area.current?.focus();
  }, [error, tries]);
  useEffect(() => {
    if (failed > 0) area.current?.focus();
  }, [failed]);
  return (
    <form className={disabled ? "cmp off" : "cmp"} onSubmit={(e: FormEvent) => (e.preventDefault(), submit())} noValidate onClick={(e) => e.target === e.currentTarget && area.current?.focus()}>
      {menu?.list}
      <textarea
        ref={area}
        {...menu?.aria}
        name="text"
        rows={composerRows(value)}
        aria-label={label}
        placeholder={placeholder}
        disabled={disabled}
        value={value}
        aria-invalid={error ? true : undefined}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          if (menu?.onKey(e)) {
            e.preventDefault();
          } else if (sendsOnEnter(e)) {
            e.preventDefault();
            submit();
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
