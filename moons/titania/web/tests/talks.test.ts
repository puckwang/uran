import { describe, expect, it } from "vitest";
import type { Talk, TalkThread, TalkView } from "../src/api/types";
import { countSpot, joinTalks, lineWidth, nodeText, RADIUS, talkGraph, talkLayout, threadName, type TalkGraph } from "../src/lib/talks";

const talk = (from: string, to: string, count = 1, last_ms = 1): Talk => ({ from, to, count, last_ms, kinds: { message: count } });
const thread = (id: string, root = "main", x: Partial<TalkThread> = {}): TalkThread => ({ id, agent: "dev", title: `標題 ${id}`, root, ...x });
const view = (threads: TalkThread[], list: Talk[]): TalkView => ({ threads, list });
/** main 有 n 個 Thread，後面的較新；lead 有一個 */
const crowd = (n: number): TalkView =>
  view(
    [...Array.from({ length: n }, (_, i) => thread(`t${i}`)), thread("x", "lead", { agent: "reviewer" })],
    [talk("you", "agent:main", 60, 999), talk("you", "agent:lead", 3, 998), talk("agent:lead", "thread:x", 4, 997), ...Array.from({ length: n }, (_, i) => talk("agent:main", `thread:t${i}`, i + 1, i + 1))],
  );

describe("關係圖的節點與線", () => {
  it("沒有對話過時沒有節點，不出錯", () => {
    for (const only of [null, "main"]) expect(talkLayout(talkGraph(view([], []), only, 24), 1040, false).at.size).toBe(0);
  });

  it("兩個方向合成一條線，各自的次數留著", () => {
    const g = talkGraph(view([thread("a")], [talk("agent:main", "thread:a", 3, 5), talk("thread:a", "agent:main", 2, 9)]), null, 10);
    expect(g.nodes.map((n) => [n.key, n.kind, n.name])).toEqual([["agent:main", "agent", "main"], ["thread:a", "thread", "標題 a"]]);
    expect(g.edges).toEqual([{ a: "agent:main", b: "thread:a", ab: 3, ba: 2, last_ms: 9, kinds: { message: 5 } }]);
  });

  it("超過上限時較早的收成一個，線的次數加在一起", () => {
    const g = talkGraph(crowd(30), null, 11);
    // 最近的 11 個：lead 的 x 與 main 最後 10 個
    expect(g.nodes.filter((n) => n.kind === "thread")).toHaveLength(11);
    const more = g.nodes.find((n) => n.kind === "more")!;
    expect([more.name, more.agent]).toEqual(["+20", "main"]);
    // 1 + 2 + … + 20
    expect(g.edges.find((e) => e.b === more.key)!.ab).toBe(210);
    // 只多一個時不收
    expect(talkGraph(crowd(11), null, 11).nodes.some((n) => n.kind === "more")).toBe(false);
  });

  it("只看一個主 Agent：它與它的 Thread，加上直接的對象", () => {
    const v = crowd(3);
    v.list.push(talk("thread:t0", "thread:x"));
    expect(talkGraph(v, "lead", 24).nodes.map((n) => n.key)).toEqual(["agent:lead", "thread:t0", "thread:x", "you"]);
  });

  it("沒有標題的寫明原因", () => {
    expect(threadName(thread("a", "main", { title: null }))).toBe("已刪除的 Thread");
    expect(threadName(thread("a", "main", { title: null, host: "vm1" }))).toBe("vm1 的 Thread");
  });

  it("粗細三級", () => {
    expect([1, 9, 10, 49, 50].map(lineWidth)).toEqual([1.5, 1.5, 3, 3, 5]);
  });
});

/** 圖案中心到線段的距離 */
function gap(p: { x: number; y: number }, a: { x: number; y: number }, b: { x: number; y: number }): number {
  const len = (b.x - a.x) ** 2 + (b.y - a.y) ** 2 || 1;
  const t = Math.min(1, Math.max(0, ((p.x - a.x) * (b.x - a.x) + (p.y - a.y) * (b.y - a.y)) / len));
  return Math.hypot(p.x - a.x - t * (b.x - a.x), p.y - a.y - t * (b.y - a.y));
}
function overlaps(g: TalkGraph, at: ReadonlyMap<string, { x: number; y: number }>): string[] {
  const out: string[] = [];
  for (const [i, m] of g.nodes.entries())
    for (const n of g.nodes.slice(i + 1)) {
      const [p, q] = [at.get(m.key)!, at.get(n.key)!];
      if (Math.hypot(p.x - q.x, p.y - q.y) < RADIUS[m.kind] + RADIUS[n.kind]) out.push(`${m.key} ${n.key}`);
    }
  return out;
}

describe("關係圖的位置", () => {
  for (const [name, w, n, limit] of [["桌面", 1040, 40, 24], ["手機", 334, 40, 10], ["一個 Thread", 1040, 1, 24]] as const) {
    it(`${name}：都在圖內、圖案不重疊、你在中間，同樣的資料排出同樣的圖`, () => {
      const g = talkGraph(crowd(n), null, limit);
      const { h, at } = talkLayout(g, w, false);
      for (const node of g.nodes) {
        const p = at.get(node.key)!;
        const r = RADIUS[node.kind];
        expect(p.x, node.key).toBeGreaterThanOrEqual(r);
        expect(p.x, node.key).toBeLessThanOrEqual(w - r);
        expect(p.y, node.key).toBeGreaterThanOrEqual(r);
        // 下方的字也在圖內
        expect(p.y + r + nodeText(node, w < 520, false).length * 14, node.key).toBeLessThanOrEqual(h);
      }
      expect(overlaps(g, at)).toEqual([]);
      expect(at.get("you")).toEqual({ x: w / 2, y: h / 2 });
      expect(talkLayout(g, w, false)).toEqual({ h, at });
    });
  }

  it("線不穿過別的節點的圖案", () => {
    const g = talkGraph(crowd(12), null, 24);
    const { at } = talkLayout(g, 1040, false);
    const hit = g.edges.flatMap((e) => g.nodes.filter((n) => n.key !== e.a && n.key !== e.b && gap(at.get(n.key)!, at.get(e.a)!, at.get(e.b)!) < RADIUS[n.kind]).map((n) => `${e.a}-${e.b} ${n.key}`));
    expect(hit).toEqual([]);
  });

  it("次數寫在線上，先寫離選取的節點較遠的一端，蓋到節點時換位置", () => {
    const g = talkGraph(view([thread("a"), thread("b")], [talk("agent:main", "thread:a"), talk("agent:main", "thread:b")]), null, 24);
    const at = new Map([["agent:main", { x: 100, y: 100 }], ["thread:a", { x: 500, y: 100 }], ["thread:b", { x: 100, y: 400 }]]);
    expect(countSpot(g, at, 1040, false, g.edges[0]!, "agent:main")).toEqual({ x: 340, y: 100 });
    expect(countSpot(g, at, 1040, false, g.edges[0]!, "thread:a").x).toBeCloseTo(260, 6);
    at.set("thread:b", { x: 340, y: 100 });
    expect(countSpot(g, at, 1040, false, g.edges[0]!, "agent:main").x).toBeCloseTo(300, 6);
  });

  it("多一個 Thread 時其他的大致留在原位", () => {
    const old = talkLayout(talkGraph(crowd(10), null, 24), 1040, false);
    const next = talkLayout(talkGraph(crowd(11), null, 24), 1040, false, old.at);
    const moved = [...old.at].map(([k, p]) => Math.hypot(next.at.get(k)!.x - p.x, next.at.get(k)!.y - p.y)).sort((a, b) => a - b);
    expect(moved[Math.floor(moved.length / 2)]).toBeLessThan(60);
  });

  it("沒有主 Agent (只有 Thread) 也排得出來", () => {
    const g = talkGraph(view([thread("a"), thread("b")], [talk("you", "thread:a"), talk("thread:a", "thread:b")]), null, 24);
    const { at } = talkLayout(g, 600, false);
    expect([...at.values()].every((p) => Number.isFinite(p.x) && Number.isFinite(p.y))).toBe(true);
    expect(overlaps(g, at)).toEqual([]);
  });
});

describe("看全部主機", () => {
  it("其他主機的 Agent 加上主機，你是同一個；跨主機的只算送出的那台", () => {
    const here = view([thread("t", "main", { agent: "vm1:dev", title: null, host: "vm1" })], [talk("you", "agent:main", 2), talk("agent:main", "thread:t", 5)]);
    const vm = view([thread("t", "mac:main"), thread("u", "main")], [talk("you", "agent:main", 7), talk("agent:mac:main", "thread:t", 5), talk("agent:main", "thread:u", 1), talk("thread:u", "thread:t", 1)]);
    const all = joinTalks([{ host: null, view: here }, { host: "vm1", view: vm }]);
    expect(all.list.map((t) => `${t.from} ${t.to} ${t.count}`)).toEqual(["you agent:main 2", "agent:main thread:t 5", "you agent:vm1:main 7", "agent:vm1:main thread:u 1", "thread:u thread:t 1"]);
    // 主 Agent 由開它的那台知道，標題由執行它的那台知道
    expect(all.threads).toEqual([
      { id: "t", agent: "vm1:dev", title: "標題 t", root: "main", host: "vm1" },
      { id: "u", agent: "vm1:dev", title: "標題 u", root: "vm1:main", host: "vm1" },
    ]);
  });

  it("其他主機找這台的 Agent：那一台對這台的稱呼換回來，不多一個節點", () => {
    const here = view([], [talk("you", "agent:main", 2)]);
    const vm: TalkView = { ...view([thread("u", "dev")], [talk("agent:dev", "agent:mac:main", 3), talk("agent:dev", "agent:vm2:ops", 1), talk("thread:u", "agent:mac:main", 1)]), asker: "mac" };
    const all = joinTalks([{ host: null, view: here }, { host: "vm1", view: vm }]);
    expect(all.list.map((t) => `${t.from} ${t.to}`)).toEqual(["you agent:main", "agent:vm1:dev agent:main", "agent:vm1:dev agent:vm2:ops", "thread:u agent:main"]);
    expect(talkGraph(all, null, 24).nodes.filter((n) => n.name === "main")).toHaveLength(1);
  });

  it("其他主機在這台開的 Thread：算這台的，連結開得到；只傳過訊息的不蓋掉真正的 Agent", () => {
    const here = view([thread("t", "mac2:main", { agent: "dev" })], [talk("you", "thread:t", 1)]);
    const vm: TalkView = { ...view([thread("t", "main", { agent: "mac:dev", title: null, host: "mac" }), thread("v", "main", { agent: "vm2:?", title: null, host: "vm2" })], [talk("agent:main", "thread:t", 2), talk("agent:main", "thread:v", 1)]), asker: "mac" };
    const vm2 = view([thread("v", "x:main", { agent: "ops" })], [talk("you", "thread:v", 1)]);
    const want = [
      { id: "t", agent: "dev", title: "標題 t", root: "vm1:main" },
      { id: "v", agent: "vm2:ops", title: "標題 v", root: "x:main", host: "vm2" },
    ];
    expect(joinTalks([{ host: null, view: here }, { host: "vm1", view: vm }, { host: "vm2", view: vm2 }]).threads).toEqual(want);
    expect(joinTalks([{ host: null, view: here }, { host: "vm2", view: vm2 }, { host: "vm1", view: vm }]).threads).toEqual(want);
  });

  it("送出的那台不在畫面上時，用收到的那台記的", () => {
    const all = joinTalks([{ host: null, view: view([], [talk("agent:vm2:ops", "agent:main", 3)]) }, { host: "vm1", view: view([], []) }]);
    expect(all.list).toHaveLength(1);
  });
});
