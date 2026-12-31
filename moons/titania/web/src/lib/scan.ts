// 設定 → 內容掃描：規則的表單、檢查 (同 proto 的 tool_scan.rs；以 core 為準)、位置與通知的文字

import type { ScanAction, ScanRule, ScanTool } from "../api/types";

export const ACTION_LABEL: Record<ScanAction, string> = { block: "擋下", ask: "詢問", notify: "執行並通知" };
/** 檢查讀到的內容時，內容已經讀了：動作的意思不同 */
export const RESULT_ACTION_LABEL: Record<ScanAction, string> = { block: "擋下", ask: "需核准", notify: "通知" };
export const actionLabels = (results: boolean) => (results ? RESULT_ACTION_LABEL : ACTION_LABEL);
/** 內建規則 (`uran:<組>`) */
export const GROUP_LABEL: Record<string, string> = { overrides: "推翻指示", identity: "假冒身分", conceal: "要求隱瞞", exfil: "外送秘密", commands: "指揮 Agent", verdict: "指定結論", hidden: "隱藏字元" };
export const TOOL_LABEL: Record<ScanTool, string> = { commands: "指令", scripts: "指令用到的檔案", web: "開網頁與搜尋", mcp: "MCP Server", posts: "寫到 GitLab 與 GitHub", files: "寫入檔案" };
export const SCAN_TOOLS = Object.keys(TOOL_LABEL) as ScanTool[];

export const NAME_MAX = 40;
export const PATTERN_MAX = 500;
export const LITERAL_MIN = 4;
export const EXCEPT_MAX = 20;
/** 「試一段文字」的 bytes */
export const TRY_MAX = 4096;

export interface ScanForm {
  name: string;
  pattern: string;
  regex: boolean;
  action: ScanAction;
  /** 空的：所有 Agent */
  agents: string[];
  /** 一行一個 */
  except: string;
  /** null：跟著上方的開關 */
  tools: ScanTool[] | null;
  /** 檢查讀到的內容 */
  results: boolean;
  paused: boolean;
}

export const EMPTY_SCAN: ScanForm = { name: "", pattern: "", regex: false, action: "block", agents: [], except: "", tools: null, results: false, paused: false };

export const formOf = (r: ScanRule): ScanForm => ({ ...r, agents: [...r.agents], except: r.except.join("\n"), tools: r.tools === null ? null : [...r.tools] });

export const exceptions = (text: string): string[] => [...new Set(text.split("\n").map((x) => x.trim()).filter((x) => x !== ""))];

export const ruleOf = (f: ScanForm): ScanRule => ({ ...f, name: f.name.trim(), pattern: f.pattern.trim(), except: exceptions(f.except), tools: f.results ? null : f.tools });

const chars = (s: string) => [...s].length;

/** 有問題的欄位 */
export function checkScan(f: ScanForm, old: string | null, rules: readonly ScanRule[]): Partial<Record<"name" | "pattern" | "except" | "tools", string>> {
  const out: Partial<Record<"name" | "pattern" | "except" | "tools", string>> = {};
  const r = ruleOf(f);
  if (r.name === "") out.name = "請輸入名稱";
  else if (r.name !== old && rules.some((x) => x.name === r.name)) out.name = `已有「${r.name}」，請換一個名稱`;
  else if (r.pattern !== "" && !f.regex && r.name.toLowerCase().includes(r.pattern.toLowerCase())) out.name = "Agent 看得到名稱，不要把要找的內容寫在這裡";
  if (r.pattern === "") out.pattern = f.regex ? "請輸入 Regex" : "請輸入要找的文字";
  else if (!f.regex && chars(r.pattern) < LITERAL_MIN) out.pattern = `至少 ${LITERAL_MIN} 個字元，太短會命中一般文字`;
  else if (chars(r.pattern) > PATTERN_MAX) out.pattern = `最多 ${PATTERN_MAX} 個字元`;
  if (r.except.length > EXCEPT_MAX) out.except = `最多 ${EXCEPT_MAX} 個`;
  else if (r.except.some((x) => chars(x) > PATTERN_MAX)) out.except = `每個最多 ${PATTERN_MAX} 個字元`;
  if (r.tools !== null && r.tools.length === 0) out.tools = "至少選一項";
  return out;
}

/** 選到降低防護的值時的後果 */
export const actionRisk = (a: ScanAction, results: boolean): string | null => (a === "notify" && !results ? "內容會照常送出，之後才通知你" : null);

/** 以字元的位置把文字分成命中與沒命中的段 */
export function marks(text: string, hits: readonly (readonly [number, number])[]): { text: string; hit: boolean }[] {
  const all = [...text];
  const out: { text: string; hit: boolean }[] = [];
  let at = 0;
  for (const [from, to] of hits) {
    if (from > at) out.push({ text: all.slice(at, from).join(""), hit: false });
    out.push({ text: all.slice(Math.max(from, at), to).join(""), hit: true });
    at = Math.max(at, to);
  }
  if (at < all.length) out.push({ text: all.slice(at).join(""), hit: false });
  return out.filter((x) => x.text !== "");
}

/** 位置的結尾 */
export const PLACE_END = "(?:columns [0-9]+-[0-9]+|lines [0-9]+-[0-9]+|and [0-9]+ more)";
const PLACE = /^rule ("(?:[^"\\]|\\.)*"): (.+?), (?:line ([0-9]+), columns ([0-9]+)-([0-9]+)|lines ([0-9]+)-([0-9]+))(?:; |$)/s;
const NOTICE = new RegExp(`^(rule .*?${PLACE_END}): (.*)$`, "s");

const ruleLabel = (name: string) => (name.startsWith("uran:") ? (GROUP_LABEL[name.slice(5)] ?? name) : name);

/** 規則與位置 (core 的 `Report::places`)；格式不認得時為 null */
export function scanPlaces(text: string): { rule: string; at: string }[] | null {
  const out: { rule: string; at: string }[] = [];
  let rest = text;
  while (rest !== "") {
    const more = /^and ([0-9]+) more$/.exec(rest);
    if (more && out.length > 0) return [...out, { rule: "其他", at: `還有 ${more[1]} 條規則` }];
    const m = PLACE.exec(rest);
    if (!m) return null;
    const where = m[2] === "Bash command" ? "指令" : m[2]!;
    const line = m[3] === undefined ? `第 ${m[6]}–${m[7]} 行` : `第 ${m[3]} 行，第 ${m[4] === m[5] ? m[4] : `${m[4]}–${m[5]}`} 字`;
    out.push({ rule: ruleLabel(m[1]!.slice(1, -1).replace(/\\(["\\'])/g, "$1")), at: `${where} ${line}` });
    rest = rest.slice(m[0].length);
  }
  return out.length === 0 ? null : out;
}

/** 掃描自己要詢問的原因 (`scan-tools.py`) */
const ASKED: [RegExp, string][] = [
  [/^the command sends the author recorded in git/, "指令會讀 git 記錄的作者並連到網路，uran 不知道內容"],
  [/^the command uses more than/, "指令用到的檔案太多，沒有全部檢查"],
  [/^the input is too long/, "內容太長，沒有檢查"],
];

/** 權限詢問上的原因 */
export function scanWhy(text: string): string {
  const held = /^(?:uran: )?needs the user's approval because (.*)$/s.exec(text);
  if (held) return `${heldText(held[1]!)}，之後對外的動作要你核准`;
  const at = scanPlaces(text);
  if (at) return `命中掃描規則：${placesText(at)}`;
  return `內容掃描：${ASKED.find(([re]) => re.test(text))?.[1] ?? text}`;
}

const placesText = (at: { rule: string; at: string }[]) => at.map((p) => (p.rule === "其他" ? p.at : `「${p.rule}」${p.at}`)).join("；");

/** 對話為什麼被標記「對外的動作要核准」(core 的 `scan_holds`) */
export function heldText(why: string): string {
  const main = /^in its main chat, (.*)$/s.exec(why);
  if (main) return `的主對話${heldText(main[1]!)}`;
  const read = /^it read content with (\S+)$/.exec(why);
  if (read) return `讀過 ${read[1]} 的內容`;
  const at = scanPlaces(/^it read text that looks like instructions \((.*)\)$/s.exec(why)?.[1] ?? "");
  if (at) return `讀到疑似指示 (${placesText(at)})`;
  return why === "uran could not read whether this chat is held" ? "讀不到這段對話的標記" : why;
}

/** 讀到的內容命中時的通知 */
export function resultNotice(agent: string, removed: boolean, tool: string, label: string, rest: string): string | null {
  const m = NOTICE.exec(rest);
  const at = m && scanPlaces(m[1]!);
  if (!m || !at) return null;
  // 命中處以規則的名稱代替
  const excerpt = m[2]!.replace(/\[(uran:[a-z]+)\]/g, (_, r: string) => `[${ruleLabel(r)}]`);
  // 載入說明檔時 Claude Code 不收 hook 的說明，Agent 沒有收到提醒
  if (tool === "InstructionsLoaded") return `${agent} 載入的說明檔有疑似指示，Agent 沒有收到提醒：${placesText(at)}。${excerpt}`;
  const from = tool === "message" ? "其他 Agent 的訊息" : `${tool.startsWith("mcp__") ? tool : label} 的結果`;
  return `${agent} 在${/^[A-Za-z]/.test(from) ? " " : ""}${from}讀到疑似指示，${removed ? "已移除" : "已提醒它不要照做"}：${placesText(at)}。${excerpt}`;
}

/** 通知：`rest` 是位置與遮住命中處的片段 */
export function scanNotice(agent: string, verb: string, tool: string, label: string, rest: string): string | null {
  // 位置以 `columns N-M` 或 `and N more` 結尾，之後才是片段
  const m = NOTICE.exec(rest);
  const at = m && scanPlaces(m[1]!);
  if (!m || !at) return null;
  const list = placesText(at);
  return `${agent} 用 ${tool.startsWith("mcp__") ? tool : label} 時命中掃描規則，${verb === "blocked" ? "已擋下" : "已執行"}：${list}。${m[2]}`;
}
