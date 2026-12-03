// 自製下拉 (WAI-ARIA APG 的 select-only combobox)：與輸入框同寬同邊框、32px；
// 展開為浮動卡片 (listbox)，目前的值有底色與勾號。上下鍵移動、Enter 選取、Esc 關閉；點外面關閉。
// 篩選列用 `prefix` 在框內顯示標籤 (例如「狀態」)。

import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { selectKey } from "../lib/select";
import { Icon } from "./Icon";

export interface SelectOption<V> {
  value: V;
  label: string;
}

export function Select<V extends string | number>({
  value,
  options,
  onChange,
  label,
  prefix,
  disabled = false,
  className,
  name,
}: {
  value: V;
  options: readonly SelectOption<V>[];
  onChange: (v: V) => void;
  /** 無障礙名稱 (畫面上的標籤以 aria-labelledby 或 prefix 提供時也可省略) */
  label?: string;
  /** 框內左側的標籤 (篩選列) */
  prefix?: string;
  disabled?: boolean;
  className?: string;
  name?: string;
}) {
  const id = useId();
  const listId = `${id}-list`;
  const optId = (i: number) => `${id}-opt-${i}`;
  const selected = options.findIndex((o) => o.value === value);
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(Math.max(selected, 0));
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);

  // 點外面關閉
  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [open]);

  // 反白的選項保持在可見範圍
  useEffect(() => {
    if (!open) return;
    const el = list.current?.querySelector<HTMLElement>(`[data-i="${active}"]`);
    el?.scrollIntoView({ block: "nearest" });
  }, [open, active]);

  const pick = (i: number) => {
    const o = options[i];
    setOpen(false);
    if (o && o.value !== value) onChange(o.value);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    const r = selectKey({ open, active, selected, count: options.length }, e.key, options.map((o) => o.label));
    switch (r.kind) {
      case "none":
        return;
      case "open":
        setActive(r.active);
        setOpen(true);
        break;
      case "move":
        setActive(r.active);
        break;
      case "pick":
        pick(r.index);
        if (!r.prevent) return;
        break;
      case "close":
        setOpen(false);
        break;
    }
    e.preventDefault();
    e.stopPropagation();
  };

  const current = options[selected];
  return (
    <div ref={root} className={["sel", open ? "open" : "", className ?? ""].filter(Boolean).join(" ")}>
      <button
        ref={button}
        type="button"
        role="combobox"
        name={name}
        className="sel-btn"
        aria-label={label ?? prefix}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        aria-activedescendant={open ? optId(active) : undefined}
        disabled={disabled}
        onClick={() => {
          setActive(Math.max(selected, 0));
          setOpen((o) => !o);
        }}
        onKeyDown={onKeyDown}
        onBlur={(e) => {
          if (!root.current?.contains(e.relatedTarget as Node | null)) setOpen(false);
        }}
      >
        {prefix && <span className="sel-pre">{prefix}</span>}
        <span className="sel-v">{current?.label ?? ""}</span>
        <Icon name="down" />
      </button>
      <ul ref={list} id={listId} role="listbox" className="sel-pop" aria-label={label ?? prefix} hidden={!open} tabIndex={-1}>
        {options.map((o, i) => (
          <li
            key={String(o.value)}
            id={optId(i)}
            data-i={i}
            role="option"
            aria-selected={i === selected}
            className={[i === selected ? "on" : "", i === active ? "act" : ""].filter(Boolean).join(" ") || undefined}
            onPointerEnter={() => setActive(i)}
            // 按下時不讓按鈕失焦 (失焦會先關閉)
            onPointerDown={(e) => e.preventDefault()}
            onClick={() => {
              pick(i);
              button.current?.focus();
            }}
          >
            <span>{o.label}</span>
            {i === selected && <Icon name="check" />}
          </li>
        ))}
      </ul>
    </div>
  );
}
