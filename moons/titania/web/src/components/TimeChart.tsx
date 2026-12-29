// 時間圖表共用：看每一格的數值 (滑鼠移過、手機點或左右滑、鍵盤左右鍵) 與時間軸。
// CSP 不允許 style 屬性：選取的位置以 SVG 屬性畫，提示的位置寫在 :root 的 CSS 變數 (同 TipLayer)。

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { setRootVar } from "../lib/rootVars";
import { nearest, tickBox, timeTicks } from "../lib/timeAxis";
import { placeTip } from "./TipLayer";

/** 圖的寬度跟著容器 (viewBox 的 1 單位就是 1px)：窄螢幕的文字不會跟著縮小 */
export function useWidth(min = 240): [(el: SVGSVGElement | null) => (() => void) | undefined, number] {
  const [w, setW] = useState(960);
  const attach = useCallback(
    (el: SVGSVGElement | null) => {
      if (!el) return;
      const measure = () => setW(Math.max(min, Math.round(el.getBoundingClientRect().width)));
      measure();
      const ro = new ResizeObserver(measure);
      ro.observe(el);
      return () => ro.disconnect();
    },
    [min],
  );
  return [attach, w];
}

export interface ChartTip {
  title: string;
  /** cls：圖例的顏色；沒有時只有文字 */
  rows: readonly { label: string; value: string; cls?: string }[];
}

const tipText = (t: ChartTip) => [t.title, ...t.rows.map((r) => `${r.label} ${r.value}`.trim())].join("、");

/** 同時只顯示一個：開啟時收起別的圖的 */
let close: (() => void) | null = null;

/**
 * 包住一張圖，選取其中一格並顯示數值。
 * label：圖的名稱與摘要 (slider 裡的 aria-label 輔助技術讀不到，摘要要寫在這裡)
 * at：第 i 格中心的 x (寬 w px 時)，由小到大；band：一格的寬度 (長條)，沒有時畫一條線 (折線)
 */
export function ChartProbe({ label, n, at, band, tip, children }: { label: string; n: number; at: (i: number, w: number) => number; band?: (w: number) => number; tip: (i: number) => ChartTip; children: ReactNode }) {
  const [svg, W] = useWidth(1);
  const box = useRef<HTMLDivElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const [picked, setPicked] = useState<number | null>(null);
  const i = picked === null || n === 0 ? null : Math.min(picked, n - 1);
  const x = i === null ? 0 : at(i, W);
  const hide = useCallback(() => setPicked(null), []);
  const pick = (to: number | null) => {
    if (to !== null && close !== hide) {
      close?.();
      close = hide;
    }
    setPicked(to);
  };
  const point = (e: PointerEvent) => {
    const r = e.currentTarget.getBoundingClientRect();
    if (r.width > 0) pick(nearest(Array.from({ length: n }, (_, k) => at(k, r.width)), e.clientX - r.left));
  };
  const place = useCallback(() => {
    const el = pop.current;
    const r = box.current?.getBoundingClientRect();
    if (!el || !r) return;
    const view = { w: document.documentElement.clientWidth, h: document.documentElement.clientHeight };
    if (r.bottom <= 0 || r.top >= view.h) return hide();
    const p = placeTip({ left: r.left + x, right: r.left + x, top: r.top, bottom: r.bottom }, { w: el.offsetWidth, h: el.offsetHeight }, view);
    setRootVar("--ct-x", p.x);
    setRootVar("--ct-y", p.y);
  }, [x, hide]);
  const open = i !== null;
  useLayoutEffect(() => {
    if (open) pop.current?.showPopover?.();
  }, [open]);
  // 內容或位置變了 (每次繪製)：重新擺
  useLayoutEffect(() => {
    if (open) place();
  });
  useEffect(() => {
    if (!open) return;
    const key = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // 只收提示：不讓同一個 Esc 關閉所在的對話框、側邊面板
      e.preventDefault();
      hide();
    };
    const outside = (e: globalThis.PointerEvent) => {
      if (!(e.target instanceof Node && box.current?.contains(e.target))) hide();
    };
    // capture：比側邊面板的 Esc 先處理 (它的 listener 較早註冊)
    document.addEventListener("keydown", key, true);
    document.addEventListener("pointerdown", outside);
    window.addEventListener("scroll", place, true);
    window.addEventListener("resize", hide);
    return () => {
      document.removeEventListener("keydown", key, true);
      document.removeEventListener("pointerdown", outside);
      window.removeEventListener("scroll", place, true);
      window.removeEventListener("resize", hide);
    };
  }, [open, place, hide]);
  const onKey = (e: KeyboardEvent) => {
    // Alt、Cmd 加方向鍵是瀏覽器的上一頁、下一頁
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const now = i ?? n - 1;
    const to = e.key === "ArrowLeft" ? (i === null ? now : now - 1) : e.key === "ArrowRight" ? now + 1 : e.key === "Home" ? 0 : e.key === "End" ? n - 1 : null;
    if (to === null) return;
    e.preventDefault();
    e.stopPropagation();
    pick(Math.max(0, Math.min(n - 1, to)));
  };
  if (n === 0) return <div className="ct">{children}</div>;
  const t = i === null ? null : tip(i);
  const w = band?.(W);
  return (
    <div
      ref={box}
      className="ct"
      role="slider"
      tabIndex={0}
      aria-label={`${label}，左右鍵看每一格`}
      aria-valuemin={1}
      aria-valuemax={n}
      aria-valuenow={(i ?? n - 1) + 1}
      aria-valuetext={tipText(t ?? tip(n - 1))}
      onPointerDown={point}
      onPointerMove={point}
      // 手指放開後留著，點別處才收起
      onPointerLeave={(e) => e.pointerType === "mouse" && hide()}
      onFocus={(e) => e.currentTarget.matches(":focus-visible") && i === null && pick(n - 1)}
      onBlur={hide}
      onKeyDown={onKey}
    >
      {children}
      <svg ref={svg} className="ct-at" viewBox={`0 0 ${W} 100`} preserveAspectRatio="none" aria-hidden="true">
        {open && (w === undefined ? <line x1={x} x2={x} y1={0} y2={100} /> : <rect x={x - Math.max(w, 2) / 2} y={0} width={Math.max(w, 2)} height={100} />)}
      </svg>
      {t && (
        <div ref={pop} popover="manual" className="ct-tip" aria-hidden="true">
          <b>{t.title}</b>
          {t.rows.map((r, k) => (
            <span key={k} className="ct-row">
              {r.cls && <i className={r.cls} />}
              <span>{r.label}</span>
              <b className="num">{r.value}</b>
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

/** 時間軸：放在圖的正下方，左右與圖對齊 */
export function TimeAxis({ from, to }: { from: number; to: number }) {
  const [svg, W] = useWidth(1);
  const ticks = useMemo(() => timeTicks(from, to, W), [from, to, W]);
  const x = (ms: number) => (to > from ? ((ms - from) / (to - from)) * W : 0);
  return (
    <svg ref={svg} className="ct-axis" viewBox={`0 0 ${W} 18`} height={18} aria-hidden="true">
      {ticks.map((t) => (
        <TickText key={t.ms} x={x(t.ms)} y={15} min={0} max={W} label={t.label} mark />
      ))}
    </svg>
  );
}

/** 刻度的文字：置中，靠邊時改為對齊邊緣，不超出圖。mark：上方畫一小段刻度線 */
export function TickText({ x, y, min, max, label, mark = false }: { x: number; y: number; min: number; max: number; label: string; mark?: boolean }) {
  const at = tickBox(x, label, min, max);
  return (
    <>
      {mark && <line x1={x} x2={x} y1={0} y2={4} />}
      {label !== "" && (
        <text x={at.x} y={y} textAnchor={at.anchor}>
          {label}
        </text>
      )}
    </>
  );
}
