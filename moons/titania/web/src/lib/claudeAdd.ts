// 設定 → Claude 的「新增」：來源的格式檢查 (core 會再完整檢查一次)、種類的選項與 marketplace 的狀態

import type { ClaudeAddKind, ClaudeAddPreview, ClaudeItem } from "../api/types";

/** 種類的選項 (空字串 = 依內容判斷) */
export const KIND_OPTIONS: readonly { value: ClaudeAddKind | ""; label: string }[] = [
  { value: "", label: "依內容判斷 (Skill、Plugin)" },
  { value: "skill", label: "Skill (或放了多個 Skill 的資料夾)" },
  { value: "plugin", label: "Plugin" },
  { value: "rule", label: "Rule" },
  { value: "command", label: "Command" },
  { value: "agent", label: "Subagent" },
  { value: "output-style", label: "Output style" },
  { value: "hook", label: "Hook" },
];

const SHA = /^[0-9a-f]{40}$/;
const CHARS = /^[A-Za-z0-9._\-/@:]+$/;
const NAME = /^[A-Za-z0-9_][A-Za-z0-9._-]{0,63}$/;
/** 網址可用的字元 (可見的 ASCII，不含空白、引號、`\`、`<>`、反引號)；host 與路徑由 core 檢查 */
const URL_CHARS = /^[!#-&(-;=?-[\]-_a-~]+$/;

/**
 * 來源的錯誤 (沒有錯誤時為 null)；core 會再完整檢查一次：
 * - GitHub、GitLab 的網址 (`https://github.com/<owner>/<repo>/tree/<分支>/<路徑>`；分支與 tag 由 core 解析成 commit SHA，預覽時顯示)
 * - `github:<owner>/<repo>@<SHA>[/<路徑>]`、`github:<owner>/<repo>:<分支或 tag>[/<路徑>]` (gitlab: 相同)
 * - `<plugin>@<marketplace>` (已登錄的 marketplace)
 */
export function sourceError(source: string): string | null {
  const s = source.trim();
  if (s === "") return "請輸入來源";
  if (s.startsWith("https://")) {
    const u = s.slice(8);
    return u.length >= 1 && u.length <= 2040 && URL_CHARS.test(u) ? null : "網址有不允許的字元";
  }
  const pm = /^([^@:/]+)@([^@:/]+)$/.exec(s);
  if (pm && NAME.test(pm[1]!) && NAME.test(pm[2]!)) return null;
  const m = /^(github|gitlab):(.*)$/.exec(s);
  if (!m) return "來源要是 https:// 網址、github:、gitlab: 或 <plugin>@<marketplace>";
  const rest = m[2]!;
  if (rest.length > 1200 || !CHARS.test(rest) || rest.startsWith("-")) return "只能有英數與 . _ - / @ :";
  const sep = /[@:]/.exec(rest);
  if (!sep || sep.index <= 0 || rest.slice(sep.index + 1).search(/[@:]/) >= 0) {
    return m[1] === "github" ? "格式：github:<owner>/<repo>@<commit SHA> 或 :<分支>[/<路徑>]" : "格式：gitlab:<專案>@<commit SHA> 或 :<分支>[/<路徑>]";
  }
  const repo = rest.slice(0, sep.index);
  if (m[1] === "github" ? repo.split("/").length !== 2 : !/^\d+$/.test(repo) && repo.split("/").length < 2) {
    return m[1] === "github" ? "repo 要寫成 <owner>/<repo>" : "專案要寫成數字 ID 或 group/project";
  }
  const after = rest.slice(sep.index + 1);
  if (sep[0] === "@" && !SHA.test(after.split("/")[0] ?? "")) return "@ 後要是完整的 40 字元小寫 SHA；分支或 tag 請用 :<分支>";
  if (after.split("/").some((p, i) => (i > 0 || sep[0] === ":") && (p === "." || p === ".."))) return "路徑不能有 . 或 ..";
  return null;
}

/** 登錄 marketplace 的來源：repo 的網址、`github:`、`gitlab:` (不能是 `<plugin>@<marketplace>`) */
export function marketSourceError(source: string): string | null {
  const s = source.trim();
  if (s !== "" && !s.startsWith("https://") && !/^(github|gitlab):/.test(s)) return "要是 repo 的 https:// 網址、github: 或 gitlab:";
  return sourceError(s);
}

/** 名稱 (選填) 的錯誤：英數與 . _ -，不以 . 或 - 開頭，最多 64 */
export function nameError(name: string): string | null {
  if (name === "") return null;
  return NAME.test(name) ? null : "名稱只能有英數與 . _ -，不以 . 或 - 開頭，最多 64 字元";
}

/** 確認時要輸入的字 (會執行程式或有無法顯示的二進位檔時為來源的 repo)；不需要輸入時為 null */
export function confirmWord(p: Pick<ClaudeAddPreview, "runs_code" | "binaries" | "confirm">): string | null {
  return p.runs_code.length > 0 || p.binaries > 0 ? (p.confirm ?? "yes") : null;
}

/** 項目的簡稱：一個時為 `<種類>/<名稱>`，多個時加上總數 */
export function itemsLabel(items: ClaudeAddPreview["items"]): string {
  const first = items[0]?.item ?? "";
  return items.length > 1 ? `${first} 等 ${items.length} 個項目` : first;
}

/** 會新增與取代的項目數 */
export function itemsAction(items: ClaudeAddPreview["items"]): string {
  const replacing = items.filter((i) => i.replacing).length;
  if (items.length === 1) return replacing ? "取代同名的項目" : "新增";
  return [items.length > replacing ? `新增 ${items.length - replacing} 個` : null, replacing ? `取代同名的 ${replacing} 個` : null].filter(Boolean).join("、");
}

/** core 的英文提醒與原因 → 中文 (不認得的保留原文) */
const PHRASES: readonly [string, string][] = [
  [
    "the commit SHA fixes the content, not who wrote it (GitHub also serves commits that exist only in forks); add it only if you trust this SHA",
    "commit SHA 只固定內容，不保證是誰寫的 (GitHub 也提供只在 fork 裡的 commit)；信任這個 SHA 才加入。",
  ],
  ["hooks run commands inside the agent container; settings.json must reference them", "hook 會在 agent 容器內執行指令；要在 settings.json 引用才會執行。"],
  [
    "a skill is in a folder whose name has other characters than letters, digits, . _ -; its source is not recorded, so it cannot be updated, only added again",
    "有 Skill 的上層資料夾名稱含英數與 . _ - 以外的字元：不記錄來源，之後不能「更新」，要重新加入。",
  ],
  [
    "some files are stored in Git LFS; only small pointer files are added, not their contents (commit the files without LFS, or add a local folder after `git lfs pull`)",
    "有些檔案存在 Git LFS：只會加入小小的 pointer 檔，沒有內容。請改為不用 LFS 提交，或先 `git lfs pull` 再以 CLI 加入本機資料夾。",
  ],
  [
    "MCP servers in plugins are not loaded; add them on the environment page of the WebUI or with `uran env mcp add`",
    "plugin 內的 MCP Server 不會載入，請到「環境」頁新增。",
  ],
  ["a hook script", "hook 腳本"],
  ["plugin hooks (hooks/hooks.json)", "plugin 的 hook (hooks/hooks.json)"],
  ["MCP servers (.mcp.json)", "MCP server (.mcp.json)"],
  ["LSP servers (.lsp.json)", "LSP server (.lsp.json)"],
  ["plugin hooks (hooks/)", "plugin 的 hook (hooks/)"],
  ["background monitors (monitors/monitors.json)", "背景執行的 monitor (monitors/monitors.json)"],
  ["commands added to PATH (bin/)", "加入 PATH 的指令 (bin/)"],
  ["subagentStatusLine in settings.json", "settings.json 的 subagentStatusLine (狀態列的指令)"],
  ["settings.subagentStatusLine in plugin.json", "plugin.json 的 settings.subagentStatusLine (狀態列的指令)"],
  ["experimental.monitors in plugin.json", "plugin.json 的 experimental.monitors (背景執行的 monitor)"],
  ["monitors in plugin.json", "plugin.json 的 monitors (背景執行的 monitor)"],
  ["binaries in plugin.json", "plugin.json 的 binaries (下載的執行檔)"],
  ["hooks in plugin.json", "plugin.json 的 hooks"],
  ["mcpServers in plugin.json", "plugin.json 的 mcpServers"],
  ["lspServers in plugin.json", "plugin.json 的 lspServers"],
];

/** 把已知的英文句子換成中文 (frontmatter 的原因帶檔名，另外處理) */
export function zh(text: string): string {
  let out = text;
  for (const [en, tw] of PHRASES) out = out.split(en).join(tw);
  out = out.replace(/^and (\d+) more$/, "另外 $1 項");
  out = out.replace(/^(\d+) files that run code are not listed below; read them in the source$/, "$1 個會執行程式的檔案沒有列在下方，請到來源查看");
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

/** 「換 commit」的預設值：原本的來源、種類與名稱 (只換 commit SHA 就取代同一個項目)；
 * 只用於以固定 commit 加入的項目 (以分支、tag 或 marketplace 加入的改用「更新」，由 core 重新解析)；沒有來源 (本機路徑加入的) 時為 null */
export interface UpdateDraft {
  item: string;
  source: string;
  kind: ClaudeAddKind;
  name: string;
}

export function updateDraft(it: ClaudeItem): UpdateDraft | null {
  const [tree, name, ...more] = it.key.split("/");
  const kind = tree === undefined ? undefined : TREE_KIND[tree];
  if (!it.source || it.track || shaRange(it.source) === null || sourceError(it.source) !== null || !kind || !name || more.length > 0) return null;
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

/** marketplace 的 plugin 的狀態 → 顯示文字 */
export const MARKET_STATUS: Record<string, string> = {
  not_installed: "未加入",
  installed: "已加入",
  update: "有新版本",
  unsupported: "不支援",
};
