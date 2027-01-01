// 系統頁的拓樸 (docs/web/screens.md「系統」)：由現有的容器推出節點、連線與位置。
// 連線要與 docs/architecture.md 的「對外連線」「控制通道」一致。

import type { ContainerStat } from "../api/types";
import { serviceEnv, serviceInfo } from "./services";

export interface TopoNode {
  id: string;
  /** container：id 是服務名稱；其他是主機上的程式與外部的服務 */
  kind: "container" | "host" | "outside";
  /** 用途 (大字) */
  title: string;
  /** 服務名稱或補充 (小字) */
  sub: string;
  about: string;
  col: number;
  x: number;
  y: number;
}

export interface TopoEdge {
  from: string;
  to: string;
  /** 做什麼用的連線 */
  what: string;
  /** 每個都有的紀錄連線：選了才畫，免得蓋過主要的連線 */
  quiet?: boolean;
}

export interface Topology {
  nodes: TopoNode[];
  edges: TopoEdge[];
  w: number;
  h: number;
}

export const BOX_W = 152;
export const BOX_H = 46;
const GAP_X = 50;
const GAP_Y = 14;
/** 欄名的高度 */
export const HEAD = 30;
const PAD = 4;
export const COLUMNS = ["主機", "服務", "Agent 與 connector", "把關與紀錄", "外部"] as const;

/** 不是容器的節點 */
const FIXED: Record<string, { kind: "host" | "outside"; title: string; sub: string; about: string }> = {
  browser: { kind: "host", title: "瀏覽器", sub: "你", about: "你用來開 WebUI 的瀏覽器" },
  core: { kind: "host", title: "uran core", sub: "主機上的程式", about: "管理任務、設定與核准，並驗證 Agent 的每個請求" },
  web: { kind: "outside", title: "網際網路", sub: "Claude、白名單內的網站", about: "Claude 的 API 與你放行的網域" },
  registry: { kind: "outside", title: "套件 registry", sub: "npm、NuGet、PyPI", about: "公開的套件 registry，與你加入的私有 registry" },
  gitlab: { kind: "outside", title: "GitLab", sub: "你設定的主機", about: "你在設定填的 GitLab" },
  github: { kind: "outside", title: "GitHub", sub: "github.com", about: "GitHub 的 repo 與 API" },
  packages: { kind: "outside", title: "套件資料", sub: "漏洞、授權", about: "OSV 的漏洞資料、npm、PyPI、NuGet 與 deps.dev 的套件資料" },
  official: { kind: "outside", title: "官方來源", sub: "image、Rust", about: "Docker Hub、Microsoft 的 image registry 與 Rust 的下載站" },
};

/** 對外 proxy → 它連到的外部 */
const EXITS: Record<string, { to: string; what: string }> = {
  egress: { to: "web", what: "只到白名單內的網域" },
  portia: { to: "registry", what: "只下載白名單內的套件" },
  "egress-oberon": { to: "gitlab", what: "只到設定的 GitLab" },
  "egress-github": { to: "github", what: "只到 GitHub 與它的 API" },
  "egress-github-fetch": { to: "github", what: "只到 github.com" },
  "egress-cressida": { to: "packages", what: "只到漏洞與套件資料的來源" },
  "egress-components": { to: "official", what: "只到官方的來源" },
  "egress-hosts": { to: "web", what: "替其他主機連到這台白名單內的網域" },
};

/** 有它時，這台的對外 proxy 都交給它，不自己連外 */
const UPLINK = "uplink";

/** 容器之間固定的連線 (兩端都在才畫) */
const LINKS: readonly TopoEdge[] = [
  { from: "core", to: "titania", what: "轉送瀏覽器的連線，回應資料與操作" },
  { from: "core", to: "db-relay", what: "主庫在另一台時，資料庫的連線" },
  { from: "core", to: "umbriel", what: "轉送 HTTPS 的連線，再接到 Agent 容器的 port" },
  { from: UPLINK, to: "core", what: "由 core 經 SSH 交給提供對外網路的主機" },
  { from: "core", to: "outlet", what: "其他主機要連出去的連線" },
  { from: "outlet", to: "egress-hosts", what: "標明是哪一台後交給它" },
  { from: "miranda", to: "core", what: "Agent 的 tool 請求，由 core 驗證" },
  { from: "core", to: "oberon", what: "GitLab 的工作與結果" },
  { from: "core", to: "oberon-github", what: "GitHub 的工作與短期 token" },
  { from: "core", to: "github-fetch", what: "要下載的 repo" },
  { from: "oberon", to: "egress-oberon", what: "GitLab 的連線" },
  { from: "oberon-github", to: "egress-github", what: "GitHub 的連線" },
  { from: "github-fetch", to: "egress-github-fetch", what: "下載" },
  { from: "core", to: "cressida", what: "要檢查的 lockfile 與結果" },
  { from: "cressida", to: "egress-cressida", what: "下載漏洞資料、查詢套件" },
  { from: "env-tags", to: "egress-components", what: "查詢版本" },
  { from: "env-rust", to: "egress-components", what: "下載 Rust 元件" },
  { from: "agent-edit", to: "egress", what: "網頁與 Claude 的連線" },
  { from: "agent-edit", to: "telemetry", what: "稽核紀錄", quiet: true },
];

const ORDER: readonly (readonly string[])[] = [
  ["browser", "core"],
  ["titania", "miranda", "umbriel", "db-relay", "outlet", "env-store", "env-owner", "vm-owner", "vm-files", "audit-report"],
  ["agent-edit", "oberon", "oberon-github", "github-fetch", "cressida", "env-tags", "env-rust"],
  ["egress", "portia", "db", "egress-oberon", "egress-github", "egress-github-fetch", "egress-cressida", "egress-components", "egress-hosts", "uplink", "telemetry", "audit"],
  ["web", "registry", "gitlab", "github", "packages", "official"],
];

/** 由容器清單排出拓樸；不認得的服務放在「服務」欄，沒有連線 */
export function topology(containers: readonly ContainerStat[]): Topology {
  const names = [...new Set(containers.map((c) => c.name))];
  const has = new Set(names);
  // 每個環境的 agent 與它的簽章容器放在一起，排在 connector 之前
  const envs = names
    .flatMap((n) => {
      const e = serviceEnv(n);
      return e ? [{ name: n, ...e }] : [];
    })
    .sort((a, b) => Number(b.env === "default") - Number(a.env === "default") || a.env.localeCompare(b.env, "en") || a.kind.localeCompare(b.kind, "en"));
  const agents = envs.filter((e) => e.kind === "agent");

  const edges: TopoEdge[] = [{ from: "browser", to: "core", what: "開啟 WebUI" }, ...LINKS];
  for (const { name, env } of agents) {
    edges.push(
      { from: "core", to: name, what: "開始對話、讀取狀態", quiet: true },
      { from: name, to: "miranda", what: "uran 的 tool" },
      { from: name, to: "egress", what: "網頁與 Claude 的連線" },
      { from: name, to: "portia", what: "下載套件" },
      { from: name, to: "db", what: "資料庫" },
      { from: name, to: `ssh-${env}`, what: "請它簽章，不經網路" },
      { from: name, to: "telemetry", what: "稽核紀錄", quiet: true },
    );
  }
  for (const { name } of envs.filter((e) => e.kind === "ssh")) edges.push({ from: "core", to: name, what: "載入私鑰", quiet: true });
  for (const [gate, x] of Object.entries(EXITS)) {
    edges.push(has.has(UPLINK) ? { from: gate, to: UPLINK, what: "交給提供對外網路的主機" } : { from: gate, to: x.to, what: x.what });
    if (gate !== "portia") edges.push({ from: gate, to: "audit", what: "連線紀錄", quiet: true });
  }

  const outside = new Set(Object.entries(EXITS).flatMap(([gate, x]) => (has.has(gate) && !has.has(UPLINK) ? [x.to] : [])));
  const shown = (id: string) => has.has(id) || (Object.hasOwn(FIXED, id) && (FIXED[id]!.kind === "host" || outside.has(id)));
  const cols = ORDER.map((c) => c.filter(shown));
  cols[2] = [...envs.map((e) => e.name), ...cols[2]!];
  const placed = new Set(cols.flat());
  cols[1]!.push(...names.filter((n) => !placed.has(n)));

  const rows = Math.max(...cols.map((c) => c.length));
  const nodes = cols.flatMap((ids, col) =>
    ids.map((id, row): TopoNode => {
      const fixed = has.has(id) ? undefined : FIXED[id];
      const info = serviceInfo(id);
      return {
        id,
        kind: fixed?.kind ?? "container",
        title: fixed?.title ?? info?.role ?? id,
        sub: fixed?.sub ?? (info ? id : "不認得的服務"),
        about: fixed?.about ?? info?.about ?? "",
        col,
        x: PAD + col * (BOX_W + GAP_X),
        y: HEAD + PAD + row * (BOX_H + GAP_Y),
      };
    }),
  );
  const ids = new Set(nodes.map((n) => n.id));
  return {
    nodes,
    edges: edges.filter((e) => ids.has(e.from) && ids.has(e.to)),
    w: PAD * 2 + COLUMNS.length * BOX_W + (COLUMNS.length - 1) * GAP_X,
    h: HEAD + PAD * 2 + rows * BOX_H + (rows - 1) * GAP_Y,
  };
}

/** 連線的路徑：不同欄從側邊到側邊；同一欄相鄰的上下直接連，隔開的從右側繞過 */
export function edgePath(a: TopoNode, b: TopoNode): string {
  if (a.col === b.col) {
    const [top, low] = a.y < b.y ? [a, b] : [b, a];
    if (low.y - top.y <= BOX_H + GAP_Y) return a.y < b.y ? `M${a.x + BOX_W / 2} ${a.y + BOX_H}V${b.y}` : `M${a.x + BOX_W / 2} ${a.y}V${b.y + BOX_H}`;
    const x = a.x + BOX_W;
    return `M${x} ${a.y + BOX_H / 2}C${x + 34} ${a.y + BOX_H / 2} ${x + 34} ${b.y + BOX_H / 2} ${x} ${b.y + BOX_H / 2}`;
  }
  const right = a.col < b.col;
  const x1 = right ? a.x + BOX_W : a.x;
  const x2 = right ? b.x : b.x + BOX_W;
  const y1 = a.y + BOX_H / 2;
  const y2 = b.y + BOX_H / 2;
  const dir = right ? 1 : -1;
  const bend = GAP_X * 0.6 * dir;
  if (Math.abs(a.col - b.col) === 1) return `M${x1} ${y1}C${x1 + bend} ${y1} ${x2 - bend} ${y2} ${x2} ${y2}`;
  // 跨欄：走終點那一列上方的空隙，不穿過中間欄的方塊 (看起來會像連到它)
  const gap = b.y - GAP_Y / 2;
  const side = GAP_X * dir;
  return `M${x1} ${y1}C${x1 + bend} ${y1} ${x1 + side - bend} ${gap} ${x1 + side} ${gap}H${x2 - side}C${x2 - side + bend} ${gap} ${x2 - bend} ${y2} ${x2} ${y2}`;
}
