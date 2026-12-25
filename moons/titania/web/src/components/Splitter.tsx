// 分割的區塊之間的分隔線：拖曳或方向鍵、Home、End 調整大小，連點兩下回到預設。大小存在這個瀏覽器。
// 大小寫在 :root 的 CSS 變數，由各區塊的 CSS 使用 (並各自限制在放得下的範圍)。

import { useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import type { SizePref } from "../lib/prefs";
import { setRootVar } from "../lib/rootVars";
import { clampSize, stepSize, type Axis, type Grow } from "../lib/split";

/** room：上層的元素裡最多放得下多大 (偏好不改，變寬後恢復)，與 CSS 的限制相同；固定的函式 */
export function Splitter({ store, name, axis = "x", grow, room: roomOf, label, controls, className }: { store: SizePref; name: `--${string}`; axis?: Axis; grow: Grow; room: (parent: HTMLElement) => number; label: string; controls?: string; className?: string }) {
  const [size, setSize] = store.use();
  const ref = useRef<HTMLDivElement>(null);
  const drag = useRef<{ from: number; size: number; now: number; room: number } | null>(null);
  const [room, setRoom] = useState(store.range.max);
  // 旁邊的區塊也可能改變大小：開始調整時再量一次
  const measure = () => {
    const r = roomOf(ref.current!.parentElement!);
    setRoom(r);
    return r;
  };
  useLayoutEffect(() => {
    const parent = ref.current?.parentElement;
    if (!parent) return;
    measure();
    const ro = new ResizeObserver(() => measure());
    ro.observe(parent);
    return () => ro.disconnect();
  }, [roomOf]);
  useLayoutEffect(() => setRootVar(name, size), [name, size]);
  const shown = Math.min(size, room);
  const at = (e: PointerEvent) => (axis === "x" ? e.clientX : e.clientY);
  const fit = (n: number, room: number) => Math.min(room, clampSize(n, store.range));
  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    const room = measure();
    const now = Math.min(size, room);
    drag.current = { from: at(e), size: now, now, room };
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    d.now = fit(d.size + grow * (at(e) - d.from), d.room);
    setRootVar(name, d.now);
  };
  const up = () => {
    const d = drag.current;
    drag.current = null;
    if (d && d.now !== d.size) setSize(d.now);
  };
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const room = measure();
    const next = stepSize(Math.min(size, room), e.key, axis, grow, store.range);
    if (next === null) return;
    e.preventDefault();
    setSize(fit(next, room));
  };
  return (
    <div
      ref={ref}
      className={["sep", axis === "y" ? "sep-y" : "", className ?? ""].filter(Boolean).join(" ")}
      role="separator"
      aria-orientation={axis === "x" ? "vertical" : "horizontal"}
      aria-label={label}
      aria-controls={controls}
      aria-valuemin={Math.min(store.range.min, room)}
      aria-valuemax={Math.min(store.range.max, room)}
      aria-valuenow={shown}
      tabIndex={0}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={up}
      onDoubleClick={() => setSize(store.range.initial)}
      onKeyDown={key}
    />
  );
}
