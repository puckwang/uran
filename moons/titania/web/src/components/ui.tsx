// 共用的小元件：純文字、狀態點、標題列、操作列、按鈕 (送出中)、訊息列、篩選列、下拉與開關、骨架、底部列 (分頁)

import { useEffect, useId, useRef, useState, type ButtonHTMLAttributes, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import { endAt } from "../lib/format";
import { PAGE_SIZES, pageItems, rangeText, usePageSize } from "../lib/paging";
import { clean } from "../lib/text";
import { checkMinutes } from "../lib/validate";
import { Icon, type IconName } from "./Icon";
import { Select } from "./Select";

/** 伺服器來的文字一律經這裡顯示 */
export function Txt({ value, className }: { value: unknown; className?: string }) {
  return <span className={className}>{clean(value)}</span>;
}

export type Tone = "ok" | "bad" | "warn" | "run" | "off";

export function Dot({ tone, children }: { tone: Tone; children?: ReactNode }) {
  return <span className={`st st-${tone}`}>{children}</span>;
}

export function PageTitle({ icon, title }: { icon: IconName; title: string }) {
  return (
    <div className="title">
      <span className="title-ic">
        <Icon name={icon} />
      </span>
      <h1>{title}</h1>
    </div>
  );
}

export function CmdBar({ children }: { children: ReactNode }) {
  return (
    <div className="cmdbar" role="toolbar">
      {children}
    </div>
  );
}

/** 轉圈 (SVG，不用 border-radius)；跟隨文字顏色 */
export function Spinner({ size = 16 }: { size?: number }) {
  return (
    <svg className="spin" width={size} height={size} viewBox="0 0 16 16" aria-hidden="true" focusable="false">
      <circle className="spin-track" cx="8" cy="8" r="6" />
      <path className="spin-arc" d="M8 2a6 6 0 0 1 6 6" />
    </svg>
  );
}

/** 操作列的按鈕；busy 時圖示換成轉圈並停用 */
export function Cmd({ icon, label, onClick, disabled, busy = false }: { icon: IconName; label: string; onClick: () => void; disabled?: boolean; busy?: boolean }) {
  return (
    <button type="button" className="cmd" onClick={onClick} disabled={disabled || busy} aria-busy={busy || undefined}>
      {busy ? <Spinner /> : <Icon name={icon} />}
      {label}
    </button>
  );
}

/** 一般按鈕 (`.btn`)；busy 時顯示轉圈並停用，防止重複送出 */
export function Btn({ primary = false, busy = false, disabled, className, children, type = "button", ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { primary?: boolean; busy?: boolean }) {
  return (
    <button {...rest} type={type} className={["btn", primary ? "pri" : "", className ?? ""].filter(Boolean).join(" ")} disabled={disabled || busy} aria-busy={busy || undefined}>
      {busy && <Spinner />}
      {children}
    </button>
  );
}

export function CmdSep() {
  return <span className="cmd-sep" aria-hidden="true" />;
}

export function MessageBar({ error, onClose }: { error: string | null; onClose?: () => void }) {
  if (!error) return null;
  return (
    <div className="msgbar" role="alert">
      <Txt value={error} />
      {onClose && (
        <button type="button" className="msgbar-x" aria-label="關閉" onClick={onClose}>
          <Icon name="x" />
        </button>
      )}
    </div>
  );
}

/** 篩選列 (窄螢幕換行) */
export function Filters({ children }: { children: ReactNode }) {
  return <div className="filters">{children}</div>;
}

/** 篩選下拉：框內左側為標籤的自製下拉 */
export function Dropdown<V extends string | number>({
  label,
  value,
  options,
  onChange,
}: {
  label: string;
  value: V;
  options: readonly { value: V; label: string }[];
  onChange: (v: V) => void;
}) {
  return <Select className="drop" prefix={label} value={value} options={options} onChange={onChange} />;
}

/** 開關 (role="switch")：外框 32px 高，與輸入框同一列置中 */
export function Switch({ checked, onChange, label, disabled = false }: { checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button type="button" role="switch" className="switch" aria-checked={checked} aria-label={label} disabled={disabled} onClick={() => onChange(!checked)}>
      <span className="switch-t" aria-hidden="true" />
    </button>
  );
}

/** 搜尋框：Enter 送出；`submitOnBlur` 時失焦也送出 */
export function SearchBox({
  value,
  onChange,
  placeholder,
  onSubmit,
  label,
  submitOnBlur = false,
  className,
}: {
  value: string;
  onChange: (v: string) => void;
  placeholder: string;
  onSubmit?: () => void;
  /** 無障礙名稱 (預設同 placeholder) */
  label?: string;
  submitOnBlur?: boolean;
  className?: string;
}) {
  return (
    <form
      className={className ? `fsearch ${className}` : "fsearch"}
      role="search"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit?.();
      }}
    >
      <Icon name="search" />
      <input
        type="search"
        value={value}
        placeholder={placeholder}
        aria-label={label ?? placeholder}
        spellCheck={false}
        autoCapitalize="none"
        onChange={(e) => onChange(e.target.value)}
        onBlur={submitOnBlur ? () => onSubmit?.() : undefined}
      />
    </form>
  );
}

/** 失敗、封鎖、拒絕：圖示加文字 (不只靠顏色) */
export function BadText({ children }: { children: ReactNode }) {
  return (
    <span className="bad-t">
      <Icon name="alert" size={14} />
      {children}
    </span>
  );
}

/** 頁面頂端的狀態列 (auto、學習模式)：狀態、說明、錯誤、按鈕 */
export function StatusBar({ label, className, children, actions, error }: { label: string; className?: string; children: ReactNode; actions?: ReactNode; error?: string | null }) {
  return (
    <div className={className ? `stbar ${className}` : "stbar"} role="status" aria-label={label}>
      {children}
      <span className="stbar-sp" />
      {error && (
        <span className="stbar-e" role="alert">
          <BadText>
            <Txt value={error} />
          </BadText>
        </span>
      )}
      {actions}
    </div>
  );
}

/**
 * 放寬類操作 (啟動 auto、開始學習模式) 的確認對話框：警示說明、分鐘數 (範圍與單位)、預計結束時間。
 * onSubmit 丟出錯誤時顯示在欄位下方，成功才關閉。
 */
export function MinutesDialog({
  open,
  title,
  message,
  max,
  initial,
  confirmLabel,
  onClose,
  onSubmit,
}: {
  open: boolean;
  title: string;
  message: ReactNode;
  max: number;
  initial: number;
  confirmLabel: string;
  onClose: () => void;
  onSubmit: (minutes: number) => Promise<void>;
}) {
  const [minutes, setMinutes] = useState(String(initial));
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const endId = useId();
  const check = (s: string) => checkMinutes(s, max);
  const valid = check(minutes) === null;
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const local = check(minutes);
    setErr(local);
    if (local || busy) return;
    setBusy(true);
    try {
      await onSubmit(Number(minutes));
      onClose();
    } catch (x) {
      setErr(x instanceof ApiError ? x.message : "請求失敗");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open={open} title={title} onClose={onClose}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="lz-warn">
          <Icon name="alert" />
          <p>{message}</p>
        </div>
        <div className="field">
          <label className="field-c">
            <span className="field-l">期間</span>
            <span className="lz-min">
              <input name="minutes" inputMode="numeric" value={minutes} aria-describedby={endId} onChange={(e) => setMinutes(e.target.value)} autoFocus />
              <span className="lz-unit">分鐘 (1–{max})</span>
            </span>
          </label>
          <span id={endId} className="lz-end" aria-live="polite">
            {valid ? `將於 ${endAt(Number(minutes))} 結束` : ""}
          </span>
          {err && (
            <span className="field-e" role="alert">
              <Txt value={err} />
            </span>
          )}
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            {confirmLabel}
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

/**
 * 底部固定列。左側：每頁筆數、目前範圍與總筆數 (`1 - 50 / 73`)、已選筆數；右側：上一頁、頁碼 (最多 7 個位置)、下一頁。
 * 每頁筆數是所有清單共用的偏好 (usePageSize)；換筆數時各清單自行回到第 1 頁。
 */
export function Pager({ page, pages, total, onPage, selected = 0 }: { page: number; pages: number; total: number; onPage: (p: number) => void; selected?: number }) {
  const [size, setSize] = usePageSize();
  return (
    <div className="foot">
      <label className="foot-size">
        每頁
        <select aria-label="每頁筆數" value={String(size)} onChange={(e) => setSize(PAGE_SIZES.find((s) => String(s) === e.target.value) ?? size)}>
          {PAGE_SIZES.map((s) => (
            <option key={s} value={String(s)}>
              {s}
            </option>
          ))}
        </select>
        筆
      </label>
      <span className="foot-range">{rangeText(page, size, total)}</span>
      {selected > 0 && <span className="foot-sel">已選 {selected} 筆</span>}
      <span className="foot-sp" />
      <nav className="pager" aria-label="分頁">
        <button type="button" className="pg" aria-label="上一頁" disabled={page <= 1} onClick={() => onPage(page - 1)}>
          <Icon name="prev" />
        </button>
        {pageItems(page, pages).map((p, i) =>
          p === "gap" ? (
            <span key={`gap-${i}`} className="pg-gap" aria-hidden="true">
              …
            </span>
          ) : (
            <button key={p} type="button" className={p === page ? "pg on" : "pg"} aria-label={`第 ${p} 頁`} aria-current={p === page ? "page" : undefined} onClick={() => onPage(p)}>
              {p}
            </button>
          ),
        )}
        <button type="button" className="pg" aria-label="下一頁" disabled={page >= pages} onClick={() => onPage(page + 1)}>
          <Icon name="next" />
        </button>
      </nav>
    </div>
  );
}

/** 骨架列 (第一次載入)：寬度由 CSS 依欄位位置變化 */
export function SkeletonRows({ cols, rows = 8 }: { cols: number; rows?: number }) {
  return (
    <>
      {Array.from({ length: rows }, (_, r) => (
        <tr key={r} className="skel-row">
          {Array.from({ length: cols }, (_, c) => (
            <td key={c}>
              {/* 第一格給螢幕閱讀器「載入中」，其餘只是外觀 */}
              {r === 0 && c === 0 && <span className="sr-only">載入中</span>}
              <span className="skel" aria-hidden="true" />
            </td>
          ))}
        </tr>
      ))}
    </>
  );
}

/** 沒有資料的列；loading (還沒有資料) 時改顯示骨架 */
export function Empty({ cols, loading }: { cols: number; loading: boolean }) {
  if (loading) return <SkeletonRows cols={cols} />;
  return (
    <tr>
      <td colSpan={cols} className="empty">
        沒有資料
      </td>
    </tr>
  );
}

/** 原生 <dialog> (showModal)：Esc 與取消會呼叫 onClose */
export function Dialog({ open, title, onClose, children }: { open: boolean; title: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) d.showModal();
    if (!open && d.open) d.close();
  }, [open]);
  return (
    <dialog ref={ref} className="dialog" aria-label={title} onClose={onClose}>
      {open && (
        <>
          <div className="dialog-h">
            <h2>{title}</h2>
            <button type="button" className="icon-btn" aria-label="關閉" onClick={onClose}>
              <Icon name="x" />
            </button>
          </div>
          {children}
        </>
      )}
    </dialog>
  );
}

/** 確認對話框：`message` 不為 null 時開啟；只有按「確認」才呼叫 onConfirm (取消、Esc、關閉都不會) */
export function Confirm({ message, title, confirmLabel, onConfirm, onCancel, danger = false }: { message: string | null; title: string; confirmLabel: string; onConfirm: () => void; onCancel: () => void; danger?: boolean }) {
  return (
    <Dialog open={message !== null} title={title} onClose={onCancel}>
      <p className="dialog-msg">
        <Txt value={message} />
      </p>
      <div className="dialog-f">
        <Btn primary={!danger} className={danger ? "danger" : undefined} onClick={onConfirm}>
          {confirmLabel}
        </Btn>
        <button type="button" className="btn" onClick={onCancel} autoFocus>
          取消
        </button>
      </div>
    </Dialog>
  );
}

export function Field({ label, error, children }: { label: string; error?: string | null; children: ReactNode }) {
  return (
    <div className="field">
      <label className="field-c">
        <span className="field-l">{label}</span>
        {children}
      </label>
      {error && (
        <span className="field-e" role="alert">
          <Txt value={error} />
        </span>
      )}
    </div>
  );
}

/** 右側面板 */
export function Blade({ title, sub, onClose, children }: { title: ReactNode; sub?: ReactNode; onClose: () => void; children: ReactNode }) {
  return (
    <aside className="blade" aria-label="詳細">
      <div className="blade-h">
        <h2>{title}</h2>
        <button type="button" className="icon-btn" aria-label="關閉" onClick={onClose}>
          <Icon name="x" />
        </button>
      </div>
      {sub && <div className="blade-sub">{sub}</div>}
      {children}
    </aside>
  );
}
