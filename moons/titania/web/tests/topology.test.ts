import { describe, expect, it } from "vitest";
import type { ContainerStat } from "../src/api/types";
import { BOX_H, BOX_W, edgePath, topology } from "../src/lib/topology";

const rows = (...names: string[]): ContainerStat[] => names.map((name) => ({ name, state: "running", cpu_x10: null, mem_used: null, mem_limit: null, swap_used: null, swap_total: null, net_rx: null, net_tx: null, pids: null, ports: "" }));
const ids = (t: ReturnType<typeof topology>) => t.nodes.map((n) => n.id);
const has = (t: ReturnType<typeof topology>, from: string, to: string) => t.edges.some((e) => e.from === from && e.to === to);

describe("系統頁的拓樸", () => {
  const base = ["agent", "audit", "egress", "miranda", "portia", "telemetry", "titania"];
  it("只列現有的容器，與它們連到的外部", () => {
    const t = topology(rows(...base));
    expect(new Set(ids(t))).toEqual(new Set([...base, "browser", "core", "web", "registry"]));
    expect(has(t, "agent", "egress") && has(t, "egress", "web") && has(t, "portia", "registry") && has(t, "miranda", "core")).toBe(true);
    expect(has(t, "agent", "web"), "Agent 不直接連外").toBe(false);
    expect(ids(topology(rows(...base, "oberon", "egress-oberon")))).toContain("gitlab");
  });
  it("套件檢查只經自己的 proxy 連外", () => {
    const t = topology(rows(...base, "cressida", "egress-cressida"));
    expect(has(t, "core", "cressida") && has(t, "cressida", "egress-cressida") && has(t, "egress-cressida", "packages")).toBe(true);
    expect(t.edges.filter((e) => e.from === "cressida")).toHaveLength(1);
  });
  it("對外網路由別台提供時，proxy 都交給 uplink，不自己連外", () => {
    const t = topology(rows(...base, "oberon", "egress-oberon", "uplink"));
    for (const gate of ["egress", "portia", "egress-oberon"]) expect(t.edges.filter((e) => e.from === gate && !e.quiet).map((e) => e.to), gate).toEqual(["uplink"]);
    expect(has(t, "uplink", "core")).toBe(true);
    expect(t.nodes.filter((n) => n.kind === "outside")).toEqual([]);
  });
  it("替其他主機連出去的走自己的入口與 proxy", () => {
    const t = topology(rows(...base, "outlet", "egress-hosts"));
    expect(has(t, "core", "outlet") && has(t, "outlet", "egress-hosts") && has(t, "egress-hosts", "web") && has(t, "egress-hosts", "audit")).toBe(true);
    expect(t.edges.filter((e) => e.from === "outlet")).toHaveLength(1);
  });
  it("每條連線的兩端都在圖上；方塊不重疊、不超出範圍", () => {
    const t = topology(rows(...base, "agent-env-web", "ssh-web", "ssh-default", "db", "oberon", "egress-oberon", "oberon-github", "egress-github", "github-fetch", "egress-github-fetch", "cressida", "egress-cressida", "env-store", "env-owner", "vm-owner", "vm-files", "env-tags", "env-rust", "egress-components", "outlet", "egress-hosts", "agent-edit", "audit-report", "mystery"));
    const known = new Set(ids(t));
    for (const e of t.edges) expect(known.has(e.from) && known.has(e.to), `${e.from}>${e.to}`).toBe(true);
    expect(known.size).toBe(t.nodes.length);
    expect(new Set(t.edges.map((e) => `${e.from}>${e.to}`)).size).toBe(t.edges.length);
    for (const a of t.nodes) {
      expect(a.x >= 0 && a.y >= 0 && a.x + BOX_W <= t.w && a.y + BOX_H <= t.h, a.id).toBe(true);
      for (const b of t.nodes) if (a !== b) expect(Math.abs(a.x - b.x) >= BOX_W || Math.abs(a.y - b.y) >= BOX_H, `${a.id} ${b.id}`).toBe(true);
    }
  });
  it("簽章容器緊接在自己的 agent 之後，只接到自己的", () => {
    const t = topology(rows("ssh-web", "agent-env-web", "ssh-default", "agent"));
    expect(t.nodes.filter((n) => n.col === 2).map((n) => n.id)).toEqual(["agent", "ssh-default", "agent-env-web", "ssh-web"]);
    expect(has(t, "agent-env-web", "ssh-web")).toBe(true);
    expect(has(t, "agent", "ssh-web")).toBe(false);
  });
  it("不認得的服務照樣列出，沒有連線與說明；與固定節點同名的當成容器", () => {
    const t = topology(rows("egress", "nginx", "web"));
    expect(t.nodes.find((n) => n.id === "nginx")).toMatchObject({ kind: "container", title: "nginx", about: "" });
    expect(t.edges.some((e) => e.from === "nginx" || e.to === "nginx")).toBe(false);
    expect(t.nodes.filter((n) => n.id === "web")).toHaveLength(1);
    expect(t.nodes.find((n) => n.id === "web")!.kind).toBe("container");
  });
  it("跨欄的連線走在兩列之間的空隙", () => {
    const t = topology(rows("titania", "miranda", "agent", "ssh-default"));
    const at = (id: string) => t.nodes.find((n) => n.id === id)!;
    const y = Number(/ ([\d.]+)H/.exec(edgePath(at("core"), at("ssh-default")))![1]);
    for (const n of t.nodes.filter((x) => x.col === 1)) expect(y < n.y || y > n.y + BOX_H, n.id).toBe(true);
  });
});
