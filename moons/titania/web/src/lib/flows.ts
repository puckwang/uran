// 流程頁的資料 (docs/web/flows.md)：範本、檢查 (同 proto 的 flows.rs，以伺服器為準)、修改、畫布的位置與連線。

import { isFar } from "./coordinate";
import { splitFar } from "./hostScope";
import type { FlowBrief, FlowDef, FlowEdge, FlowNode, FlowRun, FlowRunDetail, FlowSeat, FlowShape, FlowStep } from "../api/types";
import type { Tone } from "../components/ui";
import { errorText } from "./coreText";
import { checkText, nfc, utf8Bytes, type Check } from "./validate";

/** proto 的 flows.rs */
export const MAX_NODES = 30;
export const MAX_EDGES = 100;
export const MAX_SEATS = 5;
export const MAX_OUTCOMES = 5;
export const MAX_RUNS = 10;
export const MAX_DO = 4096;
export const MAX_TEXT = 8192;
export const MAX_LABEL = 40;
export const MAX_POS = 10_000;
export const END = "end";
export const YES = "yes";
export const NO = "no";

export const human = (n: FlowNode): boolean => n.agents.length === 0;
/** 連線可以指定的結果 */
export const results = (n: FlowNode): string[] => (human(n) ? [YES, NO] : n.outcomes);
/** 結果的顯示：人審固定為同意、退回 */
export const outcomeText = (n: FlowNode | undefined, o: string): string => (n && human(n) ? (o === YES ? "同意" : o === NO ? "退回" : o) : o);

// ---------------------------------------------------------------- 範本與修改

export function newNode(id: string, name: string, agents: string[], x: number, y: number, more: Partial<FlowNode> = {}): FlowNode {
  return { id, name, agents, text: "", outcomes: [], need: null, all: false, fresh: false, x, y, ...more };
}

export type Template = "standard" | "council" | "split" | "blank";
export const TEMPLATES: { key: Template; name: string; about: string }[] = [
  { key: "standard", name: "標準開發", about: "計畫、實作、審查，退回時再改，最後由你確認" },
  { key: "council", name: "委員會", about: "幾個 Agent 各自投票，不夠人同意就退回再改" },
  { key: "split", name: "分頭進行", about: "兩個步驟同時做，都做完再整合" },
  { key: "blank", name: "空白", about: "從一個步驟開始" },
];

const PLAN = "讀程式與文件，寫出要改什麼、怎麼驗證。不要改程式。";
const DEV = "依前面的計畫或退回的原因修改程式與測試，跑過相關測試。結果寫明改了什麼、測試結果，以及分支或 MR。";
const REVIEW = "看實際的差異，跑測試，確認做到任務要求的。不要改程式。退回時逐項寫出要改什麼。";
/** 先填好才存得了 */
const BLANK = "完成任務，寫出做了什麼。";

export function template(key: Template, agents: readonly string[]): FlowDef {
  const a = agents.slice(0, 1);
  const e = (from: string, to: string, when: string | null = null): FlowEdge => ({ from, to, when });
  const review = (x: number, y: number, more: Partial<FlowNode> = {}) => newNode("review", "審查", a, x, y, { text: REVIEW, outcomes: ["通過", "退回"], fresh: true, ...more });
  switch (key) {
    case "standard":
      return {
        start: "plan",
        max_runs: 3,
        nodes: [newNode("plan", "計畫", a, 0, 0, { text: PLAN }), newNode("dev", "實作", a, 210, 0, { text: DEV }), review(420, 0), newNode("me", "你確認", [], 630, 0)],
        edges: [e("plan", "dev"), e("dev", "review"), e("review", "me", "通過"), e("review", "dev", "退回"), e("me", END, YES), e("me", "dev", NO)],
      };
    case "council": {
      const seats = agents.slice(0, 3);
      const vote = seats.length > 1 ? { agents: seats, need: Math.floor(seats.length / 2) + 1 } : {};
      return {
        start: "dev",
        max_runs: 3,
        nodes: [newNode("dev", "實作", a, 0, 0, { text: DEV }), review(210, 0, { name: "委員會", ...vote })],
        edges: [e("dev", "review"), e("review", END, "通過"), e("review", "dev", "退回")],
      };
    }
    case "split":
      return {
        start: "plan",
        max_runs: 3,
        nodes: [
          newNode("plan", "計畫", a, 0, 70, { text: `${PLAN}把工作分成互不影響的兩份。` }),
          newNode("one", "第一份", a, 210, 0, { text: "做計畫中的第一份。" }),
          newNode("two", "第二份", a, 210, 140, { text: "做計畫中的第二份。" }),
          newNode("join", "整合", a, 420, 70, { text: "合併兩份的結果，跑完整測試。", all: true }),
        ],
        edges: [e("plan", "one"), e("plan", "two"), e("one", "join"), e("two", "join"), e("join", END)],
      };
    case "blank":
      return { start: "s1", max_runs: 3, nodes: [newNode("s1", "步驟 1", a, 0, 0, { text: BLANK })], edges: [e("s1", END)] };
  }
}

/** 清單的縮圖：只有位置與連線 */
export function shapeDef({ nodes, edges }: FlowShape): FlowDef {
  const id = (i: number) => `n${i}`;
  return { start: id(0), max_runs: 1, nodes: nodes.map(([x, y], i) => newNode(id(i), "", [], x, y)), edges: edges.map(([from, to]) => ({ from: id(from), to: to === null ? END : id(to), when: null })) };
}

/** 新流程的名稱：已經有時加上編號 */
export function freeName(want: string, taken: readonly string[]): string {
  let name = want;
  for (let n = 2; taken.includes(name); n += 1) name = `${want} ${n}`;
  return name;
}

/** 新增步驟：放在 `after` 的右邊 (沒有時放最右邊)，不和別的重疊 */
export function addNode(d: FlowDef, agents: string[], after: string | null): { def: FlowDef; id: string } {
  let n = 1;
  while (d.nodes.some((x) => x.id === `s${n}`)) n += 1;
  const id = `s${n}`;
  const from = d.nodes.find((x) => x.id === after) ?? d.nodes.reduce<FlowNode | undefined>((a, b) => (a && a.x >= b.x ? a : b), undefined);
  const x = clampPos((from?.x ?? -COL) + COL);
  let y = from?.y ?? 0;
  while (d.nodes.some((o) => Math.abs(o.x - x) < NODE_W && Math.abs(o.y - y) < NODE_H + 20)) y += NODE_H + 40;
  return { def: { ...d, nodes: [...d.nodes, newNode(id, `步驟 ${n}`, agents, x, clampPos(y))] }, id };
}

export function removeNode(d: FlowDef, id: string): FlowDef {
  const nodes = d.nodes.filter((n) => n.id !== id);
  return { ...d, nodes, edges: d.edges.filter((e) => e.from !== id && e.to !== id), start: d.start === id ? (nodes[0]?.id ?? "") : d.start };
}

const sameEdge = (a: FlowEdge, b: FlowEdge) => a.from === b.from && a.to === b.to && a.when === b.when;

/** 連線；結果預設為還沒有下一步的第一個。已經有相同的連線時不變 */
export function connect(d: FlowDef, from: string, to: string): FlowDef {
  const n = d.nodes.find((x) => x.id === from);
  if (!n || d.edges.length >= MAX_EDGES) return d;
  const out = d.edges.filter((e) => e.from === from);
  const free = out.some((e) => e.when === null) ? undefined : results(n).find((r) => !out.some((e) => e.when === r));
  const edge = { from, to, when: free ?? null };
  return out.some((e) => e.to === to && (e.when === null || sameEdge(e, edge))) ? d : { ...d, edges: [...d.edges, edge] };
}

/** 改步驟；連線跟著結果走。拿掉的結果連線一起拿掉：改成每次都走的話，通過與退回會同時走 */
export function patchNode(d: FlowDef, id: string, p: Partial<FlowNode>): FlowDef {
  const old = d.nodes.find((n) => n.id === id);
  if (!old) return d;
  const next = { ...old, ...p };
  const handed = human(old) !== human(next);
  if (human(next)) {
    next.outcomes = [];
    delete next.edits;
  } else if (handed && next.outcomes.length === 0 && d.edges.some((e) => e.from === id && e.when !== null)) {
    // 由你改成 Agent：同意、退回變成它的結果
    next.outcomes = ["通過", "退回"];
  }
  const votes = next.agents.length > 1 && next.outcomes.length > 0;
  next.need = votes ? Math.min(next.need ?? Math.floor(next.agents.length / 2) + 1, next.agents.length) : null;
  const [was, now] = [results(old), results(next)];
  const byPlace = handed || was.length === now.length;
  const always = d.edges.some((e) => e.from === id && e.when === null);
  // 沒有結果了：只留第一條
  const kept = always ? undefined : d.edges.find((e) => e.from === id);
  const edges = d.edges.flatMap((e): FlowEdge[] => {
    if (e.from !== id || e.when === null) return [e];
    if (now.length === 0) return e === kept ? [{ ...e, when: null }] : [];
    const when = byPlace ? now[was.indexOf(e.when)] : now.find((r) => r === e.when);
    return when === undefined ? [] : [{ ...e, when }];
  });
  return { ...d, nodes: d.nodes.map((n) => (n.id === id ? next : n)), edges: edges.filter((e, i) => edges.findIndex((x) => sameEdge(x, e)) === i) };
}

/** 送出前：名稱去掉前後空白、文字轉 NFC、座標取整數 */
export function defBody(d: FlowDef): FlowDef {
  const label = (s: string) => nfc(s).trim();
  return {
    ...d,
    nodes: d.nodes.map((n) => ({ ...n, name: label(n.name), text: nfc(n.text), outcomes: n.outcomes.map(label), x: clampPos(n.x), y: clampPos(n.y) })),
    edges: d.edges.map((e) => ({ ...e, when: e.when === null ? null : label(e.when) })),
  };
}

// ---------------------------------------------------------------- 檢查

export function checkLabel(s: string): Check {
  const t = nfc(s).trim();
  return t === "" ? "不可空白" : Array.from(t).length > MAX_LABEL ? `最多 ${MAX_LABEL} 個字` : checkText(t, false);
}

/** 要給 Agent 的文字：`max` bytes 以內 (換行與 tab 可以) */
export function checkBody(s: string, max: number, empty = false): Check {
  const t = nfc(s);
  if (!empty && t.trim() === "") return "不可空白";
  return utf8Bytes(t) > max ? `最多 ${max / 1024} KiB` : checkText(t.replaceAll("\t", " "), true);
}

export interface Problem {
  /** 有問題的步驟；整個流程的為 null */
  node: string | null;
  text: string;
}

/** 流程能不能執行；null 為可以 */
export function checkFlow(raw: FlowDef): Problem | null {
  const d = defBody(raw);
  const whole = (text: string): Problem => ({ node: null, text });
  if (d.nodes.length === 0 || d.nodes.length > MAX_NODES) return whole(`需要 1 到 ${MAX_NODES} 個步驟`);
  if (d.edges.length > MAX_EDGES) return whole(`最多 ${MAX_EDGES} 條連線`);
  for (const n of d.nodes) {
    const bad = checkNode(n);
    if (bad) return { node: n.id, text: bad };
  }
  for (const n of d.nodes) {
    const out = d.edges.filter((e) => e.from === n.id);
    if (out.length === 0) return { node: n.id, text: "還沒有下一步" };
    const miss = results(n).find((r) => !out.some((e) => e.when === null || e.when === r));
    if (miss !== undefined) return { node: n.id, text: `「${outcomeText(n, miss)}」還沒有下一步` };
  }
  const seen = reach(d);
  const lost = d.nodes.find((n) => !seen.has(n.id));
  if (lost) return { node: lost.id, text: "從第一步走不到這裡" };
  return seen.has(END) ? null : whole("沒有任何一條路走到結束");
}

function checkNode(n: FlowNode): string | null {
  const name = checkLabel(n.name);
  if (name) return `名稱${name}`;
  if (n.agents.length > MAX_SEATS) return `最多 ${MAX_SEATS} 個 Agent`;
  const text = checkBody(n.text, MAX_DO, human(n));
  if (text) return `要做的事${text}`;
  for (const o of n.outcomes) {
    const bad = checkLabel(o);
    if (bad) return `結果${bad}`;
  }
  if (new Set(n.outcomes).size !== n.outcomes.length) return "有兩個相同的結果";
  if (n.outcomes.length === 1 || n.outcomes.length > MAX_OUTCOMES) return `結果要 2 到 ${MAX_OUTCOMES} 種，或都不要`;
  return n.agents.length > 1 && n.outcomes.length > 2 ? "多個 Agent 投票只能有 2 種結果" : null;
}

function reach(d: FlowDef): Set<string> {
  const seen = new Set<string>();
  const queue = [d.start];
  for (let id = queue.pop(); id !== undefined; id = queue.pop()) {
    if (seen.has(id)) continue;
    seen.add(id);
    for (const e of d.edges) if (e.from === id) queue.push(e.to);
  }
  return seen;
}

// ---------------------------------------------------------------- 畫布

export const NODE_W = 150;
export const NODE_H = 64;
export const END_W = 64;
const COL = 210;
const GAP = 60;
const clampPos = (n: number) => Math.max(-MAX_POS, Math.min(MAX_POS, Math.round(n)));

export interface Point {
  x: number;
  y: number;
}
export interface Box extends Point {
  w: number;
  h: number;
}

/** 對齊到 10 */
export const snap = (n: number): number => clampPos(Math.round(n / 10) * 10);

/** 「結束」不存位置：放在最右邊，與第一個連到它的步驟同高 */
export function endAt(d: FlowDef): Point {
  const x = Math.max(...d.nodes.map((n) => n.x), 0) + NODE_W + GAP;
  const from = d.edges.find((e) => e.to === END)?.from;
  const n = d.nodes.find((o) => o.id === from) ?? d.nodes[0];
  return { x, y: (n?.y ?? 0) + (NODE_H - END_W / 2) / 2 };
}

const boxOf = (d: FlowDef, id: string): Box | null => {
  if (id === END) return { ...endAt(d), w: END_W, h: END_W / 2 };
  const n = d.nodes.find((o) => o.id === id);
  return n ? { x: n.x, y: n.y, w: NODE_W, h: NODE_H } : null;
};

export interface Line {
  edge: FlowEdge;
  /** SVG path */
  d: string;
  label: Point;
}

/** 連線的路徑：往右的直接連；往回的從下方 (同一對步驟之間的第二條起，或較高的，從上方) 繞 */
export function lines(def: FlowDef): Line[] {
  const out: Line[] = [];
  let back = 0;
  for (const edge of def.edges) {
    const [a, b] = [boxOf(def, edge.from), boxOf(def, edge.to)];
    if (!a || !b) continue;
    const twin = def.edges.filter((e) => e.from === edge.from && e.to === edge.to);
    const shift = twin.indexOf(edge) * 22;
    if (b.x >= a.x + a.w) {
      const [x1, y1, x2, y2] = [a.x + a.w, a.y + a.h / 2 + shift, b.x, b.y + b.h / 2];
      const m = (x1 + x2) / 2;
      out.push({ edge, d: `M${x1} ${y1}C${m} ${y1} ${m} ${y2} ${x2} ${y2}`, label: { x: m, y: (y1 + y2) / 2 } });
      continue;
    }
    const up = back % 2 === 1;
    const far = 34 + Math.floor(back / 2) * 26;
    back += 1;
    const y = up ? Math.min(a.y, b.y) - far : Math.max(a.y + a.h, b.y + b.h) + far;
    const [x1, y1] = [a.x + a.w * 0.6, up ? a.y : a.y + a.h];
    const [x2, y2] = [b.x + b.w * 0.4, up ? b.y : b.y + b.h];
    const [r, s] = [x2 < x1 ? -12 : 12, up ? 12 : -12];
    out.push({ edge, d: `M${x1} ${y1}V${y + s}Q${x1} ${y} ${x1 + r} ${y}H${x2 - r}Q${x2} ${y} ${x2} ${y + s}V${y2}`, label: { x: (x1 + x2) / 2, y } });
  }
  return out;
}

/** 畫布要多大：所有步驟、結束與往回的連線，四周留白 */
export function bounds(d: FlowDef, pad: number): Box {
  const boxes = [...d.nodes.map((n) => boxOf(d, n.id)!), boxOf(d, END)!];
  const ys = lines(d).map((l) => l.label.y);
  const x = Math.min(...boxes.map((b) => b.x)) - pad;
  const y = Math.min(...boxes.map((b) => b.y), ...ys) - pad;
  return { x, y, w: Math.max(...boxes.map((b) => b.x + b.w)) + pad - x, h: Math.max(...boxes.map((b) => b.y + b.h), ...ys) + pad - y };
}

/** 點在哪個步驟 (或結束) 上 */
export function hit(d: FlowDef, p: Point): string | null {
  const inside = (b: Box | null) => b !== null && p.x >= b.x - 8 && p.x <= b.x + b.w + 8 && p.y >= b.y - 8 && p.y <= b.y + b.h + 8;
  return d.nodes.filter((n) => inside(boxOf(d, n.id))).at(-1)?.id ?? (inside(boxOf(d, END)) ? END : null);
}

/** 依寬度截短：全形算 2，其他算 1 */
export function cut(s: string, max: number): string {
  let used = 0;
  let out = "";
  for (const c of s) {
    used += c > "\u2E7F" ? 2 : 1;
    if (used > max) return `${out}…`;
    out += c;
  }
  return out;
}

/** 步驟的第二行：由誰做 */
export const whoText = (n: FlowNode): string => (human(n) ? "你" : n.need !== null ? `${n.need}/${n.agents.length} 同意 · ${n.agents.join("、")}` : n.agents.join("、"));

// ---------------------------------------------------------------- 執行

export function runState(status: string): { tone: Tone; label: string } {
  switch (status) {
    case "running":
      return { tone: "run", label: "執行中" };
    case "waiting":
      return { tone: "warn", label: "等你確認" };
    case "limit":
      return { tone: "warn", label: "到次數上限" };
    case "failed":
      return { tone: "bad", label: "失敗" };
    case "stuck":
      return { tone: "warn", label: "停住" };
    case "done":
      return { tone: "ok", label: "完成" };
    case "stopped":
      return { tone: "off", label: "已停止" };
    default:
      return { tone: "off", label: status };
  }
}

export function stepState(s: FlowStep): { tone: Tone; label: string } {
  switch (s.state) {
    case "run":
      if (s.seats.some((x) => x.chat_state === "waiting")) return { tone: "warn", label: "等你回答" };
      return s.seats.some((x) => x.off) ? { tone: "warn", label: "等主機連上" } : { tone: "run", label: "進行中" };
    case "wait":
      return { tone: "warn", label: "等你確認" };
    case "limit":
      return { tone: "warn", label: "到次數上限" };
    case "failed":
      return { tone: "bad", label: "失敗" };
    case "done":
      return { tone: "ok", label: "完成" };
    case "left":
      return { tone: "off", label: "跳過" };
    default:
      return { tone: "off", label: s.state };
  }
}

/** Agent 正在做 (不是在等你) */
export const stepLive = (s: FlowStep | undefined): boolean => s !== undefined && stepState(s).tone === "run";

/** 步驟最近一次；還沒走到時為 undefined */
export const lastStep = (r: FlowRunDetail, node: string): FlowStep | undefined => r.steps.filter((s) => s.node === node).at(-1);

/** 要使用者處理的步驟：等你確認、到上限、失敗 (整次停下來時) */
export function needsYou(r: FlowRunDetail): string | null {
  const want = { waiting: "wait", limit: "limit", failed: "failed" }[r.run.status];
  return want === undefined ? null : (r.steps.filter((s) => s.state === want).at(-1)?.node ?? null);
}

/** 每個還在等使用者的步驟 (分頭進行時可能不只一個) */
export function waiting(r: FlowRunDetail): string[] {
  const one = needsYou(r);
  return one === null ? [] : r.def.nodes.map((n) => n.id).filter((id) => id === one || (r.run.status !== "stopped" && lastStep(r, id)?.state === "wait"));
}

/** 走過的連線 (`from>to`) */
export function walked(r: FlowRunDetail): Set<string> {
  return new Set([...r.steps.flatMap((s) => s.from.map((f) => `${f}>${s.node}`)), ...r.ended.map((f) => `${f}>${END}`)]);
}

// ---------------------------------------------------------------- 對話

/** 在等你：等你確認、到上限、失敗、停住，或步驟在等你回答權限詢問 */
export const runNeedsYou = (r: FlowRun): boolean => ["waiting", "limit", "failed", "stuck"].includes(r.status) || (r.asks ?? null) !== null;

/** 進度卡的步驟：走過的依第一次走到的順序，其餘照流程的順序 */
export function cardNodes(r: FlowRunDetail): FlowNode[] {
  const seen = [...new Set(r.steps.map((s) => s.node))];
  const at = (n: FlowNode) => (seen.includes(n.id) ? seen.indexOf(n.id) : seen.length);
  return [...r.def.nodes].sort((a, b) => at(a) - at(b));
}

/** 失敗的原因；其他主機的前面有主機的名稱 */
export function seatError(x: Pick<FlowSeat, "agent" | "error">): string | null {
  if (x.error === null) return null;
  const host = isFar(x.agent) ? `${splitFar(x.agent)[0]}: ` : "";
  if (host === "" || !x.error.startsWith(host)) return errorText(x.error) ?? x.error;
  const why = x.error.slice(host.length);
  return `${host.slice(0, -2)}：${errorText(why) ?? why}`;
}

/** 一行的摘要：失敗的原因，或結果的第一行 */
export function summary(s: FlowStep): string {
  const bad = s.seats.find((x) => x.error !== null);
  if (s.state === "failed" && bad) return seatError(bad) ?? "";
  if (s.seats.length > 1) return "";
  const text = s.seats.length === 0 ? s.note : s.seats[0]!.text;
  return text.trim().split(/[\r\n]/, 1)[0]!;
}

/** 最後做完的 Agent 步驟的結果；只有一行的已經在步驟那行 */
export function lastResult(r: FlowRunDetail): string | null {
  const s = r.steps.filter((x) => x.state === "done" && x.seats.length > 0).at(-1);
  if (!s) return null;
  const text = s.seats.length === 1 ? s.seats[0]!.text.trim() : s.seats.map((x) => `${x.agent}：${x.text.trim()}`).join("\n\n");
  return text.includes("\n") ? text : null;
}

/** 清單上的狀態：執行中但步驟在等你回答時，寫等你 */
export const runLabel = (r: FlowRun): { tone: Tone; label: string } => (r.status === "running" && runNeedsYou(r) ? { tone: "warn", label: "等你回答" } : runState(r.status));

/** 流程卡片的狀態：等你的優先，其次是執行中；都沒有時為 null */
export function cardRun(runs: readonly FlowRun[], flow: number): FlowRun | null {
  const mine = runs.filter((r) => r.flow === flow);
  return mine.find(runNeedsYou) ?? mine.find((r) => r.status === "running") ?? null;
}

const COMMAND = /^\/(?:流程|flow)(?:\s+|$)/;

/** 選了流程後輸入框的內容，接著寫任務 */
export const commandOf = (name: string): string => `/流程 ${name} `;

const same = (s: string) => s.normalize("NFC");
/** 指令指到的流程：名稱最長的一個，後面是空白或結尾 */
function named(rest: string, flows: readonly FlowBrief[]): FlowBrief[] {
  const hits = flows.filter((f) => rest === same(f.name) || (rest.startsWith(same(f.name)) && /^\s/.test(rest.slice(same(f.name).length))));
  const max = Math.max(0, ...hits.map((f) => f.name.length));
  return hits.filter((f) => f.name.length === max);
}

export type FlowCommand = { flow: FlowBrief; text: string } | { error: string };

/** `/流程 <名稱> <任務>` (或 `/flow`)；不是這個指令時為 null，照一般訊息送出 */
export function flowCommand(input: string, flows: readonly FlowBrief[]): FlowCommand | null {
  const s = same(input).trim();
  const m = COMMAND.exec(s);
  if (!m) return null;
  const rest = s.slice(m[0].length);
  const hits = named(rest, flows);
  if (hits.length > 1) return { error: "有同名的流程，請到流程頁執行" };
  const flow = hits[0];
  if (!flow) return { error: flows.length === 0 ? "還沒有流程，先到流程頁新增" : rest === "" ? "寫下流程的名稱與任務" : "找不到這個流程" };
  const text = rest.slice(same(flow.name).length).trim();
  if (text === "") return { error: "寫下任務" };
  const bad = checkBody(text, MAX_TEXT);
  return bad ? { error: bad } : { flow, text };
}

/** 輸入時列出的流程：打了 `/`、指令的開頭，或還沒寫完的名稱 */
export function flowChoices(input: string, flows: readonly FlowBrief[]): FlowBrief[] {
  const s = same(input);
  if (!s.startsWith("/") || s.includes("\n")) return [];
  const m = COMMAND.exec(s);
  const word = m ? s.slice(m[0].length) : s.slice(1);
  if (m && named(word, flows).length > 0 && word !== word.trimEnd()) return [];
  if (!m && ["流程", "flow"].some((c) => c.startsWith(word))) return [...flows];
  const w = word.trim().toLowerCase();
  // 不是這個指令 (例：Claude 的 `/init`)：只列名稱以它開頭的，不搶走 Enter
  return flows.filter((f) => (m ? same(f.name).toLowerCase().includes(w) : same(f.name).toLowerCase().startsWith(w)));
}
