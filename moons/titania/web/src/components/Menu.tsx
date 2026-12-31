// 下拉選單 (頂列的主題、使用者)：按鈕 + role="menu" 的浮層。
// 鍵盤：開啟時焦點移到第一個 (或已勾選的) 項目；↑↓ Home End 移動；Esc 關閉並回到按鈕；Tab 關閉。點外面關閉。

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useInert } from "./ui";

export interface MenuApi {
  /** 關閉選單；focus (預設) 時焦點回到按鈕：項目開對話框時也要，關閉後焦點才回得來 */
  close: (focus?: boolean) => void;
}

export function Menu({
  label,
  buttonClass,
  button,
  title,
  disabled = false,
  panel = false,
  children,
}: {
  /** 按鈕的 aria-label (同時是選單的名稱) */
  label: string;
  buttonClass: string;
  button: ReactNode;
  title?: string;
  disabled?: boolean;
  /** 內容不只是選項 (可捲動的文字、錯誤與重試)：role="dialog"，焦點在面板，用 Tab 移動，移到外面時關閉 */
  panel?: boolean;
  children: (api: MenuApi) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  // disabled 是操作進行中：按鈕留著焦點
  const { inert, props } = useInert(disabled);
  const btn = props.ref;

  const close = useCallback((focus = true) => {
    setOpen(false);
    if (focus) btn.current?.focus();
  }, []);

  const items = () => Array.from(menu.current?.querySelectorAll<HTMLElement>('[role^="menuitem"]:not(:disabled)') ?? []);

  // 開啟時：下方放不下而上方較寬時往上展開 (例如左側清單的最後幾列)，再把焦點移到已勾選的項目或第一個。
  // 先量再移焦點：焦點會捲動清單 (直接改 class，避免多一次 render 時焦點先捲到下方)
  useLayoutEffect(() => {
    if (!open || !menu.current || !wrap.current) return;
    const w = wrap.current.getBoundingClientRect();
    const below = window.innerHeight - w.bottom;
    menu.current.classList.toggle("up", menu.current.offsetHeight + 8 > below && w.top > below);
    // 靠右的按鈕往右展開時不超出畫面 (手機)
    const over = menu.current.getBoundingClientRect().right + 8 - document.documentElement.clientWidth;
    if (over > 0) menu.current.style.translate = `${-Math.ceil(over)}px`;
    if (panel) return menu.current.focus();
    const list = items();
    (list.find((el) => el.getAttribute("aria-checked") === "true") ?? list[0])?.focus();
  }, [open]);

  // 點外面關閉 (不搶焦點)
  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (wrap.current && e.target instanceof Node && !wrap.current.contains(e.target)) setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [open]);

  const onKey = (e: KeyboardEvent) => {
    if (!open) {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        if (!inert) setOpen(true);
      }
      return;
    }
    if (panel) {
      if (e.key === "Escape") {
        e.preventDefault();
        close(true);
      }
      return;
    }
    const list = items();
    const i = list.indexOf(document.activeElement as HTMLElement);
    const move = (n: number) => {
      e.preventDefault();
      list[(n + list.length) % list.length]?.focus();
    };
    switch (e.key) {
      case "Escape":
        e.preventDefault();
        close(true);
        break;
      case "Tab":
        close(false);
        break;
      case "ArrowDown":
        move(i + 1);
        break;
      case "ArrowUp":
        move(i < 0 ? -1 : i - 1);
        break;
      case "Home":
        move(0);
        break;
      case "End":
        move(-1);
        break;
    }
  };

  return (
    <div className="menu-wrap" ref={wrap} onKeyDown={onKey} onBlur={(e) => panel && e.relatedTarget !== null && !e.currentTarget.contains(e.relatedTarget) && close(false)}>
      <button {...props} type="button" className={buttonClass} aria-label={label} title={title} aria-haspopup={panel ? "dialog" : "menu"} aria-expanded={open} onClick={() => !inert && setOpen((o) => !o)}>
        {button}
      </button>
      {open && (
        <div ref={menu} className="menu" role={panel ? "dialog" : "menu"} tabIndex={panel ? -1 : undefined} aria-label={label}>
          {children({ close })}
        </div>
      )}
    </div>
  );
}
