// 流程的畫布 (docs/web/flows.md「畫布」)：步驟、連線與執行的狀態；修改時可拖拉步驟、從圓點拉線。
// CSP 不允許 style 屬性：位置與大小一律用 SVG 的屬性。

import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import type { FlowDef, FlowEdge, FlowNode, FlowRunDetail } from "../api/types";
import { bounds, cut, END, END_W, endAt, hit, lastStep, lines, NODE_H, NODE_W, outcomeText, snap, stepLive, stepState, walked, whoText, type Point } from "../lib/flows";
import { clean } from "../lib/text";
import { Icon } from "./Icon";
import { Btn } from "./ui";

const ZOOMS = [0.4, 0.5, 0.65, 0.8, 1, 1.25, 1.5] as const;
/** 開啟時最小的比例：再小字就看不清楚 */
const READABLE = 0.8;
/** 移動超過這麼多才算拖拉 (px) */
const SLOP = 4;
/** 方向鍵每次移動多少 */
const STEP = 20;

export type Picked = { node: string } | { edge: FlowEdge } | null;

type Drag = { kind: "move" | "link"; id: string; start: Point; off: Point; at: Point; moved: boolean };

/** 小圖：新增時預覽範本的樣子 (只是示意，文字在卡片上) */
export function FlowThumb({ def }: { def: FlowDef }) {
  const a = bounds(def, 8);
  const end = endAt(def);
  return (
    <svg className="fl-thumb" viewBox={`${a.x} ${a.y} ${a.w} ${a.h}`} aria-hidden="true">
      {lines(def).map((l, i) => (
        <path key={i} d={l.d} className="fl-line" />
      ))}
      <rect x={end.x} y={end.y} width={END_W} height={END_W / 2} rx={END_W / 4} className="fl-thumb-end" />
      {def.nodes.map((n) => (
        <rect key={n.id} x={n.x} y={n.y} width={NODE_W} height={NODE_H} rx={10} className="fl-thumb-n" />
      ))}
    </svg>
  );
}

export function FlowCanvas({ def, run, picked, onPick, onMove, onLink }: { def: FlowDef; run?: FlowRunDetail; picked: Picked; onPick: (p: Picked) => void; onMove?: (id: string, at: Point) => void; onLink?: (from: string, to: string) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const svg = useRef<SVGSVGElement>(null);
  const arrow = useId();
  const [zoom, setZoom] = useState(1);
  const [drag, setDrag] = useState<Drag | null>(null);
  const edit = onMove !== undefined;
  // 拖拉中畫布的大小不變 (依放開前的位置)：不會邊拖邊捲
  const area = bounds(def, edit ? 60 : 32);
  const shown = drag?.kind === "move" && drag.moved ? { ...def, nodes: def.nodes.map((n) => (n.id === drag.id ? { ...n, ...drag.at } : n)) } : def;

  const fit = useCallback(
    (least: number) => {
      const el = box.current;
      if (!el || el.clientWidth === 0) return;
      const want = Math.min(el.clientWidth / area.w, el.clientHeight / area.h);
      setZoom(Math.max(least, ZOOMS.filter((z) => z <= Math.min(1, want)).at(-1) ?? ZOOMS[0]));
    },
    [area.w, area.h],
  );
  // 只在開啟時：之後的大小由使用者決定。放不下時用捲的，不縮到看不清楚
  const first = useRef(fit);
  useEffect(() => first.current(READABLE), []);
  // 選取的步驟 (含需要你的那一步) 捲進畫面
  const seen = picked && "node" in picked ? picked.node : null;
  const chosen = seen === null ? undefined : def.nodes.find((n) => n.id === seen);
  const spot = useRef<Point | null>(null);
  spot.current = chosen ? { x: chosen.x - area.x, y: chosen.y - area.y } : null;
  useEffect(() => {
    const el = box.current;
    const at = spot.current;
    if (!el || !at) return;
    const x = at.x * zoom;
    const y = at.y * zoom;
    if (x < el.scrollLeft || x + NODE_W * zoom > el.scrollLeft + el.clientWidth) el.scrollLeft = x - (el.clientWidth - NODE_W * zoom) / 2;
    if (y < el.scrollTop || y + NODE_H * zoom > el.scrollTop + el.clientHeight) el.scrollTop = y - (el.clientHeight - NODE_H * zoom) / 2;
  }, [seen, zoom]);
  const step = (by: 1 | -1) => setZoom((z) => ZOOMS[Math.max(0, Math.min(ZOOMS.length - 1, ZOOMS.indexOf(z as (typeof ZOOMS)[number]) + by))]!);

  const point = (e: PointerEvent): Point => {
    const r = svg.current!.getBoundingClientRect();
    return { x: area.x + (e.clientX - r.left) / zoom, y: area.y + (e.clientY - r.top) / zoom };
  };
  const down = (e: PointerEvent<SVGElement>, kind: Drag["kind"], n: FlowNode) => {
    if (!edit || e.button !== 0) return;
    // 觸控：滑動是捲動畫布，只有選取的步驟可以拖
    if (kind === "move" && e.pointerType === "touch" && !(picked && "node" in picked && picked.node === n.id)) return;
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    const p = point(e);
    setDrag({ kind, id: n.id, start: p, off: { x: p.x - n.x, y: p.y - n.y }, at: { x: n.x, y: n.y }, moved: false });
  };
  const move = (e: PointerEvent) => {
    if (!drag || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
    const p = point(e);
    const moved = drag.moved || Math.hypot(p.x - drag.start.x, p.y - drag.start.y) * zoom > SLOP;
    setDrag({ ...drag, moved, at: drag.kind === "link" ? p : { x: snap(p.x - drag.off.x), y: snap(p.y - drag.off.y) } });
  };
  const up = () => {
    if (!drag) return;
    setDrag(null);
    if (!drag.moved) return;
    if (drag.kind === "move") return onMove?.(drag.id, drag.at);
    const to = hit(def, drag.at);
    if (to !== null) onLink?.(drag.id, to);
  };
  const key = (e: KeyboardEvent, n: FlowNode) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      onPick({ node: n.id });
      return;
    }
    const by = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
    if (!by || !edit || e.altKey || e.ctrlKey || e.metaKey) return;
    e.preventDefault();
    onMove(n.id, { x: snap(n.x + by[0]! * STEP), y: snap(n.y + by[1]! * STEP) });
  };

  const done = run ? walked(run) : null;
  /** 正在做的步驟 (停止、卡住時沒有)：外框與走到它的連線會動 */
  const busy = run?.run.status === "running" ? new Set(def.nodes.filter((n) => stepLive(lastStep(run, n.id))).map((n) => n.id)) : null;
  const end = endAt(shown);
  const from = drag?.kind === "link" && drag.moved ? def.nodes.find((n) => n.id === drag.id) : undefined;
  const target = from && drag ? hit(def, drag.at) : null;
  return (
    <div className="fl-canvas">
      <div className="fl-scroll" ref={box} onClick={() => onPick(null)}>
        <svg ref={svg} width={area.w * zoom} height={area.h * zoom} viewBox={`${area.x} ${area.y} ${area.w} ${area.h}`} role="group" aria-label="流程">
          <defs>
            <marker id={arrow} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" markerUnits="userSpaceOnUse" orient="auto">
              <path d="M0 0L8 4L0 8z" className="fl-arrow" />
            </marker>
          </defs>
          {lines(shown).map((l, i) => {
            const on = picked !== null && "edge" in picked && picked.edge.from === l.edge.from && picked.edge.to === l.edge.to && picked.edge.when === l.edge.when;
            const text = l.edge.when === null ? "" : cut(clean(outcomeText(def.nodes.find((n) => n.id === l.edge.from), l.edge.when)), 12);
            const w = Array.from(text).reduce((a, c) => a + (c > "\u2E7F" ? 12 : 7), 12);
            return (
              <g
                key={i}
                className={`fl-edge${on ? " on" : ""}${done?.has(`${l.edge.from}>${l.edge.to}`) ? " done" : ""}${busy?.has(l.edge.to) && done?.has(`${l.edge.from}>${l.edge.to}`) ? " live" : ""}`}
                aria-hidden="true"
                onClick={(e) => {
                  if (!edit) return;
                  e.stopPropagation();
                  onPick({ edge: l.edge });
                }}
              >
                <path d={l.d} className="fl-hit" />
                <path d={l.d} className="fl-line" markerEnd={`url(#${arrow})`} />
                {text !== "" && (
                  <>
                    <rect x={l.label.x - w / 2} y={l.label.y - 10} width={w} height={20} rx={4} />
                    <text x={l.label.x} y={l.label.y + 4} textAnchor="middle">
                      {text}
                    </text>
                  </>
                )}
              </g>
            );
          })}
          <g className={`fl-end${target === END ? " drop" : ""}${run?.ended.length ? " done" : ""}`}>
            <rect x={end.x} y={end.y} width={END_W} height={END_W / 2} rx={END_W / 4} />
            <text x={end.x + END_W / 2} y={end.y + 21} textAnchor="middle">
              結束
            </text>
          </g>
          {shown.nodes.map((n) => {
            const s = run && lastStep(run, n.id);
            const state = s && stepState(s);
            const on = picked !== null && "node" in picked && picked.node === n.id;
            const name = clean(n.name);
            const first = n.id === def.start;
            return (
              <g
                key={n.id}
                className={`fl-node${on ? " on" : ""}${state ? ` ${state.tone}` : ""}${target === n.id ? " drop" : ""}${edit ? " edit" : ""}${run && !s ? " later" : ""}`}
                transform={`translate(${n.x} ${n.y})`}
                role="button"
                tabIndex={0}
                aria-pressed={on}
                aria-label={`${first ? "第一步，" : ""}${name}，${clean(whoText(n))}${state ? `，${state.label}，第 ${s.nth} 次` : ""}`}
                aria-keyshortcuts={edit ? "ArrowLeft ArrowRight ArrowUp ArrowDown" : undefined}
                onKeyDown={(e) => key(e, n)}
                onClick={(e) => {
                  e.stopPropagation();
                  onPick({ node: n.id });
                }}
                onPointerDown={(e) => down(e, "move", n)}
                onPointerMove={move}
                onPointerUp={up}
                onPointerCancel={() => setDrag(null)}
              >
                <rect width={NODE_W} height={NODE_H} rx={6} className="fl-box" />
                {busy?.has(n.id) && <rect width={NODE_W} height={NODE_H} rx={6} pathLength={100} className="fl-live" />}
                {first && <path d="M-16 26l8 6-8 6z" className="fl-start" />}
                <text x={12} y={26} className="fl-name">
                  {cut(name, state ? 14 : 17)}
                </text>
                <text x={12} y={47} className="fl-who">
                  {cut(clean(state ? `${state.label}${s.nth > 1 ? ` · 第 ${s.nth} 次` : ""}` : whoText(n)), 20)}
                </text>
                {state && <circle cx={NODE_W - 16} cy={20} r={5} className="fl-dot" />}
                {edit && <circle cx={NODE_W} cy={NODE_H / 2} r={7} className="fl-port" onPointerDown={(e) => down(e, "link", n)} onPointerMove={move} onPointerUp={up} onPointerCancel={() => setDrag(null)} />}
              </g>
            );
          })}
          {from && drag && <path d={`M${from.x + NODE_W} ${from.y + NODE_H / 2}L${drag.at.x} ${drag.at.y}`} className="fl-new" />}
        </svg>
      </div>
      <div className="fl-zoom">
        <Btn className="sm" aria-label="縮小" disabled={zoom === ZOOMS[0]} onClick={() => step(-1)}>
          −
        </Btn>
        <Btn className="sm" aria-label="符合畫面" title="符合畫面" onClick={() => fit(ZOOMS[0])}>
          {Math.round(zoom * 100)}%
        </Btn>
        <Btn className="sm" aria-label="放大" disabled={zoom === ZOOMS.at(-1)} onClick={() => step(1)}>
          <Icon name="add" size={12} />
        </Btn>
      </div>
    </div>
  );
}
