// 系統頁的拓樸圖與節點的說明 (docs/web/screens.md「系統」)。
// CSP 不允許 style 屬性：位置與大小用 SVG 的屬性。

import { useEffect, useId, useRef, type KeyboardEvent } from "react";
import type { ContainerStat } from "../api/types";
import { containerLabel } from "../lib/labels";
import { serviceInfo } from "../lib/services";
import { clean } from "../lib/text";
import { BOX_H, BOX_W, COLUMNS, HEAD, edgePath, topology, type TopoEdge, type TopoNode } from "../lib/topology";
import { formatBytes } from "../lib/usage";
import { cut } from "../lib/flows";
import { Waiting } from "./Orbit";
import { Blade, Btn, Dot, LoadFailed } from "./ui";

export function TopologyMap({ rows, loading, error, onRetry, picked, onPick }: { rows: readonly ContainerStat[]; loading: boolean; error: string | null; onRetry: () => void; picked: string | null; onPick: (id: string) => void }) {
  const arrow = useId();
  const box = useRef<HTMLDivElement>(null);
  // 選取的節點 (含從說明點過來的) 捲進畫面：面板開啟後圖會變窄
  useEffect(() => {
    if (picked !== null) box.current?.querySelector(".tp-node.on")?.scrollIntoView({ block: "nearest", inline: "nearest" });
  }, [picked]);
  if (rows.length === 0) return <div className="tp-none dim">{loading ? <Waiting text="讀取容器中" /> : error !== null ? <LoadFailed error={error} onRetry={onRetry} /> : "沒有資料"}</div>;
  const map = topology(rows);
  const at = new Map(map.nodes.map((n) => [n.id, n]));
  const state = new Map(rows.map((c) => [c.name, containerLabel(c.state)]));
  const touches = (e: TopoEdge) => picked !== null && (e.from === picked || e.to === picked);
  const near = new Set(map.edges.filter(touches).flatMap((e) => [e.from, e.to]));
  if (picked !== null) near.add(picked);
  const key = (e: KeyboardEvent, id: string) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    e.preventDefault();
    onPick(id);
  };
  return (
    <div className="tp-scroll" ref={box}>
      <svg className={`tp${picked === null ? "" : " picking"}`} viewBox={`0 0 ${map.w} ${map.h}`} role="group" aria-label="容器的拓樸">
        <defs>
          <marker id={arrow} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" markerUnits="userSpaceOnUse" orient="auto">
            <path d="M0 0L8 4L0 8z" className="tp-arrow" />
          </marker>
        </defs>
        {COLUMNS.map((name, col) => {
          const first = map.nodes.find((n) => n.col === col);
          return (
            first && (
              <text key={name} x={first.x + BOX_W / 2} y={HEAD / 2 + 4} textAnchor="middle" className="tp-col">
                {name}
              </text>
            )
          );
        })}
        {map.edges.map((e) => {
          const on = touches(e);
          return e.quiet && !on ? null : <path key={`${e.from}>${e.to}`} d={edgePath(at.get(e.from)!, at.get(e.to)!)} className={`tp-line${on ? " on" : ""}`} markerEnd={`url(#${arrow})`} aria-hidden="true" />;
        })}
        {map.nodes.map((n) => {
          const st = state.get(n.id);
          return (
            <g
              key={n.id}
              className={`tp-node ${n.kind}${picked === n.id ? " on" : ""}${near.has(n.id) ? " near" : ""}`}
              role="button"
              tabIndex={0}
              aria-pressed={picked === n.id}
              aria-label={`${n.title} ${clean(n.sub)}${st ? `，${st.text}` : ""}`}
              onClick={() => onPick(n.id)}
              onKeyDown={(e) => key(e, n.id)}
            >
              <title>{clean(n.id === n.title ? n.sub : n.kind === "container" ? n.id : n.sub)}</title>
              <rect x={n.x} y={n.y} width={BOX_W} height={BOX_H} rx={6} className="tp-box" />
              <text x={n.x + 10} y={n.y + 19} className="tp-name">
                {cut(clean(n.title), 16)}
              </text>
              <text x={n.x + 10} y={n.y + 36} className="tp-sub">
                {cut(clean(n.sub), 20)}
              </text>
              {st && <circle cx={n.x + BOX_W - 13} cy={n.y + 14} r={4} className={`tp-dot ${st.tone}`} />}
            </g>
          );
        })}
      </svg>
    </div>
  );
}

/** 一端的連線清單：對方與做什麼用 */
function Links({ list, other, at, onPick }: { list: readonly TopoEdge[]; other: "from" | "to"; at: ReadonlyMap<string, TopoNode>; onPick: (id: string) => void }) {
  return (
    <ul className="tp-links">
      {list.map((e) => {
        const n = at.get(e[other])!;
        return (
          <li key={n.id}>
            <button type="button" className="lnk" onClick={() => onPick(n.id)}>
              {clean(n.title)}
            </button>{" "}
            {n.kind === "container" && n.title !== n.id && <span className="mono dim">{clean(n.id)}</span>}
            <div className="dim">{e.what}</div>
          </li>
        );
      })}
    </ul>
  );
}

/** 選取的節點：用途、為什麼需要、網路、連到哪裡 */
export function TopologyPanel({ rows, id, onPick, onLog, onClose }: { rows: readonly ContainerStat[]; id: string; onPick: (id: string) => void; onLog?: () => void; onClose: () => void }) {
  const map = topology(rows);
  const at = new Map(map.nodes.map((n) => [n.id, n]));
  const n = at.get(id);
  const c = n?.kind === "container" ? rows.find((r) => r.name === id) : undefined;
  const info = c ? serviceInfo(id) : null;
  const st = c && containerLabel(c.state);
  const to = map.edges.filter((e) => e.from === id);
  const from = map.edges.filter((e) => e.to === id);
  return (
    <Blade title={n ? clean(n.title) : clean(id)} sub={c && n?.title !== id ? <span className="mono">{clean(id)}</span> : undefined} onClose={onClose}>
      {!n ? (
        <p className="dim">這個容器已經不在了</p>
      ) : (
        <>
          <p className="tp-about">{n.about || "uran 不認得這個服務，沒有說明"}</p>
          <dl className="kv">
            {info && (
              <>
                <dt>為什麼需要</dt>
                <dd>{info.why}</dd>
                <dt>網路</dt>
                <dd>{info.net}</dd>
              </>
            )}
            {to.length > 0 && (
              <>
                <dt>連到</dt>
                <dd>
                  <Links list={to} other="to" at={at} onPick={onPick} />
                </dd>
              </>
            )}
            {from.length > 0 && (
              <>
                <dt>誰會連來</dt>
                <dd>
                  <Links list={from} other="from" at={at} onPick={onPick} />
                </dd>
              </>
            )}
            {st && (
              <>
                <dt>狀態</dt>
                <dd>
                  <Dot tone={st.tone}>{st.text}</Dot>
                </dd>
              </>
            )}
            {c && c.mem_used !== null && (
              <>
                <dt>RAM</dt>
                <dd>
                  {formatBytes(c.mem_used)} / {formatBytes(c.mem_limit)}
                </dd>
              </>
            )}
          </dl>
          {onLog && <Btn onClick={onLog}>看 log</Btn>}
        </>
      )}
    </Blade>
  );
}
