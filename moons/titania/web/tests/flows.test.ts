import { describe, expect, it } from "vitest";
import flowsCmdRs from "../../../../core/src/commands/flows.rs?raw";
import flowsRs from "../../../../core/src/flows.rs?raw";
import protoRs from "../../proto/src/flows.rs?raw";
import type { FlowDef, FlowRunDetail } from "../src/api/types";
import { addNode, bounds, checkBody, checkFlow, checkLabel, connect, cut, defBody, END, endAt, hit, lines, MAX_DO, MAX_EDGES, MAX_LABEL, MAX_NODES, MAX_OUTCOMES, MAX_POS, MAX_RUNS, MAX_SEATS, MAX_TEXT, needsYou, NODE_H, NODE_W, patchNode, removeNode, snap, template, TEMPLATES, waiting, walked } from "../src/lib/flows";
import { errorText, noticeText } from "../src/lib/coreText";

const AGENTS = ["main", "dev", "qa", "ops"];
const std = () => template("standard", AGENTS);
/** 範本之外要自己寫「要做的事」 */
const filled = (d: FlowDef): FlowDef => ({ ...d, nodes: d.nodes.map((n) => ({ ...n, text: n.text || "x" })) });

describe("流程的檢查", () => {
  it("上限同 proto", () => {
    for (const [name, value] of Object.entries({ MAX_NODES, MAX_EDGES, MAX_SEATS, MAX_OUTCOMES, MAX_RUNS, MAX_LABEL })) {
      expect(protoRs, name).toMatch(new RegExp(`pub const ${name}: \\w+ = ${value};`));
    }
    expect(protoRs).toContain("pub const MAX_POS: i32 = 10_000;");
    expect([MAX_POS, MAX_DO, MAX_TEXT]).toEqual([10_000, 4 * 1024, 8 * 1024]);
    expect(protoRs).toContain("pub const MAX_DO: usize = 4 * 1024;");
    expect(protoRs).toContain("pub const MAX_TEXT: usize = 8 * 1024;");
  });

  it("範本都能執行；只有一個 Agent 時委員會不投票", () => {
    for (const t of TEMPLATES) {
      expect(checkFlow(filled(template(t.key, AGENTS))), t.key).toBeNull();
      expect(checkFlow(filled(template(t.key, ["main"]))), t.key).toBeNull();
    }
    expect(template("council", AGENTS).nodes[1]).toMatchObject({ agents: ["main", "dev", "qa"], need: 2 });
    expect(template("council", ["main"]).nodes[1]!.need).toBeNull();
  });

  it.each([
    ["沒有下一步", (d: FlowDef) => ({ ...d, edges: d.edges.filter((e) => e.from !== "plan") }), "plan", "還沒有下一步"],
    ["結果沒有下一步", (d: FlowDef) => ({ ...d, edges: d.edges.filter((e) => e.when !== "退回") }), "review", "「退回」還沒有下一步"],
    ["人審的結果", (d: FlowDef) => ({ ...d, edges: d.edges.filter((e) => e.when !== "no") }), "me", "「退回」還沒有下一步"],
    ["走不到", (d: FlowDef) => ({ ...d, start: "dev" }), "plan", "走不到"],
    ["沒有結束", (d: FlowDef) => ({ ...d, edges: d.edges.map((e) => (e.to === END ? { ...e, to: "dev" } : e)) }), null, "走到結束"],
    ["空白的步驟", (d: FlowDef) => patchNode(d, "dev", { text: " " }), "dev", "要做的事不可空白"],
    ["名稱", (d: FlowDef) => patchNode(d, "dev", { name: "" }), "dev", "名稱不可空白"],
    ["三種結果投票", (d: FlowDef) => patchNode(d, "review", { agents: ["main", "dev"], outcomes: ["a", "b", "c"] }), "review", "2 種結果"],
    ["相同的結果", (d: FlowDef) => patchNode(d, "review", { outcomes: ["a", "a"] }), "review", "相同"],
  ] as [string, (d: FlowDef) => FlowDef, string | null, string][])("%s", (_, change, node, text) => {
    const p = checkFlow(change(std()));
    expect(p?.node).toBe(node);
    expect(p?.text).toContain(text);
  });

  it("文字：長度以 bytes 計、隱藏字元、可換行與 tab", () => {
    expect(checkBody("a\n\tb", 10)).toBeNull();
    expect(checkBody("中".repeat(4), 11)).toContain("最多");
    expect(checkBody("a\u202eb", 10)).toContain("bidi");
    expect([checkBody("", 10), checkBody("", 10, true)]).toEqual(["不可空白", null]);
    expect([checkLabel("a".repeat(40)), checkLabel(" "), checkLabel("a\nb")]).toEqual([null, "不可空白", "不可換行"]);
    expect(checkLabel("a".repeat(41))).toContain("40");
  });
});

describe("修改流程", () => {
  it("新增的步驟不重疊、id 不重複；刪除時連線一起刪，第一步換成剩下的", () => {
    let d = std();
    const a = addNode(d, ["main"], "plan");
    const b = addNode(a.def, ["main"], "plan");
    expect([a.id, b.id]).toEqual(["s1", "s2"]);
    d = b.def;
    for (const [i, n] of d.nodes.entries()) for (const o of d.nodes.slice(i + 1)) expect(Math.abs(n.x - o.x) >= NODE_W || Math.abs(n.y - o.y) >= NODE_H).toBe(true);
    const r = removeNode(std(), "plan");
    expect([r.start, r.edges.some((e) => e.from === "plan" || e.to === "plan")]).toEqual(["dev", false]);
  });

  it("拉線：先補還沒有下一步的結果，重複的不加", () => {
    const d = { ...std(), edges: std().edges.filter((e) => e.from !== "review") };
    const one = connect(d, "review", "me");
    const two = connect(one, "review", "dev");
    expect(two.edges.slice(-2)).toEqual([{ from: "review", to: "me", when: "通過" }, { from: "review", to: "dev", when: "退回" }]);
    expect(connect(std(), "plan", "dev")).toEqual(std());
    expect(connect(std(), "nope", "dev")).toEqual(std());
  });

  it("結果改名時連線跟著改；拿掉結果、換人做時不會兩條都走", () => {
    const whens = (d: FlowDef, id: string) => d.edges.filter((e) => e.from === id).map((e) => e.when);
    expect(whens(patchNode(std(), "review", { outcomes: ["好", "退回"] }), "review")).toEqual(["好", "退回"]);
    const none = patchNode(std(), "review", { outcomes: [] });
    expect(none.edges.filter((e) => e.from === "review")).toEqual([{ from: "review", to: "me", when: null }]);
    const mine = patchNode(std(), "review", { agents: [] });
    expect(mine.nodes[2]).toMatchObject({ outcomes: [], need: null });
    expect(whens(mine, "review")).toEqual(["yes", "no"]);
    const back = patchNode(mine, "review", { agents: ["main"] });
    expect([back.nodes[2]!.outcomes, whens(back, "review")]).toEqual([["通過", "退回"], ["通過", "退回"]]);
    const more = connect(patchNode(std(), "review", { outcomes: ["通過", "退回", "重想"] }), "review", "plan");
    const less = patchNode(more, "review", { outcomes: ["通過", "重想"] });
    expect(less.edges.filter((e) => e.from === "review").map((e) => [e.when, e.to])).toEqual([["通過", "me"], ["重想", "plan"]]);
    // 人數：投票時才有，不超過 Agent 數
    const three = patchNode(std(), "review", { agents: ["main", "dev", "qa"] });
    expect(three.nodes[2]!.need).toBe(2);
    expect(patchNode(patchNode(three, "review", { need: 3 }), "review", { agents: ["main", "dev"] }).nodes[2]!.need).toBe(2);
    expect(patchNode(three, "review", { agents: ["main"] }).nodes[2]!.need).toBeNull();
  });

  it("送出前整理名稱與座標", () => {
    const d = defBody(patchNode(std(), "dev", { name: " e\u0301 ", x: 1.4, y: 99_999 }));
    expect(d.nodes[1]).toMatchObject({ name: "é", x: 1, y: MAX_POS });
    expect(snap(14.9)).toBe(10);
  });
});

describe("畫布", () => {
  it("往右直接連，往回的繞到步驟外面；都在畫布的範圍內", () => {
    const d = std();
    const all = lines(d);
    expect(all).toHaveLength(6);
    expect(all[0]!.d).toBe("M150 32C180 32 180 32 210 32");
    const back = all.filter((l) => l.edge.to === "dev" && l.edge.from !== "plan");
    expect(back.map((l) => l.label.y > NODE_H || l.label.y < 0)).toEqual([true, true]);
    expect(back[0]!.label.y).not.toBe(back[1]!.label.y);
    const b = bounds(d, 30);
    for (const l of all) expect(l.label.y >= b.y && l.label.y <= b.y + b.h).toBe(true);
    expect(endAt(d)).toEqual({ x: 840, y: 16 });
    expect(b.x + b.w).toBe(840 + 64 + 30);
  });

  it("放開時在哪個步驟上", () => {
    const d = std();
    expect([hit(d, { x: 300, y: 30 }), hit(d, { x: 180, y: 30 }), hit(d, { x: 860, y: 30 })]).toEqual(["dev", null, END]);
  });

  it("截短：全形算兩格", () => {
    expect([cut("計畫 abc", 8), cut("計畫 abcd", 8), cut("計畫", 3)]).toEqual(["計畫 abc", "計畫 abc…", "計…"]);
  });
});

describe("執行", () => {
  const seat = { agent: "main", chat: null, chat_state: null, done: true, outcome: null, text: "", cut: false, error: null };
  const step = (node: string, state: string, from: string[]) => ({ node, name: node, nth: 1, state, outcome: null, note: "", from, seats: [seat], started_ms: 1, ended_ms: 1 });
  const run = (status: string): FlowRunDetail => ({ run: { id: 1, flow: 1, name: "x", text: "t", status, created_ms: 1, updated_ms: 1 }, def: std(), steps: [step("plan", "done", []), step("dev", "failed", ["plan"]), step("me", "wait", ["plan"])], ended: ["me"] });

  it("走過的連線、需要你的步驟", () => {
    expect([...walked(run("waiting"))]).toEqual(["plan>dev", "plan>me", "me>end"]);
    const two = run("waiting");
    two.steps = [step("review", "wait", []), step("me", "wait", [])];
    expect([waiting(two), waiting(run("running"))]).toEqual([["review", "me"], []]);
    expect(["waiting", "failed", "running", "stopped"].map((s) => needsYou(run(s)))).toEqual(["me", "dev", null, null]);
  });

  it("core 的通知與錯誤有中文", () => {
    const core = `${flowsCmdRs.split("#[cfg(test)]\nmod tests")[0]}${flowsRs.split("#[cfg(test)]")[0]}`;
    for (const [src, sent, text] of [
      ['waits for you at step \\"{s}\\"', 'flow run 3 "標準 "x"" waits for you at step "你確認"', "流程「標準 \"x\"」等你確認：你確認"],
      ['stopped at step \\"{s}\\": it reached its limit', 'flow run 3 "a" stopped at step "dev": it reached its limit', "流程「a」停在「dev」：到次數上限"],
      ['failed at step \\"{s}\\"', 'flow run 3 "a" failed at step "dev"', "流程「a」在「dev」失敗"],
      ["is stuck: no step can start", 'flow run 3 "a" is stuck: no step can start', "流程「a」停住了：沒有步驟能開始"],
      ['"finished"', 'flow run 3 "a" finished', "流程「a」完成"],
    ] as const) {
      expect(core, src).toContain(src);
      expect(noticeText(sent, "flow")).toBe(text);
    }
    for (const e of ["this flow was changed or removed in the meantime; reload it", "this step is not waiting for you", "this step did not fail or reach its limit", "the step to go to is still going", "this run is already over", "this run is stopped; resume it first", "this run is not stopped", "this run is not stuck", "it ended without a result", "its turn failed; open the chat to see why", "you stopped it", "its chat was archived", "its chat was deleted", "it handled an untrusted task, so its result is not used", "the core daemon restarted twice during this step"]) {
      expect(core, e).toContain(e);
      expect(errorText(e), e).toMatch(/[一-龥]/);
    }
    expect(core).toContain("already has a result, so its outcomes cannot change until it is over");
    for (const e of ["there are already 100 flows; remove some first", "there are already 50 runs going; stop some first", "flow 3 does not exist", "run 3 does not exist", 'step "a": agent dev does not exist', 'step "a" is still going, so it cannot be removed or change hands between you and an agent', 'step "a" already has a result, so its outcomes cannot change until it is over']) expect(errorText(e), e).toMatch(/[一-龥]/);
  });
});
