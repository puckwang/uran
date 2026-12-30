// 自製下拉 (WAI-ARIA APG 的 select-only combobox)：與輸入框同寬同邊框、32px；
// 展開為浮動卡片 (listbox)，目前的值有底色與勾號。上下鍵移動、Enter 選取、Esc 關閉；點外面關閉。
// 篩選列用 `prefix` 在框內顯示標籤 (例如「狀態」)。
// 浮動卡片固定定位 (位置寫在 :root 的 CSS 變數，不產生 style 屬性)：在可捲動的容器 (對話框的內容) 內
// 不撐大捲動範圍；下方放不下時往上開。捲動或改變視窗大小時跟著按鈕移動。

import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { setRootVar } from "../lib/rootVars";
import { selectKey } from "../lib/select";
import { Icon, type IconName } from "./Icon";

/** 選項高 32px、卡片上下 padding 與邊框 10px、與按鈕的距離 4px、與視窗邊緣 8px */
const ROW = 32;
const CHROME = 10;
const GAP = 4;
const EDGE = 8;
const MAX = 280;
/** 卡片的最小寬度 (同 ui.css 的 .sel-pop min-width) */
const MIN_W = 120;

/** 浮動卡片的位置：預設在按鈕下方；下方放不下且上方較寬時往上開；高度限制在可用空間內；
 *  水平方向不超出視窗 (窄按鈕靠右時卡片以最小寬度往左移) */
export function popPlace(
  btn: { left: number; top: number; bottom: number; width: number },
  count: number,
  viewH: number,
  viewW: number,
): { x: number; y: number; w: number; max: number } {
  const x = Math.max(Math.min(btn.left, viewW - EDGE - Math.max(btn.width, MIN_W)), Math.min(btn.left, EDGE));
  const want = Math.min(MAX, count * ROW + CHROME);
  const below = viewH - btn.bottom - GAP - EDGE;
  const above = btn.top - GAP - EDGE;
  if (below < want && above > below) {
    const max = Math.max(ROW + CHROME, Math.min(want, above));
    return { x, y: btn.top - GAP - max, w: btn.width, max };
  }
  return { x, y: btn.bottom + GAP, w: btn.width, max: Math.max(ROW + CHROME, Math.min(want, below)) };
}

export interface SelectOption<V> {
  value: V;
  label: string;
  /** 文字前的圖示與它的說明 */
  icon?: IconName;
  note?: string;
  /** 有問題的選項：文字後加 `!`，滑鼠移上去看原因 */
  bad?: string;
  disabled?: boolean;
}

/** 文字後的 `!`；原因由外層的 data-tip 顯示 */
export const BadMark = ({ text }: { text: string }) => (
  <>
    <span className="tipb bad" aria-hidden="true">
      !
    </span>
    <span className="sr-only">，{text}</span>
  </>
);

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

  // 浮動卡片的位置 (同時只有一個下拉開啟)；捲動 (卡片本身以外) 或改變視窗大小時跟著按鈕移動
  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      if (!button.current) return;
      const p = popPlace(
        button.current.getBoundingClientRect(),
        options.length,
        document.documentElement.clientHeight,
        document.documentElement.clientWidth,
      );
      setRootVar("--sel-x", p.x);
      setRootVar("--sel-y", p.y);
      setRootVar("--sel-w", p.w);
      setRootVar("--sel-max", p.max);
    };
    place();
    const onScroll = (e: Event) => {
      if (e.target !== list.current) place();
    };
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", place);
    return () => {
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", place);
    };
  }, [open, options.length]);

  // 反白的選項保持在可見範圍
  useEffect(() => {
    if (!open) return;
    // 只捲動卡片本身 (scrollIntoView 會連頁面一起捲動，觸發收起)
    const ul = list.current;
    const el = ul?.querySelector<HTMLElement>(`[data-i="${active}"]`);
    if (!ul || !el) return;
    if (el.offsetTop < ul.scrollTop) ul.scrollTop = el.offsetTop;
    else if (el.offsetTop + el.offsetHeight > ul.scrollTop + ul.clientHeight) ul.scrollTop = el.offsetTop + el.offsetHeight - ul.clientHeight;
  }, [open, active]);

  const pick = (i: number) => {
    const o = options[i];
    if (o?.disabled) return;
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
        {current?.icon && <span className="sel-ic" title={current.note}><Icon name={current.icon} size={14} /></span>}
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
            aria-disabled={o.disabled || undefined}
            data-tip={o.bad}
            className={[i === selected ? "on" : "", i === active ? "act" : "", o.disabled ? "no" : "", o.bad ? "host-down" : ""].filter(Boolean).join(" ") || undefined}
            onPointerEnter={() => setActive(i)}
            // 按下時不讓按鈕失焦 (失焦會先關閉)
            onPointerDown={(e) => e.preventDefault()}
            onClick={() => {
              pick(i);
              button.current?.focus();
            }}
          >
            <span className="sel-o" title={o.bad ? undefined : o.note}>
              {o.icon && <Icon name={o.icon} size={14} />}
              {o.label}
              {o.note && <span className="sr-only">，{o.note}</span>}
              {o.bad && <BadMark text={o.bad} />}
            </span>
            {i === selected && <Icon name="check" />}
          </li>
        ))}
      </ul>
    </div>
  );
}
