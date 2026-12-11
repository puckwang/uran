// CLAUDE.md、settings.json、status line 等整個檔案的編輯區：上方的 Toolbar (格式、格式整理、放大)，放大為全畫面對話框 (右上角縮小或 Esc)

import { useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { type EditorKind, formatText, jsonError } from "../lib/tidy";
import { Icon, type IconName } from "./Icon";
import { Dialog, Txt } from "./ui";

/** CLAUDE.md 為 Markdown、settings.json 為 JSON；status line 腳本不整理 */
export function editorKind(file: "memory" | "settings" | "statusline"): EditorKind {
  return file === "memory" ? "markdown" : file === "settings" ? "json" : "text";
}

const KIND_LABEL: Record<EditorKind, string> = { markdown: "Markdown", json: "JSON", text: "Shell" };

export interface FileEditorProps {
  kind: EditorKind;
  name: string;
  label: string;
  value: string;
  onChange: (v: string) => void;
  className?: string;
  rows?: number;
  disabled?: boolean;
}

/** Toolbar 的按鈕：只有 icon (aria-label 與 title 為名稱)；停用時仍可聚焦 (aria-disabled)，方向鍵才能經過 */
function ToolBtn({ icon, label, off = false, onClick }: { icon: IconName; label: string; off?: boolean; onClick: () => void }) {
  return (
    <button type="button" className="icon-btn" aria-label={label} title={label} aria-disabled={off || undefined} onClick={() => !off && onClick()}>
      <Icon name={icon} />
    </button>
  );
}

/**
 * 一個 Tab 停留點的 Toolbar：方向鍵、Home、End 在按鈕間移動 (roving tabindex)。
 * 換焦點時把 tabIndex 0 移到目前的按鈕，回到 Toolbar 時停在上次的位置。
 */
export function Toolbar({ label, children }: { label: string; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const items = () => [...(ref.current?.querySelectorAll<HTMLButtonElement>("button") ?? [])];
  const roving = (el: HTMLButtonElement | null) => {
    const all = items();
    const cur = el && all.includes(el) ? el : (all.find((b) => b.tabIndex === 0) ?? all[0]);
    for (const b of all) b.tabIndex = b === cur ? 0 : -1;
  };
  const onKey = (e: KeyboardEvent) => {
    const all = items();
    const i = all.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0 || all.length === 0) return;
    const rtl = getComputedStyle(ref.current!).direction === "rtl";
    const step: Record<string, number> = { ArrowRight: rtl ? -1 : 1, ArrowLeft: rtl ? 1 : -1 };
    const next = e.key === "Home" ? 0 : e.key === "End" ? all.length - 1 : e.key in step ? (i + step[e.key]! + all.length) % all.length : null;
    if (next === null) return;
    e.preventDefault();
    all[next]!.focus();
  };
  return (
    <div
      ref={(el) => {
        ref.current = el;
        if (el) roving(null);
      }}
      role="toolbar"
      aria-label={label}
      className="fe-bar"
      onKeyDown={onKey}
      onFocus={(e) => roving(e.target instanceof HTMLButtonElement ? e.target : null)}
    >
      {children}
    </div>
  );
}

export function FileEditor({ kind, name, label, value, onChange, className, rows, disabled = false }: FileEditorProps) {
  const [full, setFull] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const edit = (v: string) => {
    setErr(null);
    onChange(v);
  };
  const format = () => {
    const r = formatText(kind, value);
    if ("error" in r) setErr(r.error);
    else edit(r.text);
  };
  const bar = (big: boolean) => (
    <Toolbar label={`${label} 工具列`}>
      <span className="fe-kind">{KIND_LABEL[kind]}</span>
      <span className="sp" />
      {kind !== "text" && <ToolBtn icon="wand" label="格式整理" off={disabled || value.trim() === ""} onClick={format} />}
      {!big && <ToolBtn icon="expand" label={`放大編輯 ${label}`} onClick={() => setFull(true)} />}
    </Toolbar>
  );
  const area = (big: boolean) => (
    <textarea
      className={["mono", "fe-area", big ? "fe-full-area" : (className ?? "")].filter(Boolean).join(" ")}
      name={big ? undefined : name}
      aria-label={label}
      rows={big ? undefined : rows}
      value={value}
      disabled={disabled}
      spellCheck={false}
      autoCapitalize="none"
      onChange={(e) => edit(e.target.value)}
    />
  );
  // JSON 在輸入中就檢查 (格式整理的錯誤優先)
  const shown = err ?? (kind === "json" && !disabled ? jsonError(value) : null);
  const error = shown && (
    <span className="field-e" role={err ? "alert" : "status"}>
      <Txt value={shown} />
    </span>
  );
  return (
    <div className="fe">
      {bar(false)}
      {area(false)}
      {!full && error}
      <Dialog open={full} title={label} onClose={() => setFull(false)} full closeIcon="shrink" closeLabel="縮小">
        <div className="fe fe-full">
          {bar(true)}
          {area(true)}
          {error}
        </div>
      </Dialog>
    </div>
  );
}
