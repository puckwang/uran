// 對話的輸入框 (同 Claude 網頁版)：Enter 送出、Shift+Enter 換行 (輸入法組字中的 Enter 不送出)；
// 送出後離開輸入框；高度隨內容增加 (最多 MAX_ROWS 行，自動折行的也算；CSS 的 field-sizing，不支援時只算換行)；下方左側放加入檔案與 Agent 等標籤，右側為送出按鈕 (執行中且沒有要送的內容時是停止)。
// 檔案可以選、貼上或拖進來；⌘Enter (Ctrl+Enter) 立即送出。

import { useEffect, useLayoutEffect, useRef, useState, type DragEvent, type FormEvent, type KeyboardEvent, type ReactNode } from "react";
import type { Attachment } from "../lib/attachments";
import { imageSize } from "../lib/chatImages";
import { macPath } from "../lib/filePath";
import type { SlashPart } from "../lib/slash";
import { useHost } from "../lib/hosts";
import { clean } from "../lib/text";
import { Icon } from "./Icon";
import { Spinner, Txt } from "./ui";

const MAX_ROWS = 10;
/** 送出後多久才能變成停止 */
const STOP_AFTER_MS = 1000;

/** 行數 (至少 1、最多 MAX_ROWS) */
export const composerRows = (text: string): number => Math.min(MAX_ROWS, Math.max(1, text.split("\n").length));

/** Enter 是否送出：沒有 Shift、不在輸入法組字中 (keyCode 229 為部分瀏覽器組字中的 Enter) */
export const sendsOnEnter = (e: Pick<KeyboardEvent, "key" | "shiftKey" | "nativeEvent"> & { keyCode?: number }): boolean =>
  e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && e.keyCode !== 229;

/** 立即送出的快捷鍵：Mac 是 ⌘Enter，其他是 Ctrl+Enter (兩個都收) */
export const NOW_KEY = /Mac|iPhone|iPad/.test(globalThis.navigator?.platform ?? "") ? "⌘Enter" : "Ctrl+Enter";
/** 沒有實體鍵盤：不提快捷鍵 */
export const isTouch = (): boolean => globalThis.matchMedia?.("(pointer: coarse)").matches ?? false;

const hasFiles = (d: DataTransfer | null): boolean => d?.types.includes("Files") ?? false;

/** 附加的檔案 (lib/attachments) */
export interface ComposerFiles {
  list: readonly Attachment[];
  onAdd: (files: File[]) => void;
  onRemove: (a: Attachment) => void;
}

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
  files,
  caret,
  marks,
  stop,
  above,
  send,
}: {
  /** 上方還有要一起送的內容：送出按鈕寫的文字，不打字也能送 */
  send?: string;
  /** 文字上方 (例：正在回覆的那一則) */
  above?: ReactNode;
  value: string;
  onChange: (v: string) => void;
  /** `now`：按 ⌘Enter、Ctrl+Enter 送出 */
  onSubmit: (now: boolean) => void;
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
  files?: ComposerFiles;
  /** 游標：移動時回報；`want` 換成新的物件時移到那裡 (從選單插入文字之後) */
  caret?: { onMove: (at: number) => void; want: { at: number } | null };
  /** `value` 切成的幾段：會用到的 Skill 在輸入框裡標出來 */
  marks?: readonly SlashPart[];
  /** 執行中：沒有要送的內容時，送出的位置是停止 */
  stop?: { onStop: () => void; busy: boolean; /** 其他動作還在送出：這時按了不會送 */ disabled: boolean };
}) {
  const area = useRef<HTMLTextAreaElement>(null);
  /** 按過幾次送出 (同樣的錯誤再出現時也移回輸入框) */
  const [tries, setTries] = useState(0);
  // autoFocus：變成可輸入時才 focus (例：Agent 清單讀到之前是停用的)
  useEffect(() => {
    if (autoFocus !== undefined && autoFocus !== false && !disabled) area.current?.focus();
  }, [autoFocus, disabled]);
  // 送出 (按鈕或 Enter)：空白時不送；送出後離開輸入框 (觸控裝置收起鍵盤)，有錯誤時由下面的 effect 移回來
  const empty = value.trim() === "" && (files?.list.length ?? 0) === 0 && send === undefined;
  const submit = (now = false) => {
    if (disabled || busy || empty) return;
    area.current?.blur();
    setTries((n) => n + 1);
    setJustSent(true);
    onSubmit(now);
  };
  // 剛送出時同一個位置先不變成停止：連點兩下不會停掉剛開始的回合
  const [justSent, setJustSent] = useState(false);
  useEffect(() => {
    if (!justSent) return;
    const id = window.setTimeout(() => setJustSent(false), STOP_AFTER_MS);
    return () => window.clearTimeout(id);
  }, [justSent, tries]);
  const stops = stop !== undefined && !busy && (disabled || (empty && !justSent));
  useEffect(() => {
    if (tries > 0 && error) area.current?.focus();
  }, [error, tries]);
  useEffect(() => {
    if (failed > 0) area.current?.focus();
  }, [failed]);
  // 檔案掉在輸入框外面時，瀏覽器會離開這一頁去開它
  useEffect(() => {
    if (!files) return;
    const stop = (e: globalThis.DragEvent) => hasFiles(e.dataTransfer) && e.preventDefault();
    window.addEventListener("dragover", stop);
    window.addEventListener("drop", stop);
    return () => {
      window.removeEventListener("dragover", stop);
      window.removeEventListener("drop", stop);
    };
  }, [files !== undefined]);
  const want = caret?.want ?? null;
  useLayoutEffect(() => {
    if (want === null) return;
    area.current?.focus();
    area.current?.setSelectionRange(want.at, want.at);
  }, [want]);
  // 標示畫在輸入框後面：寬度 (扣掉捲軸) 與捲動位置跟著輸入框
  const behind = useRef<HTMLDivElement>(null);
  const align = () => {
    if (!behind.current || !area.current) return;
    behind.current.style.width = `${area.current.clientWidth}px`;
    behind.current.scrollTop = area.current.scrollTop;
  };
  useLayoutEffect(align);
  const marked = marks !== undefined;
  useEffect(() => {
    if (!marked || !area.current) return;
    const seen = new ResizeObserver(align);
    seen.observe(area.current);
    return () => seen.disconnect();
  }, [marked]);
  const picker = useRef<HTMLInputElement>(null);
  // 其他主機的對話：Mac 上的路徑那台讀不到
  const host = useHost();
  const far = host === null ? null : macPath(value);
  /** 選了檔案後要換成檔名的路徑 */
  const swap = useRef<{ text: string; name: string } | null>(null);
  const [over, setOver] = useState(false);
  const locked = disabled || busy;
  const add = (list: FileList | null | undefined) => {
    if (!files || locked || !list || list.length === 0) return;
    files.onAdd([...list]);
    area.current?.focus();
  };
  const drop = files && {
    onDragOver: (e: DragEvent) => hasFiles(e.dataTransfer) && !locked && (e.preventDefault(), setOver(true)),
    onDragLeave: (e: DragEvent) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setOver(false),
    onDrop: (e: DragEvent) => {
      setOver(false);
      if (hasFiles(e.dataTransfer)) (e.preventDefault(), add(e.dataTransfer.files));
    },
  };
  return (
    <>
    {far !== null && (
      <div className="cmp-far" role="status">
        <span>
          {clean(far.name)} 在這台 Mac，主機 {host} 的 Agent 讀不到
        </span>
        {files && (
          <button
            type="button"
            className="btn sm"
            disabled={locked}
            onClick={() => {
              swap.current = far;
              picker.current?.click();
            }}
          >
            改成附加檔案
          </button>
        )}
      </div>
    )}
    <form {...drop} className={`cmp${disabled ? " off" : ""}${over ? " over" : ""}`} onSubmit={(e: FormEvent) => (e.preventDefault(), submit())} noValidate onClick={(e) => e.target === e.currentTarget && area.current?.focus()}>
      {menu?.list}
      {above}
      {files && files.list.length > 0 && (
        <ul className="cmp-files" aria-label="要附加的檔案">
          {files.list.map((f) => (
            <li key={f.key} className="cmp-file">
              {f.preview !== null ? <img src={f.preview} alt="" /> : <Icon name="doc" size={16} />}
              <span className="cmp-file-t">
                <span className="cmp-file-n" title={clean(f.name)}>
                  {clean(f.name)}
                </span>
                <span className="dim">{f.progress === null ? imageSize(f.file.size) : `上傳中 ${Math.round(f.progress * 100)}%`}</span>
              </span>
              <button type="button" className="icon-btn sm" aria-label={`移除 ${clean(f.name)}`} title="移除" onClick={() => files.onRemove(f)}>
                <Icon name="x" size={14} />
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="cmp-text">
      {marks !== undefined && (
        <div ref={behind} className="cmp-marks" aria-hidden="true">
          {marks.map((p, i) => (typeof p === "string" ? p : <mark key={i}>{p.skill}</mark>))}
          {/* 結尾的換行也要佔一行 */}
          {"\u200b"}
        </div>
      )}
      <textarea
        ref={area}
        onScroll={align}
        {...menu?.aria}
        name="text"
        rows={composerRows(value)}
        aria-label={label}
        placeholder={placeholder}
        disabled={disabled}
        // 上傳中要送出的文字已經定了
        readOnly={files?.list.some((f) => f.progress !== null)}
        value={value}
        aria-invalid={error ? true : undefined}
        onChange={(e) => (caret?.onMove(e.target.selectionStart), onChange(e.target.value))}
        onSelect={caret && ((e) => caret.onMove(e.currentTarget.selectionStart))}
        onPaste={(e) => {
          // 從網頁或試算表複製的文字也可能帶一張圖：有文字時照貼文字
          if (!hasFiles(e.clipboardData) || e.clipboardData.types.includes("text/plain")) return;
          e.preventDefault();
          add(e.clipboardData.files);
        }}
        onKeyDown={(e) => {
          if (menu?.onKey(e)) {
            e.preventDefault();
          } else if (sendsOnEnter(e)) {
            e.preventDefault();
            submit(e.metaKey || e.ctrlKey);
          }
        }}
      />
      </div>
      <div className="cmp-bar">
        {files && (
          <>
            <input
              ref={picker}
              type="file"
              multiple
              hidden
              onChange={(e) => {
                const was = swap.current;
                swap.current = null;
                if (was !== null && e.target.files?.length) onChange(value.replace(was.text, () => was.name));
                add(e.target.files);
                // 移除後可以再選同一個檔案
                e.target.value = "";
              }}
            />
            <button type="button" className="icon-btn cmp-add" aria-label="加入檔案" title="加入檔案 (也可以貼上或拖進來)" disabled={locked} onClick={() => ((swap.current = null), picker.current?.click())}>
              <Icon name="add" size={16} />
            </button>
          </>
        )}
        <div className="cmp-tools">{tools}</div>
        {stops ? (
          <button
            key="stop"
            type="button"
            className="cmp-send cmp-stop"
            aria-label="停止"
            title="停止這個回合"
            disabled={stop.disabled}
            onClick={() => {
              // 停下來後這顆變回送出：焦點先移到輸入框 (觸控不移，免得跳出鍵盤)
              if (!isTouch()) area.current?.focus();
              stop.onStop();
            }}
          >
            {stop.busy ? <Spinner size={16} /> : <Icon name="stop" size={16} />}
          </button>
        ) : (
          <button key="send" type="submit" className={send === undefined ? "cmp-send" : "cmp-send say"} aria-label={send ?? "送出"} title="送出 (Enter)" disabled={disabled || busy || empty}>
            {send}
            {busy ? <Spinner size={16} /> : <Icon name="plane" size={18} />}
          </button>
        )}
      </div>
      {error && (
        <span className="field-e cmp-e" role="alert">
          <Txt value={error} />
        </span>
      )}
    </form>
    </>
  );
}
