// 流程改了什麼、放寬了什麼 (core 的 flow_edit.rs) → 中文；不認得的照原文。
// 樣本 tests/fixtures/flow_changes.json 由 core 的測試產生，格式改變時兩邊的測試都會失敗。

/** Rust 字串常值 (`{:?}`) */
const STR = '"(?:[^"\\\\]|\\\\.)*"';
const STRS = `(${STR}(?:, ${STR})*)`;
const AGENT = "([a-z][a-z0-9_-]*)";
const AGENTS = "(you|[a-z][a-z0-9_-]*(?:, [a-z][a-z0-9_-]*)*)";
const STEP = `(${STR}|the end)`;

/** 名稱加上「」；有跳脫字元的留著引號，看得到跳脫 */
const named = (q: string): string => (q === "the end" ? "結束" : `「${/^"[^\\]*"$/.test(q) ? q.slice(1, -1) : q}」`);
const list = (s: string): string => (s === "none" ? "沒有" : (s.match(new RegExp(STR, "gsu")) ?? []).map(named).join("、"));
const who = (s: string): string => (s === "you" ? "你" : s.split(", ").join("、"));

type Rule = readonly [re: RegExp, make: (...g: string[]) => string];
const rule = (pattern: string, make: Rule[1]): Rule => [new RegExp(`^${pattern}$`, "su"), make];

const TIMES = rule("runs each step up to ([0-9]+) times(?: \\(was ([0-9]+)\\))?", (now, was) => `每步最多做 ${now} 次${was === undefined ? "" : ` (原本 ${was} 次)`}`);

const CHANGES: readonly Rule[] = [
  rule(`renamed the flow to (${STR})`, (name) => `流程改名為${named(name!)}`),
  rule(`removed step (${STR}) by ${AGENTS}`, (name, by) => `刪除${named(name!)} (${who(by!)})`),
  rule(`added step (${STR}) by ${AGENTS}`, (name, by) => `新增${named(name!)}，由${spaced(by!)}做`),
  rule(`renamed step (${STR}) to (${STR})`, (was, now) => `${named(was!)}改名為${named(now!)}`),
  rule(`step (${STR}) is done by ${AGENTS} \\(was ${AGENTS}\\)`, (name, now, was) => `${named(name!)}改由${spaced(now!)}做 (原本是${spaced(was!).trimEnd()})`),
  rule(`step (${STR}) does something else`, (name) => `${named(name!)}要做的事改了`),
  rule(`step (${STR}) has the results (none|${STRS.slice(1, -1)}) \\(was (none|${STRS.slice(1, -1)})\\)`, (name, now, was) => `${named(name!)}的結果：${list(now!)} (原本：${list(was!)})`),
  rule(`step (${STR}) needs ([0-9]+) to agree(?: \\(was ([0-9]+)\\))?`, (name, now, was) => `${named(name!)}要 ${now} 人同意${was === undefined ? "" : ` (原本 ${was} 人)`}`),
  rule(`step (${STR}) waits for all steps before it`, (name) => `${named(name!)}等前面全部做完`),
  rule(`step (${STR}) starts after any step before it`, (name) => `${named(name!)}不等前面全部做完`),
  rule(`step (${STR}) starts a new chat each time`, (name) => `${named(name!)}每次重開對話`),
  rule(`step (${STR}) goes on in the same chat`, (name) => `${named(name!)}接著同一段對話做`),
  rule(`step (${STR}) can change the flow`, (name) => `${named(name!)}可以改流程`),
  rule(`step (${STR}) can no longer change the flow`, (name) => `${named(name!)}不能再改流程`),
  rule(`(connected|disconnected) ${STEP} → ${STEP}(?: (?:on (${STR})|when you (agree|send it back)))?`, (verb, from, to, on, you) => {
    const when = on !== undefined ? ` (${named(on)}時)` : you === undefined ? "" : ` (你${you === "agree" ? "同意" : "退回"}時)`;
    return `${verb === "connected" ? "加上" : "拿掉"}連線${named(from!)}→${named(to!)}${when}`;
  }),
  rule(`starts at ${STEP}`, (name) => `第一步改為${named(name!)}`),
  TIMES,
];

const LOOSENS: readonly Rule[] = [
  rule("adds a flow", () => "會新增一個流程"),
  rule("comes from a look back at your chats", () => "看過你最近的對話後提出的"),
  rule(`adds the agent ${AGENT}`, (a) => `會多一個 Agent：${a}`),
  rule(TIMES[0].source.slice(1, -1), (now, was) => `每步會從最多 ${was} 次變成 ${now} 次`),
  rule(`lets ${AGENT} change the flow`, (a) => `${a} 之後也能改這個流程`),
  rule(`changes a step of ${AGENT}, which it does not direct`, (a) => `會改到 ${a} 的步驟，但它不能指揮 ${a}`),
  rule(`changes your step ${STRS}`, (names) => `會改到由你做的步驟${list(names!)}`),
  rule(`can go on without your step ${STRS}`, (names) => `不經過你做的${list(names!)}也能繼續`),
];

/** Agent 名稱前後的空格 (中文與英文之間)；「你」不加 */
function spaced(s: string): string {
  return s === "you" ? "你" : ` ${who(s)} `;
}

function first(rules: readonly Rule[], s: string): string {
  for (const [re, make] of rules) {
    const m = re.exec(s);
    if (m) return make(...(m.slice(1) as string[]));
  }
  return s;
}

/** 改了什麼的一項 */
export const changeText = (s: string): string => first(CHANGES, s);
/** 放寬了什麼的一項 */
export const loosenText = (s: string): string => first(LOOSENS, s);

/** `a; b; c` 的各項；引號內的分隔不算 */
export const items = (s: string): string[] => (s.match(new RegExp(`(?:${STR}|(?!; )[^"])+`, "gsu")) ?? []).map((x) => x.replace(/^ /, ""));

/** 通知裡改了什麼：`a; b; and N more` */
export const changeList = (s: string): string =>
  items(s)
    .map((x) => changeText(x).replace(/^and ([0-9]+) more$/, "還有 $1 項"))
    .join("；");

/** 核准摘要裡改了什麼：每項一行，`> ` 開頭的是步驟的文字 (Agent 寫的，照原文) */
export const changeLines = (s: string): string =>
  s
    .split("\n")
    .map((l) => (l.startsWith("> ") ? l : l.endsWith(":") && changeText(l.slice(0, -1)) !== l.slice(0, -1) ? `${changeText(l.slice(0, -1))}：` : changeText(l)))
    .join("\n");
