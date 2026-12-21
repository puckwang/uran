// 下拉選單 (頂列的主題、使用者)：按鈕 + role="menu" 的浮層。
// 鍵盤：開啟時焦點移到第一個 (或已勾選的) 項目；↑↓ Home End 移動；Esc 關閉並回到按鈕；Tab 關閉。點外面關閉。

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

export interface MenuApi {
  /** 關閉選單；focus 為 true 時焦點回到按鈕 */
  close: (focus?: boolean) => void;
}

export function Menu({
  label,
  buttonClass,
  button,
  title,
  disabled = false,
  children,
}: {
  /** 按鈕的 aria-label (同時是選單的名稱) */
  label: string;
  buttonClass: string;
  button: ReactNode;
  title?: string;
  disabled?: boolean;
  children: (api: MenuApi) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const wrap = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);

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
        setOpen(true);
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
    <div className="menu-wrap" ref={wrap} onKeyDown={onKey}>
      <button ref={btn} type="button" className={buttonClass} aria-label={label} title={title} aria-haspopup="menu" aria-expanded={open} disabled={disabled} onClick={() => setOpen((o) => !o)}>
        {button}
      </button>
      {open && (
        <div ref={menu} className="menu" role="menu" aria-label={label}>
          {children({ close })}
        </div>
      )}
    </div>
  );
}
