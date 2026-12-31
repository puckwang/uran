// 用量分析的「關係圖」：你、主 Agent、Thread 各一個節點，對話過就一條線 (docs/web/screens.md「用量分析」)。
// 位置自己算，不用圖表套件。同樣的資料一定排出同樣的圖；更新時從原本的位置接著排，不會整張跳動。

import type { Talk, TalkKind, TalkThread, TalkView } from "../api/types";
import { cut } from "./flows";
import { farName, splitFar } from "./hostScope";
import { clean } from "./text";

export const YOU = "you";
const AGENT = "agent:";
const THREAD = "thread:";
const MORE = "more:";
export const agentKey = (name: string) => `${AGENT}${name}`;

export interface TalkNode {
  key: string;
  kind: "you" | "agent" | "thread" | "more";
  /** 畫面上的名稱 */
  name: string;
  /** 主 Agent、Thread 用的 Agent、收起來的 Thread 屬於哪個 Agent (其他主機的為 `主機:Agent`) */
  agent: string;
  /** Thread 才有；標題為 null 時已刪除 */
  thread: TalkThread | null;
}
/** 兩個節點之間的一條線：`a` 找 `b` 與 `b` 找 `a` 的次數 */
export interface TalkEdge {
  a: string;
  b: string;
  ab: number;
  ba: number;
  last_ms: number;
  kinds: Partial<Record<TalkKind, number>>;
}
export interface TalkGraph {
  nodes: TalkNode[];
  edges: TalkEdge[];
}
export interface Point {
  x: number;
  y: number;
}

/** 粗細只分三級：次數多一兩次不會變粗 */
export const lineWidth = (n: number) => (n >= 50 ? 5 : n >= 10 ? 3 : 1.5);

const order = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/** 其他主機的 Thread 只有看「全部」主機時才有標題；這台的沒有標題就是已刪除 */
export const threadName = (t: TalkThread) => (t.title !== null ? clean(t.title) : t.host ? `${clean(t.host)} 的 Thread` : "已刪除的 Thread");

/**
 * 節點與線。`only`：只看這個主 Agent 的 Thread 與它們的對象；`limit`：最多畫幾個 Thread，
 * 較早的收成一個「+N」，線也併過去
 */
export function talkGraph(view: TalkView, only: string | null, limit: number): TalkGraph {
  const threads = new Map(view.threads.map((t) => [THREAD + t.id, t]));
  const own = (key: string) => (threads.get(key)?.root ?? null) === only || key === agentKey(only ?? "");
  const list = only === null ? view.list : view.list.filter((t) => own(t.from) || own(t.to));
  const last = new Map<string, number>();
  for (const t of list) for (const k of [t.from, t.to]) last.set(k, Math.max(last.get(k) ?? 0, t.last_ms));
  // 只看一個 Agent 時，它自己的 Thread 先留
  const recent = [...last.keys()].filter((k) => threads.has(k)).sort((a, b) => (only === null ? 0 : Number(own(b)) - Number(own(a))) || last.get(b)! - last.get(a)! || order(a, b));
  const groups = new Map<string, string[]>();
  for (const k of recent.slice(limit)) {
    const root = MORE + threads.get(k)!.root;
    groups.set(root, [...(groups.get(root) ?? []), k]);
  }
  // 只收起一個不會比較省空間：照樣畫
  const folded = new Map([...groups].filter(([, ks]) => ks.length > 1).flatMap(([root, ks]) => ks.map((k) => [k, root] as const)));
  const at = (k: string) => folded.get(k) ?? k;
  const edges = new Map<string, TalkEdge>();
  for (const t of list) {
    const [from, to] = [at(t.from), at(t.to)];
    if (from === to) continue;
    const [a, b] = from < to ? [from, to] : [to, from];
    const e = edges.get(`${a} ${b}`) ?? { a, b, ab: 0, ba: 0, last_ms: 0, kinds: {} };
    if (from === a) e.ab += t.count;
    else e.ba += t.count;
    e.last_ms = Math.max(e.last_ms, t.last_ms);
    for (const [k, n] of Object.entries(t.kinds) as [TalkKind, number][]) e.kinds[k] = (e.kinds[k] ?? 0) + n;
    edges.set(`${a} ${b}`, e);
  }
  const keys = [...new Set([...last.keys()].map(at))].sort(order);
  const nodes = keys.map((key): TalkNode => {
    const thread = threads.get(key) ?? null;
    if (key === YOU) return { key, kind: "you", name: "你", agent: "", thread };
    if (thread) return { key, kind: "thread", name: threadName(thread), agent: thread.agent, thread };
    if (key.startsWith(MORE)) return { key, kind: "more", name: `+${groups.get(key)!.length}`, agent: key.slice(MORE.length), thread };
    const agent = key.slice(AGENT.length);
    return { key, kind: "agent", name: clean(splitFar(agent)[1]), agent, thread };
  });
  return { nodes, edges: [...edges.values()].sort((x, y) => order(x.a, y.a) || order(x.b, y.b)) };
}

/** 節點圖案的半徑 (方形為邊長的一半) */
export const RADIUS = { you: 25, agent: 20, thread: 12, more: 13 } as const;

/** 節點下方的字：第一行為名稱，第二行為灰字 (Thread 為它的 Agent，其他主機的 Agent 為主機) */
export function nodeText(n: TalkNode, slim: boolean, hosts: boolean): string[] {
  if (n.kind === "you") return [];
  const [far, own] = splitFar(n.agent);
  if (n.kind === "agent") return [cut(n.name, slim ? 11 : 16), ...(hosts ? [cut(clean(far ?? "manager"), slim ? 11 : 16)] : [])];
  const agent = cut(clean(hosts && far !== null ? `${far}:${own}` : own), slim ? 11 : 16);
  return n.kind === "more" ? ["Thread"] : [cut(n.name, slim ? 11 : 16), agent];
}
const wide = (s: string) => [...s].reduce((n, c) => n + (c > "\u2E7F" ? 12 : 6.8), 0);

/** 節點連同文字佔的範圍 (相對於圖案中心) */
interface Box {
  x: number;
  top: number;
  bottom: number;
}
const boxOf = (n: TalkNode, slim: boolean, hosts: boolean): Box => {
  const r = RADIUS[n.kind];
  const text = nodeText(n, slim, hosts);
  return { x: Math.max(r, ...text.map((t) => wide(t) / 2)) + 5, top: r + 5, bottom: r + 6 + text.length * 14 };
};

/** 沒有上層時的位置順序也固定：黃金角 */
const GOLDEN = 2.399963;

/** 位置：你固定在中間，連著的互相靠近，其他的推開，字與線不蓋住別的節點 */
export function talkLayout({ nodes, edges }: TalkGraph, w: number, hosts: boolean, prev?: ReadonlyMap<string, Point>): { h: number; at: Map<string, Point> } {
  const slim = w < 520;
  const box = nodes.map((n) => boxOf(n, slim, hosts));
  const area = box.reduce((s, b) => s + b.x * 2 * (b.top + b.bottom), 0);
  const h = Math.round(Math.min(Math.max((area * (slim ? 2.6 : 3.9)) / w, nodes.length <= 3 ? 170 : slim ? 300 : 320), slim ? 860 : 760));
  if (nodes.length === 0) return { h, at: new Map() };
  const mid = { x: w / 2, y: h / 2 };
  const index = new Map(nodes.map((n, i) => [n.key, i]));
  const root = (n: TalkNode) => index.get(agentKey(n.thread?.root ?? n.agent));
  const kids = nodes.map(() => 0);
  for (const n of nodes) if (n.kind === "thread" || n.kind === "more") kids[root(n) ?? 0]!++;
  // 起點：主 Agent 依名稱繞一圈，Thread 多的分到較大的角度；Thread 在它的 Agent 外側
  const agents = nodes.filter((n) => n.kind === "agent").sort((a, b) => Number(splitFar(a.agent)[0] !== null) - Number(splitFar(b.agent)[0] !== null) || order(a.agent, b.agent));
  const share = (n: TalkNode) => 1 + kids[index.get(n.key)!]! * 0.6;
  const all = agents.reduce((s, n) => s + share(n), 0) || 1;
  const angle = new Map<string, number>();
  let turn = agents.length === 1 ? 0 : -0.25 - share(agents[0] ?? nodes[0]!) / all / 2;
  for (const n of agents) {
    angle.set(n.key, (turn + share(n) / all / 2) * 2 * Math.PI);
    turn += share(n) / all;
  }
  const ring = (a: number, r: number): Point => ({ x: mid.x + Math.cos(a) * (w / 2 - 50) * r, y: mid.y + Math.sin(a) * (h / 2 - 40) * r });
  const seen = nodes.map(() => 0);
  // 圖變高時中間跟著移：原本的位置一起移，相對的位置不變
  const was = prev?.get(YOU);
  const shift = was ? { x: mid.x - was.x, y: mid.y - was.y } : { x: 0, y: 0 };
  const p = nodes.map((n, i): Point => {
    const old = prev?.get(n.key);
    if (n.kind === "you") return { ...mid };
    if (old) return { x: old.x + shift.x, y: old.y + shift.y };
    if (n.kind === "agent") return ring(angle.get(n.key)!, 0.55);
    const up = root(n);
    if (up === undefined) return ring(i * GOLDEN, 0.7);
    const k = seen[up]!++;
    // 圍在它的 Agent 旁，留下朝向你的缺口
    const own = angle.get(nodes[up]!.key)!;
    const from = ring(own, 0.55);
    const a = Math.atan2(from.y - mid.y, from.x - mid.x) + ((k + 0.5) / kids[up]! - 0.5) * 1.6 * Math.PI;
    const d = kids[up]! > 7 ? 95 + (k % 2) * 60 : 95;
    return { x: from.x + Math.cos(a) * d * (slim ? 0.8 : 1.3), y: from.y + Math.sin(a) * d };
  });
  const links = edges.map((e) => [index.get(e.a)!, index.get(e.b)!] as const);
  const small = (i: number) => nodes[i]!.kind === "thread" || nodes[i]!.kind === "more";
  const fixed = (i: number) => nodes[i]!.kind === "you";
  // 接著原本的位置排時只微調
  const again = nodes.some((n) => n.kind !== "you" && prev?.has(n.key));
  const STEPS = again ? 80 : 320;
  for (let step = 0; step < STEPS; step++) {
    const heat = (again ? 0.15 : 1) * (1 - step / STEPS);
    const m = p.map(() => ({ x: 0, y: 0 }));
    const push = (i: number, x: number, y: number) => {
      m[i]!.x += x;
      m[i]!.y += y;
    };
    for (const [a, b] of links) {
      const dx = p[b]!.x - p[a]!.x;
      const dy = p[b]!.y - p[a]!.y;
      const d = Math.hypot(dx, dy) || 1;
      const want = small(a) !== small(b) && !fixed(a) && !fixed(b) ? 84 : small(a) && small(b) ? 100 : slim ? 105 : 150;
      // 跨群的線拉得輕：Thread 留在自己的 Agent 旁邊
      const near = root(nodes[a]!) === b || root(nodes[b]!) === a;
      const f = ((d - want) / d) * (near ? 0.14 : fixed(a) || fixed(b) ? (small(a) || small(b) ? 0.004 : 0.03) : 0.012) * heat;
      push(a, dx * f, dy * f);
      push(b, -dx * f, -dy * f);
    }
    for (let i = 0; i < p.length; i++) {
      push(i, (mid.x - p[i]!.x) * 0.012 * heat, (mid.y - p[i]!.y) * 0.018 * heat);
      for (let j = i + 1; j < p.length; j++) {
        let dx = p[j]!.x - p[i]!.x;
        const dy = p[j]!.y - p[i]!.y;
        if (dx === 0 && dy === 0) dx = 0.1 * (i + 1);
        const d2 = Math.max(dx * dx + dy * dy, 100);
        const f = Math.min(900 / d2, 0.25) * heat;
        push(i, -dx * f, -dy * f);
        push(j, dx * f, dy * f);
        // 圖案與文字重疊：沿重疊較少的方向分開
        const [bi, bj] = [box[i]!, box[j]!];
        const ox = bi.x + bj.x + 6 - Math.abs(dx);
        const oy = dy > 0 ? bi.bottom + bj.top + 4 - dy : bi.top + bj.bottom + 4 + dy;
        if (ox > 0 && oy > 0) {
          const both = fixed(i) || fixed(j) ? 1 : 0.5;
          if (ox < oy) {
            const s = (dx < 0 ? -1 : 1) * ox * both * 0.6;
            push(i, -s, 0);
            push(j, s, 0);
          } else {
            const s = (dy < 0 ? -1 : 1) * oy * both * 0.6;
            push(i, 0, -s);
            push(j, 0, s);
          }
        }
      }
    }
    // 線不穿過別的節點，看起來才不會像連著它
    for (const [a, b] of links) {
      const [s, e] = [p[a]!, p[b]!];
      const len = (e.x - s.x) ** 2 + (e.y - s.y) ** 2 || 1;
      for (let i = 0; i < p.length; i++) {
        if (i === a || i === b) continue;
        const t = Math.min(1, Math.max(0, ((p[i]!.x - s.x) * (e.x - s.x) + (p[i]!.y - s.y) * (e.y - s.y)) / len));
        const dx = p[i]!.x - (s.x + t * (e.x - s.x));
        const dy = p[i]!.y - (s.y + t * (e.y - s.y));
        const d = Math.hypot(dx, dy) || 0.1;
        const gap = RADIUS[nodes[i]!.kind] + 12;
        if (d >= gap) continue;
        const [mx, my] = [(dx / d) * (gap - d) * 0.2, (dy / d) * (gap - d) * 0.2];
        // 你不會動：移開線的兩端
        if (fixed(i)) for (const k of [a, b]) push(k, -mx, -my);
        else push(i, mx, my);
      }
    }
    for (let i = 0; i < p.length; i++) {
      if (fixed(i)) continue;
      const max = 6 + 26 * heat;
      const d = Math.hypot(m[i]!.x, m[i]!.y);
      const k = d > max ? max / d : 1;
      p[i] = {
        x: Math.min(w - box[i]!.x, Math.max(box[i]!.x, p[i]!.x + m[i]!.x * k)),
        y: Math.min(h - box[i]!.bottom, Math.max(box[i]!.top, p[i]!.y + m[i]!.y * k)),
      };
    }
  }
  return { h, at: new Map(nodes.map((n, i) => [n.key, p[i]!])) };
}

/**
 * 線上寫次數的位置：避開節點與它們的字。`from` 為選取的節點，線從同一點出來，所以先試較遠的一端
 */
export function countSpot(graph: TalkGraph, at: ReadonlyMap<string, Point>, w: number, hosts: boolean, e: TalkEdge, from: string | null): Point {
  const [p, q] = from === e.b ? [at.get(e.b)!, at.get(e.a)!] : [at.get(e.a)!, at.get(e.b)!];
  const spots = (from === null ? [0.5, 0.4, 0.6, 0.3, 0.7] : [0.6, 0.5, 0.68, 0.42, 0.75, 0.35]).map((t) => ({ x: p.x + (q.x - p.x) * t, y: p.y + (q.y - p.y) * t }));
  const boxes = graph.nodes.map((n) => ({ ...boxOf(n, w < 520, hosts), at: at.get(n.key)! }));
  const free = (s: Point) => boxes.every((b) => Math.abs(s.x - b.at.x) > b.x + 6 || s.y < b.at.y - b.top - 6 || s.y > b.at.y + b.bottom + 6);
  return spots.find(free) ?? spots[0]!;
}

/**
 * 各台的關係圖合成一張：其他主機的 Agent 寫成 `主機:Agent`，你是同一個節點。
 * 跨主機的對話兩台都有記，只算送出的那一台
 */
export function joinTalks(parts: readonly { host: string | null; view: TalkView }[]): TalkView {
  const threads = new Map<string, TalkThread>();
  const list = new Map<string, Talk>();
  const hosts = new Set(parts.map((p) => p.host));
  for (const { host, view } of parts) {
    const far = (name: string) => {
      const [at, own] = splitFar(name);
      // 那一台對這台的稱呼可能和別的主機同名：先認它
      if (host !== null && at !== null && at === view.asker) return own;
      return host === null || at !== null ? name : farName(host, name);
    };
    const key = (k: string) => (k.startsWith(AGENT) ? agentKey(far(k.slice(AGENT.length))) : k);
    for (const t of view.threads) {
      const old = threads.get(t.id);
      const mine = host === null ? { ...t } : { ...t, agent: far(t.agent), root: far(t.root), host: t.host ?? host };
      // 那一台在這台開的 Thread：就在這台
      if (host !== null && t.host !== undefined && t.host === view.asker) delete mine.host;
      // 開它的那台知道主 Agent，執行它的那台知道標題；只傳過訊息的那台不知道是哪個 Agent
      const known = (x: TalkThread) => splitFar(x.agent)[1] !== "?";
      const lead = old && known(old) && (splitFar(t.root)[0] !== null || !known(t)) ? old : mine;
      threads.set(t.id, { ...lead, title: old?.title ?? mine.title });
    }
    for (const t of view.list) {
      const sender = t.from.startsWith(AGENT) ? splitFar(t.from.slice(AGENT.length))[0] : null;
      if (sender !== null && (host !== null || hosts.has(sender))) continue;
      const [from, to] = [key(t.from), key(t.to)];
      const old = list.get(`${from} ${to}`);
      const kinds = { ...old?.kinds };
      for (const [k, n] of Object.entries(t.kinds) as [TalkKind, number][]) kinds[k] = (kinds[k] ?? 0) + n;
      list.set(`${from} ${to}`, { from, to, count: (old?.count ?? 0) + t.count, last_ms: Math.max(old?.last_ms ?? 0, t.last_ms), kinds });
    }
  }
  return { threads: [...threads.values()], list: [...list.values()] };
}
