// 用量分析的「關係圖」：你、主 Agent、Thread 為節點，對話過就一條線 (docs/web/screens.md「用量分析」)。
// CSP 不允許 style 屬性：位置與粗細用 SVG 的屬性。

import { useContext, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import type { TalkKind, TalkView } from "../api/types";
import { AGENT_EMOJI, AGENT_ICONS, type AgentIconName, agentInitial, lookTone } from "../lib/agentColor";
import { shortTime } from "../lib/format";
import { hostKey, splitFar, useHost } from "../lib/hostScope";
import { useHref } from "../lib/hosts";
import { chatRoute } from "../lib/router";
import { agentKey, countSpot, lineWidth, nodeText, type Point, RADIUS, talkGraph, talkLayout, type TalkEdge, type TalkNode } from "../lib/talks";
import { clean } from "../lib/text";
import { AgentLooks } from "./AgentAvatar";
import { Icon } from "./Icon";
import { useWidth } from "./TimeChart";
import { Btn, InfoTip } from "./ui";

const KIND: Record<TalkKind, string> = { say: "對話", spawn: "開 Thread", message: "傳訊息", lobby: "大廳 @", handoff: "交檔案", flow: "流程" };
const KINDS = Object.keys(KIND) as TalkKind[];
/** 一次最多畫幾個 Thread：再多字會蓋在一起 */
const LIMIT = { wide: 24, slim: 10 };

type Picked = { node: string } | { a: string; b: string } | null;

/** 節點的全名 (表格、說明與螢幕閱讀器)：Thread 加上它的 Agent */
const fullName = (n: TalkNode) => (n.kind === "you" ? "你" : n.kind === "agent" ? clean(n.agent) : n.kind === "thread" ? `${n.name} (${clean(n.agent)})` : `${clean(n.agent)} 較早的 ${n.name.slice(1)} 個 Thread`);
const kindText = (e: TalkEdge) => KINDS.filter((k) => e.kinds[k]).map((k) => `${KIND[k]} ${e.kinds[k]}`).join("、");

export function TalkCard({ view, note }: { view: TalkView; note?: ReactNode }) {
  const [svg, w] = useWidth();
  const href = useHref();
  const [picked, setPicked] = useState<Picked>(null);
  const table = useRef<HTMLDetailsElement>(null);
  const [only, setOnly] = useState<string | null>(null);
  const slim = w < 520;
  // 只看的 Agent 在新資料中沒有了：看全部
  const focus = only !== null && (view.threads.some((t) => t.root === only) || view.list.some((t) => t.from === agentKey(only) || t.to === agentKey(only))) ? only : null;
  const graph = useMemo(() => talkGraph(view, focus, slim ? LIMIT.slim : LIMIT.wide), [view, focus, slim]);
  const hosts = graph.nodes.some((n) => splitFar(n.agent)[0] !== null);
  const before = useRef<{ w: number; focus: string | null; at: ReadonlyMap<string, Point> } | null>(null);
  // 定期更新時節點與線多半沒變：位置只看它們，不重算
  const shape = JSON.stringify([graph.nodes.map((n) => [n.key, n.name, n.agent]), graph.edges.map((e) => [e.a, e.b])]);
  const { h, at } = useMemo(() => {
    const old = before.current;
    const map = talkLayout(graph, w, hosts, old && old.w === w && old.focus === focus ? old.at : undefined);
    before.current = { w, focus, at: map.at };
    return map;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shape, w, focus, hosts]);
  const nodes = new Map(graph.nodes.map((n) => [n.key, n]));
  const pick = picked === null || ("node" in picked ? nodes.has(picked.node) : graph.edges.some((e) => e.a === picked.a && e.b === picked.b)) ? picked : null;
  const on = (e: TalkEdge) => pick !== null && ("node" in pick ? e.a === pick.node || e.b === pick.node : e.a === pick.a && e.b === pick.b);
  const lit = graph.edges.filter(on);
  const near = new Set(lit.flatMap((e) => [e.a, e.b]));
  const name = (key: string) => fullName(nodes.get(key)!);
  const press = (n: TalkNode) => {
    if (n.kind === "more" && n.agent === focus) {
      // 已經只看它了：收起來的在表格中逐個列出
      table.current!.open = true;
      table.current!.scrollIntoView({ block: "nearest" });
    } else if (n.kind === "more") {
      setOnly(n.agent);
      setPicked(null);
    } else setPicked(pick && "node" in pick && pick.node === n.key ? null : { node: n.key });
  };
  const line = (e: TalkEdge) => setPicked(pick && "a" in pick && on(e) ? null : { a: e.a, b: e.b });
  const node = pick && "node" in pick ? nodes.get(pick.node)! : null;
  const edge = pick && "a" in pick ? lit[0]! : null;
  const sum = lit.reduce((n, e) => n + e.ab + e.ba, 0);
  const says = (e: TalkEdge) => [e.ab > 0 && `${name(e.a)} 找 ${name(e.b)} ${e.ab} 次`, e.ba > 0 && `${name(e.b)} 找 ${name(e.a)} ${e.ba} 次`].filter(Boolean).join("，");
  const opens = (n: TalkNode, label = "開啟對話") => n.thread && n.thread.title !== null && <a key={n.key} href={href(chatRoute(n.thread))}>{label}</a>;
  // 線的兩端都可能是 Thread：兩個都能開，寫出是哪一個
  const ends = edge ? [nodes.get(edge.a)!, nodes.get(edge.b)!].filter((n) => n.thread) : [];
  return (
    <section className="us-card">
      <h2>
        關係圖
        <InfoTip id="tk-help" text={"對話過就有一條線，越粗次數越多。\n只算主動找對方，回覆與 Thread 的回報不算；終端機與遠端控制的對話沒有記錄。"} label="關係圖的說明" />
        {note}
      </h2>
      {graph.nodes.length === 0 ? (
        <p className="dim">這段期間沒有對話</p>
      ) : (
        <>
          <div className="tk-bar" role="status">
            {node ? (
              <span>
                <b>{fullName(node)}</b> 跟 {lit.length} 個對話過，共 {sum} 次 {opens(node)}
                {node.kind === "agent" && focus === null && view.threads.some((t) => t.root === node.agent) && (
                  <button type="button" className="lnk" onClick={() => (setOnly(node.agent), setPicked(null))}>
                    只看它的 Thread
                  </button>
                )}
              </span>
            ) : edge ? (
              <span>
                <b>{says(edge)}</b> <span className="dim">{kindText(edge)}</span> {ends.map((n) => opens(n, ends.length > 1 ? `開啟「${n.name}」` : undefined))}
              </span>
            ) : focus !== null ? (
              <span>
                只看 <b>{clean(focus)}</b> 與它的 Thread
              </span>
            ) : (
              <ul className="tk-key" aria-hidden="true">
                <li><svg width="16" height="16"><circle cx="8" cy="8" r="8" className="tk-shape" /></svg>主 Agent</li>
                <li><svg width="13" height="13"><rect width="13" height="13" rx="3.5" className="tk-shape" /></svg>Thread</li>
                {([[1, "1 次起"], [10, "10 次起"], [50, "50 次起"]] as const).map(([n, label]) => (
                  <li key={n}><svg width="22" height="8"><line x1="0" x2="22" y1="4" y2="4" className="tk-line" strokeWidth={lineWidth(n)} /></svg>{label}</li>
                ))}
              </ul>
            )}
            {(pick !== null || focus !== null) && <Btn onClick={() => (pick !== null ? setPicked(null) : setOnly(null))}>{pick !== null ? "取消選取" : "看全部"}</Btn>}
          </div>
          <svg ref={svg} className={`tk-map${pick === null ? "" : " picking"}`} height={h} viewBox={`0 0 ${w} ${h}`} role="group" aria-label="關係圖，內容同下方的表格">
            {graph.edges.map((e) => {
              const [p, q] = [at.get(e.a)!, at.get(e.b)!];
              const xy = { x1: p.x, y1: p.y, x2: q.x, y2: q.y };
              return (
                <g key={`${e.a} ${e.b}`} className={`tk-edge${on(e) ? " on" : ""}`} onClick={() => line(e)}>
                  <title>{says(e)}</title>
                  <line {...xy} className="tk-hit" />
                  <line {...xy} className="tk-line" strokeWidth={lineWidth(e.ab + e.ba)} />
                </g>
              );
            })}
            {graph.nodes.map((n) => (
              <Node key={n.key} n={n} p={at.get(n.key)!} text={nodeText(n, slim, hosts)} on={node === n} near={node === n || near.has(n.key)} onPress={() => press(n)} />
            ))}
            {lit.map((e) => {
              const p = countSpot(graph, at, w, hosts, e, node?.key ?? null);
              return (
                <text key={`${e.a} ${e.b}`} x={p.x} y={p.y + 4} textAnchor="middle" className="tk-num" aria-hidden="true">
                  {e.ab + e.ba}
                </text>
              );
            })}
          </svg>
          <details ref={table} className="tk-list">
            <summary>用表格看</summary>
            <div className="us-scroll">
              <table className="us-table">
                <thead>
                  <tr>
                    <th>誰</th>
                    <th>找誰</th>
                    <th className="num">次數</th>
                    <th>方式</th>
                    <th className="num">最後</th>
                  </tr>
                </thead>
                <tbody>
                  <Rows view={view} />
                </tbody>
              </table>
            </div>
          </details>
        </>
      )}
    </section>
  );
}

/** 表格：不受只看哪個 Agent 影響，收起來的 Thread 也逐個列出 */
function Rows({ view }: { view: TalkView }) {
  const href = useHref();
  const nodes = useMemo(() => new Map(talkGraph(view, null, Infinity).nodes.map((n) => [n.key, n])), [view]);
  const cell = (key: string) => {
    const n = nodes.get(key);
    if (!n) return null;
    return n.thread && n.thread.title !== null ? <a href={href(chatRoute(n.thread))}>{fullName(n)}</a> : fullName(n);
  };
  return [...view.list]
    .sort((a, b) => b.count - a.count || b.last_ms - a.last_ms)
    .map((t) => (
      <tr key={`${t.from} ${t.to}`}>
        <td>{cell(t.from)}</td>
        <td>{cell(t.to)}</td>
        <td className="num">{t.count}</td>
        <td>{KINDS.filter((k) => t.kinds[k]).map((k) => `${KIND[k]} ${t.kinds[k]}`).join("、")}</td>
        <td className="num">{shortTime(t.last_ms)}</td>
      </tr>
    ));
}

function Node({ n, p, text, on, near, onPress }: { n: TalkNode; p: Point; text: string[]; on: boolean; near: boolean; onPress: () => void }) {
  const [far, own] = splitFar(n.agent);
  const scope = useHost();
  const look = useContext(AgentLooks).get(hostKey(far ?? scope, own));
  const r = RADIUS[n.kind];
  const small = n.kind === "thread" || n.kind === "more";
  const icon = !small && look?.icon && (AGENT_ICONS as readonly string[]).includes(look.icon) ? (look.icon as AgentIconName) : null;
  const emoji = n.kind === "agent" && look?.icon && AGENT_EMOJI.includes(look.icon) ? look.icon : null;
  const cls = n.kind === "you" ? "tk-you" : n.kind === "more" ? "tk-fold" : `tk-av av-${lookTone(own, look?.color ?? null)}`;
  const key = (e: KeyboardEvent) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    e.preventDefault();
    onPress();
  };
  const sq = (d: number) => ({ x: p.x - r - d, y: p.y - r - d, width: (r + d) * 2, height: (r + d) * 2, rx: 6 + d });
  return (
    <g className={`tk-node ${n.kind}${on ? " on" : ""}${near ? " near" : ""}`} role="button" tabIndex={0} aria-pressed={n.kind === "more" ? undefined : on} aria-label={fullName(n)} onClick={onPress} onKeyDown={key}>
      <title>{fullName(n)}</title>
      {small ? <rect {...sq(3)} className="tk-ring" /> : <circle cx={p.x} cy={p.y} r={r + 3} className="tk-ring" />}
      {small ? <rect {...sq(0)} className={cls} /> : <circle cx={p.x} cy={p.y} r={r} className={cls} />}
      {icon ? (
        <g transform={`translate(${p.x - 10} ${p.y - 10})`} className="tk-ic">
          <Icon name={icon} size={20} />
        </g>
      ) : (
        <text x={p.x} y={p.y + (small ? 4 : 5)} textAnchor="middle" className="tk-ini">
          {n.kind === "you" ? "你" : n.kind === "more" ? n.name : emoji ?? agentInitial(clean(own))}
        </text>
      )}
      {text.map((t, i) => (
        <text key={i} x={p.x} y={p.y + r + 15 + i * 14} textAnchor="middle" className={i === 0 ? "tk-name" : "tk-sub"}>
          {t}
        </text>
      ))}
    </g>
  );
}
