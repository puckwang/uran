import { describe, expect, it } from "vitest";
import type { ContainerStat, SystemView } from "../src/api/types";
import { BOX_H, BOX_W } from "../src/lib/topology";
import { ALL_W, bandsOf, FRAME_W, hotEdges, netRates, sshEdges, waysOf, type BandInput } from "../src/lib/topologyAll";

const c = (name: string, rx: number | null = null, tx: number | null = null): ContainerStat => ({ name, state: "running", cpu_x10: null, mem_used: null, mem_limit: null, swap_used: null, swap_total: null, net_rx: rx, net_tx: tx, pids: null, ports: "" });
const BASE = ["agent", "audit", "egress", "miranda", "portia", "telemetry", "titania", "oberon", "egress-oberon"];
const sys = (...names: string[]) => ({ containers: names.map((n) => c(n)) }) as SystemView;
const input = (host: string | null, s: SystemView | null = sys(...BASE), x: Partial<BandInput> = {}): BandInput => ({ host, sys: s, down: false, open: true, ...x });

describe("全部主機的拓樸", () => {
  const { bands, h } = bandsOf([input(null, sys(...BASE, "agent-env-web")), input("vm"), input("nas", null, { down: true }), input("old", sys(...BASE), { down: true, open: false })]);
  it("每台一個框，不重疊；對外的在框外，其他在框內", () => {
    bands.forEach((b, i) => {
      const next = bands[i + 1];
      if (next) expect(b.y + b.h).toBeLessThan(next.y);
      for (const n of b.open ? b.nodes : []) {
        expect(n.y >= b.y && n.y + BOX_H <= b.y + b.h, n.key).toBe(true);
        expect(n.kind === "outside" ? n.x > FRAME_W && n.x + BOX_W <= ALL_W : n.x + BOX_W < FRAME_W, n.key).toBe(true);
        for (const m of b.nodes) if (m !== n) expect(Math.abs(m.x - n.x) >= BOX_W || Math.abs(m.y - n.y) >= BOX_H, `${m.key} ${n.key}`).toBe(true);
      }
    });
    const last = bands[bands.length - 1]!;
    expect(last.y + last.h).toBeLessThanOrEqual(h);
  });
  it("瀏覽器只在 manager；沒有收到資料的沒有節點，也不能展開", () => {
    expect(bands.map((b) => b.nodes.some((n) => n.id === "browser"))).toEqual([true, false, false, false]);
    expect(bands[2]).toMatchObject({ open: false, nodes: [], edges: [] });
  });
  it("主機之間只有 manager 的 core 連出去；其他的連線不跨主機", () => {
    expect(sshEdges(bands).map((e) => [e.a, e.b, e.down])).toEqual([
      ["/core", "vm/core", false],
      ["/core", "nas/core", true],
      ["/core", "old/core", true],
    ]);
    for (const e of bands.flatMap((b) => b.edges)) expect(e.a.split("/")[0]).toBe(e.b.split("/")[0]);
  });
  it("路徑的每一步都是圖上的連線 (不會標出不存在的路)", () => {
    const edges = new Set([...bands.flatMap((b) => b.edges), ...sshEdges(bands)].flatMap((e) => [`${e.a}>${e.b}`]));
    const ways = waysOf(bands);
    expect(new Set(ways.map((w) => w.id))).toEqual(new Set(["web", "host", "claude", "sites", "ssh", "pkg", "gitlab", "fwd", "direct"]));
    for (const k of hotEdges(ways)) expect(edges.has(k), k).toBe(true);
    // Agent 對外一定先經過 proxy
    for (const w of ways.filter((x) => ["claude", "sites", "ssh", "pkg"].includes(x.id))) expect(w.steps).toHaveLength(3);
  });
  it("對外網路由 manager 提供的主機：由 SSH 回到 manager 才出去", () => {
    const list = bandsOf([input(null, sys(...BASE, "outlet", "egress-hosts")), input("vm", sys("agent", "egress", "portia", "uplink"))]).bands;
    expect(list[1]!.nodes.filter((n) => n.kind === "outside")).toEqual([]);
    const ways = waysOf(list).filter((w) => w.steps[0]!.keys[0] === "vm/agent");
    expect(ways.map((w) => w.id)).toEqual(["claude", "sites", "ssh", "pkg"]);
    const edges = new Set([...list.flatMap((b) => b.edges), ...sshEdges(list)].flatMap((e) => (e.type === "ssh" ? [`${e.a}>${e.b}`, `${e.b}>${e.a}`] : [`${e.a}>${e.b}`])));
    for (const k of hotEdges(ways)) expect(edges.has(k), k).toBe(true);
  });
  it("同一台的多個 Agent 合成一步；沒有 GitLab 的那台不列它", () => {
    const ways = waysOf(bandsOf([input(null, sys(...BASE, "agent-env-web")), input("vm", sys("agent", "egress"))]).bands);
    expect(ways.find((w) => w.id === "claude")!.steps[0]!.keys).toEqual(["/agent", "/agent-env-web"]);
    expect(ways.filter((w) => w.id === "gitlab").map((w) => w.steps[0]!.keys[0])).toEqual(["/agent"]);
  });
});

describe("流量", () => {
  it("前後兩次的差除以秒數", () => {
    const r = netRates([c("agent", 1_000, 500), c("egress", 10, 10)], [c("agent", 11_000, 3_000), c("egress", 10, 10)], 5_000);
    expect(r.get("agent")).toEqual({ rx: 2_000, tx: 500 });
    expect(r.get("egress")).toEqual({ rx: 0, tx: 0 });
  });
  it("重啟過 (累計變少)、讀不到、第一次出現或時間沒有前進的不算", () => {
    const r = netRates([c("a", 100, 100), c("b"), c("d", 1, 1)], [c("a", 5, 200), c("b", 9, 9), c("new", 9, 9), c("d")], 1_000);
    expect(r.size).toBe(0);
    for (const ms of [0, -1, NaN]) expect(netRates([c("a", 1, 1)], [c("a", 2, 2)], ms).size).toBe(0);
  });
});
