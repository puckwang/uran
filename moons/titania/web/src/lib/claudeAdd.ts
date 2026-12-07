// 設定 → Claude 的「新增」：來源的格式檢查 (core 會再完整檢查一次) 與種類的選項

import type { ClaudeAddKind, ClaudeAddPreview, ClaudeItem } from "../api/types";

/** 種類的選項 (空字串 = 依內容判斷) */
export const KIND_OPTIONS: readonly { value: ClaudeAddKind | ""; label: string }[] = [
  { value: "", label: "依內容判斷 (Skill、Plugin)" },
  { value: "skill", label: "Skill" },
  { value: "plugin", label: "Plugin" },
  { value: "rule", label: "Rule" },
  { value: "command", label: "Command" },
  { value: "agent", label: "Subagent" },
  { value: "output-style", label: "Output style" },
  { value: "hook", label: "Hook" },
];

const SHA = /^[0-9a-f]{40}$/;
const CHARS = /^[A-Za-z0-9._\-/@]+$/;

/**
 * 來源的錯誤 (沒有錯誤時為 null)：`github:<owner>/<repo>@<SHA>[/<路徑>]` 或 `gitlab:<專案>@<SHA>[/<路徑>]`。
 * 只接受完整的 commit SHA (分支與 tag 會移動，確認過的內容與之後取得的可能不同)
 */
export function sourceError(source: string): string | null {
  const s = source.trim();
  if (s === "") return "請輸入來源";
  const m = /^(github|gitlab):(.*)$/.exec(s);
  if (!m) return "來源要以 github: 或 gitlab: 開頭";
  const rest = m[2]!;
  if (rest.length > 1200 || !CHARS.test(rest) || rest.startsWith("-")) return "只能有英數與 . _ - / @";
  const at = rest.indexOf("@");
  if (at <= 0) return m[1] === "github" ? "格式：github:<owner>/<repo>@<commit SHA>[/<路徑>]" : "格式：gitlab:<專案 ID 或 group/project>@<commit SHA>[/<路徑>]";
  const repo = rest.slice(0, at);
  if (m[1] === "github" ? repo.split("/").length !== 2 : !/^\d+$/.test(repo) && repo.split("/").length < 2) {
    return m[1] === "github" ? "repo 要寫成 <owner>/<repo>" : "專案要寫成數字 ID 或 group/project";
  }
  const after = rest.slice(at + 1);
  const sha = after.split("/")[0] ?? "";
  if (!SHA.test(sha)) return "commit 要是完整的 40 字元小寫 SHA (分支與 tag 會移動)";
  if (after.split("/").slice(1).some((p) => p === "." || p === "..")) return "路徑不能有 . 或 ..";
  return null;
}

/** 名稱 (選填) 的錯誤：英數與 . _ -，不以 . 或 - 開頭，最多 64 */
export function nameError(name: string): string | null {
  if (name === "") return null;
  return /^[A-Za-z0-9_][A-Za-z0-9._-]{0,63}$/.test(name) ? null : "名稱只能有英數與 . _ -，不以 . 或 - 開頭，最多 64 字元";
}

/** 確認時要輸入的字 (內容會在每個 agent 容器內執行程式時為來源的 repo)；不需要輸入時為 null */
export function confirmWord(p: ClaudeAddPreview): string | null {
  return p.runs_code.length > 0 ? (p.confirm ?? "yes") : null;
}

/** core 的英文提醒與原因 → 中文 (不認得的保留原文) */
const PHRASES: readonly [string, string][] = [
  [
    "the commit SHA fixes the content, not who wrote it (GitHub also serves commits that exist only in forks); add it only if you trust this SHA",
    "commit SHA 只固定內容，不保證是誰寫的 (GitHub 也提供只在 fork 裡的 commit)；信任這個 SHA 才加入。",
  ],
  ["hooks run commands inside the agent container; settings.json must reference them", "hook 會在 agent 容器內執行指令；要在 settings.json 引用才會執行。"],
  ["a hook script", "hook 腳本"],
  ["plugin hooks (hooks/hooks.json)", "plugin 的 hook (hooks/hooks.json)"],
  ["MCP servers (.mcp.json)", "MCP server (.mcp.json)"],
  ["LSP servers (.lsp.json)", "LSP server (.lsp.json)"],
  ["hooks in plugin.json", "plugin.json 的 hooks"],
  ["mcpServers in plugin.json", "plugin.json 的 mcpServers"],
  ["lspServers in plugin.json", "plugin.json 的 lspServers"],
];

/** 把已知的英文句子換成中文 (frontmatter 的原因帶檔名，另外處理) */
export function zh(text: string): string {
  let out = text;
  for (const [en, tw] of PHRASES) out = out.split(en).join(tw);
  return out.replace(/hooks or MCP servers in the frontmatter of (\S+)/g, "$1 的 frontmatter 有 hook 或 MCP server");
}

const TRUNCATED = "\n… (truncated; read the rest in the source)";

/** 預覽的檔案內容：只翻譯 core 加在結尾的截斷標示 (內容本身不改) */
export function codeText(text: string): string {
  return text.endsWith(TRUNCATED) ? `${text.slice(0, -TRUNCATED.length)}\n… (已截斷，其餘請到來源查看)` : text;
}

/** `~/.uran/claude/` 的資料夾 → 種類 */
const TREE_KIND: Record<string, ClaudeAddKind> = {
  skills: "skill",
  rules: "rule",
  commands: "command",
  agents: "agent",
  "output-styles": "output-style",
  hooks: "hook",
  plugins: "plugin",
};

/** 「更新」的預設值：原本的來源、種類與名稱 (只換 commit SHA 就取代同一個項目)；沒有來源 (本機路徑加入的) 時為 null */
export interface UpdateDraft {
  item: string;
  source: string;
  kind: ClaudeAddKind;
  name: string;
}

export function updateDraft(it: ClaudeItem): UpdateDraft | null {
  const [tree, name, ...more] = it.key.split("/");
  const kind = tree === undefined ? undefined : TREE_KIND[tree];
  if (!it.source || sourceError(it.source) !== null || !kind || !name || more.length > 0) return null;
  return { item: it.key, source: it.source, kind, name };
}

/** 來源中 commit SHA 的位置 (更新時預先選取，直接貼上新的 SHA)；找不到時為 null */
export function shaRange(source: string): [number, number] | null {
  const m = /@([0-9a-f]{40})(?:\/|$)/.exec(source);
  return m ? [m.index + 1, m.index + 41] : null;
}

/** 清單上的來源：SHA 縮成 8 字元 (完整的在 title) */
export function shortSource(source: string): string {
  const r = shaRange(source);
  return r ? source.slice(0, r[0] + 8) + source.slice(r[1]) : source;
}

/** 預覽列出的檔案上限 (其餘只顯示數量) */
export const SHOWN_FILES = 50;

/** 列出的檔案：會執行程式的 (附內容) 一律列出，其他的補到 SHOWN_FILES 個 */
export function shownFiles<T extends { path: string; text?: string | null }>(files: readonly T[]): T[] {
  const others = SHOWN_FILES - files.filter((f) => typeof f.text === "string").length;
  let n = 0;
  return files.filter((f) => typeof f.text === "string" || n++ < others);
}
