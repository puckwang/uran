// 全部主機的拓樸 (docs/web/screens.md「系統」)：每台一個框，框的右邊是那一台自己的對外出口。
// 位置與連線沿用單一台的 ([`topology`])；主機之間只有 manager 的 core 經 SSH 連到其他台的 core，
// 對外網路由 manager 提供的主機也走這條 SSH 回到 manager。

import type { ContainerStat, SystemView } from "../api/types";
import { HERE, type HostName } from "./hosts";
import { serviceEnv } from "./services";
import { BOX_H, BOX_W, HEAD, topology, type TopoEdge, type TopoNode } from "./topology";

export type AllNode = TopoNode & { key: string; host: HostName };
/** `in` 主機內、`out` 對外、`ssh` 主機之間 */
export interface AllEdge {
  key: string;
  a: string;
  b: string;
  type: "in" | "out" | "ssh";
  quiet: boolean;
  down: boolean;
}
export interface Band {
  host: HostName;
  name: string;
  down: boolean;
  /** 還沒收到它的資料時沒有節點，不能展開 */
  open: boolean;
  y: number;
  h: number;
  running: number;
  nodes: AllNode[];
  edges: AllEdge[];
}
export interface BandInput {
  host: HostName;
  sys: SystemView | null;
  down: boolean;
  open: boolean;
}

/** 框左邊留給主機之間的線 */
export const LEFT = 58;
const COLS = 5;
const GAP = 50;
const OUT_GAP = 26;
export const FRAME_W = LEFT + 10 + 4 * (BOX_W + GAP) - 12;
export const ALL_W = LEFT + 10 + COLS * BOX_W + (COLS - 1) * GAP + OUT_GAP + 14;
const SHUT_H = 52;
const BETWEEN = 26;

/** 看全部時把「網際網路」分成三種出口 */
const WEB: readonly Pick<TopoNode, "id" | "title" | "sub" | "about">[] = [
  { id: "claude", title: "Claude", sub: "模型與登入", about: "模型的 API 與 claude.ai 的登入" },
  { id: "sites", title: "白名單網站", sub: "你放行的網域", about: "你放行的網域" },
  { id: "sshto", title: "SSH、IP", sub: "你加入的目的地", about: "你加入的 SSH 主機與 host:port" },
];

export const nodeKey = (host: HostName, id: string): string => `${host ?? ""}/${id}`;

function band(x: BandInput, y: number): Band {
  const { host, sys, down } = x;
  const base = { host, name: host ?? HERE, down, y, running: sys?.containers.filter((c) => c.state === "running").length ?? 0 };
  if (sys === null) return { ...base, open: false, h: SHUT_H, nodes: [], edges: [] };
  const t = topology(sys.containers);
  // 瀏覽器只連到 manager
  const src = t.nodes.filter((n) => host === null || n.id !== "browser");
  const outs = src.filter((n) => n.col === COLS - 1).flatMap((n) => (n.id === "web" ? WEB.map((w): TopoNode => ({ ...n, ...w })) : [n]));
  const col = src.filter((n) => n.col < COLS - 1);
  // 沒有瀏覽器的那一欄往上靠
  if (host !== null) for (const n of col) if (n.id === "core") n.y = HEAD + 4;
  const nodes = [...col, ...outs.map((n, i) => ({ ...n, x: n.x + OUT_GAP, y: HEAD + 4 + i * (BOX_H + 14) }))].map((n): AllNode => ({ ...n, host, key: nodeKey(host, n.id), x: n.x + LEFT + 10, y: n.y + y + 6 }));
  const at = new Map(nodes.map((n) => [n.id, n]));
  const links: TopoEdge[] = t.edges.flatMap((e) => (e.to === "web" ? WEB.map((w) => ({ ...e, to: w.id })) : [e]));
  const edges = links
    .filter((e) => at.has(e.from) && at.has(e.to))
    .map((e): AllEdge => ({ key: `${nodeKey(host, e.from)}>${nodeKey(host, e.to)}`, a: nodeKey(host, e.from), b: nodeKey(host, e.to), type: at.get(e.to)!.kind === "outside" ? "out" : "in", quiet: e.quiet === true, down: false }));
  const h = x.open ? Math.max(...nodes.map((n) => n.y + BOX_H)) - y + 14 : SHUT_H;
  return { ...base, open: x.open, h, nodes, edges };
}

export function bandsOf(list: readonly BandInput[]): { bands: Band[]; h: number } {
  const bands: Band[] = [];
  let y = 0;
  for (const x of list) {
    const b = band(x, y);
    bands.push(b);
    y += b.h + BETWEEN;
  }
  return { bands, h: y - BETWEEN + 2 };
}

/** manager 的 core 到其他台的 core */
export const sshEdges = (bands: readonly Band[]): AllEdge[] =>
  bands
    .filter((b) => b.host !== null)
    .map((b) => ({ key: `${nodeKey(null, "core")}>${nodeKey(b.host, "core")}`, a: nodeKey(null, "core"), b: nodeKey(b.host, "core"), type: "ssh", quiet: false, down: b.down }));

// ---------------------------------------------------------------- 路徑

/** 一步：同一台的多個 Agent 走一樣的路，合成一步 */
export interface Step {
  keys: string[];
  /** 怎麼到這一步 */
  via?: string;
}
export interface Way {
  id: string;
  label: string;
  steps: Step[];
}

/** 常見的動作各走哪些服務；缺了其中一個服務的不列 */
export function waysOf(bands: readonly Band[]): Way[] {
  const known = new Set(bands.flatMap((b) => b.nodes.map((n) => n.key)));
  const out: Way[] = [];
  const agents = (b: Band) => b.nodes.filter((n) => n.kind === "container" && serviceEnv(n.id)?.kind === "agent").map((n) => n.key);
  const at = (b: Band, id: string, via?: string): Step => ({ keys: id === "agent" ? agents(b) : [nodeKey(b.host, id)], via });
  const add = (id: string, label: string, steps: Step[]) => {
    if (steps.every((s) => s.keys.length > 0 && s.keys.every((k) => known.has(k)))) out.push({ id, label, steps });
  };
  const me = bands.find((b) => b.host === null);
  if (!me) return out;
  const far = bands.filter((b) => b.host !== null);
  const open = [at(me, "browser"), at(me, "core", "127.0.0.1")];
  add("web", "開 WebUI", [...open, at(me, "titania", "由 core 轉送")]);
  for (const b of far) add("host", "看其他主機", [...open, at(b, "core", "SSH")]);
  for (const b of bands) {
    const egress = [at(b, "agent"), at(b, "egress", "proxy")];
    const git = (id: string, proxy: string, to: string, label: string, via: string) => add(id, label, [at(b, "agent"), at(b, "miranda", "MCP"), at(b, "core", "由 core 驗證"), at(b, id === "gitlab" ? "oberon" : "oberon-github", via), at(b, proxy, "proxy"), at(b, to, "HTTPS")]);
    // 對外網路由 manager 提供：由那一台的 core 回到 manager，再從它的 egress-hosts 出去
    const lent = b !== me && known.has(nodeKey(b.host, "uplink"));
    const back = lent ? [at(b, "uplink", "proxy"), at(b, "core", "由 core 轉送"), at(me, "core", "SSH"), at(me, "outlet", "標明是哪一台"), at(me, "egress-hosts", "proxy")] : [];
    const end = lent ? me : b;
    add("claude", "Agent 連 Claude", [...egress, ...back, at(end, "claude", "HTTPS")]);
    add("sites", "Agent 連網站", [...egress, ...back, at(end, "sites", "只到白名單")]);
    add("ssh", "Agent 連 SSH、IP", [...egress, ...back, at(end, "sshto", "只到你加入的")]);
    add("pkg", "Agent 裝套件", [at(b, "agent"), at(b, "portia", "HTTPS"), ...back, at(end, lent ? "sites" : "registry", "只到白名單內的套件")]);
    git("gitlab", "egress-oberon", "gitlab", "Agent 用 GitLab", "token 只在這裡");
    git("github", "egress-github", "github", "Agent 用 GitHub", "短期 token");
  }
  add("fwd", "開轉送的 port", [...open, at(me, "agent", "由 core 接到容器")]);
  for (const b of far) add("fwd", "開轉送的 port", [...open, at(b, "core", "另一條 SSH"), at(b, "agent", `由 ${b.host} 的 core 接到容器`)]);
  for (const b of far) add("direct", "指揮其他主機的 Agent", [at(me, "agent"), at(me, "miranda", "MCP"), at(me, "core", "由 core 驗證"), at(b, "core", "SSH"), at(b, "agent", "開始 Thread")]);
  return out;
}

/** 路徑經過的連線 */
export const hotEdges = (ways: readonly Way[]): Set<string> => new Set(ways.flatMap((w) => w.steps.slice(1).flatMap((s, i) => w.steps[i]!.keys.flatMap((a) => s.keys.map((b) => `${a}>${b}`)))));

// ---------------------------------------------------------------- 流量

/** 每秒的 bytes */
export interface Rate {
  rx: number;
  tx: number;
}

/** 由前後兩次的累計算每秒的流量；容器重啟過 (累計變少) 或沒有前一次的不算 */
export function netRates(prev: readonly ContainerStat[], next: readonly ContainerStat[], ms: number): Map<string, Rate> {
  const out = new Map<string, Rate>();
  if (!(ms > 0)) return out;
  const old = new Map(prev.map((c) => [c.name, c]));
  for (const c of next) {
    const p = old.get(c.name);
    if (!p || p.net_rx === null || p.net_tx === null || c.net_rx === null || c.net_tx === null) continue;
    const [rx, tx] = [c.net_rx - p.net_rx, c.net_tx - p.net_tx];
    if (rx < 0 || tx < 0) continue;
    out.set(c.name, { rx: (rx * 1000) / ms, tx: (tx * 1000) / ms });
  }
  return out;
}
