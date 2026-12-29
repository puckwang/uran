// Agent 的文字中的檔案路徑 (docs/web/chats.md「檔案」)：找出容器內的絕對路徑與看得出是檔案的相對路徑。純函式。
// 只決定要不要顯示成可以點的；能不能打開由 core 依實際的檔案判斷。

export interface FileRef {
  /** 容器內的絕對路徑，或相對於 Agent 的資料夾、repo */
  path: string;
  /** `:12`、`:12-20`、`#L12-L20` 的範圍 */
  from: number | null;
  to: number | null;
}

export type PathPart = string | { text: string; ref: FileRef };

/** 看得到的位置，同 core 的 `chat_files.rs`；`/secrets` 不在內 */
const ROOT = "/(?:workspace|handoff|uploads|tmp)/";
const EXT =
  "md|mdx|txt|log|csv|tsv|json|jsonc|json5|jsonl|yml|yaml|toml|ini|cfg|conf|xml|html?|css|scss|less|js|cjs|mjs|jsx|ts|cts|mts|tsx|vue|svelte|py|rb|rs|go|java|kt|swift|c|cc|cpp|h|hpp|cs|csproj|sln|razor|cshtml|php|lua|sh|bash|zsh|ps1|sql|proto|graphql|tf|gradle|patch|diff|lock|svg|png|jpe?g|webp|gif|pdf|docx|xlsx|pptx|zip";
const NAMES = "Makefile|Dockerfile|Containerfile|Jenkinsfile|LICENSE";
const LINES = "(?::(\\d{1,7})(?:-(\\d{1,7})|:\\d{1,7})?|#L(\\d{1,7})(?:-L?(\\d{1,7}))?)?";
/** 路徑的字：沒有空白、引號與只會出現在指令、網址、程式裡的符號 */
const NOT = "\\s:#?*\"'`<>|\\\\(){};,=&$";
const CH = `[^${NOT}]`;
/** 檔名 (最後一段) */
const BASE = `[^${NOT}/]`;
/** 一般文字中另外停在中文標點 */
const CH_TEXT = `[^${NOT}、。，；：！？（）「」『』【】《》]`;

/** 整段就是一個路徑 (行內程式碼、連結的網址)；資料夾只認絕對路徑 */
const WHOLE = new RegExp(`^(${ROOT}${CH}+|(?!/|~|-|@)(?:${CH}+/)?(?:${BASE}+\\.(?:${EXT})|${NAMES}))${LINES}$`, "i");
/** 沒有資料夾也沒有行號時，看起來像程式或產品的名稱：`console.log`、`res.json`、`Node.js` */
const NOT_FILE = /^(?:[^/]+\.(?:js|log)|(?:r|res|resp|response|req|request|body|data)\.json)$/i;
/** 一般文字中只認絕對路徑：前面不接英數與網址的字 */
const INLINE = new RegExp(`(?<![\\w./~:-])(${ROOT}${CH_TEXT}+)${LINES}`, "g");
/** 後面直接接中文時，停在副檔名 */
const ENDS = new RegExp(`^.*?\\.(?:${EXT})(?![\\w./-])`, "i");
const TRAIL = /[.!…、。，；：！？）」』】》\]]+$/u;

const MAX = 1024;

function ref(path: string, m: (string | undefined)[]): FileRef | null {
  if (new TextEncoder().encode(path).length > MAX || /[\p{Cc}\p{Cf}]/u.test(path)) return null;
  const from = Number(m[0] ?? m[2] ?? 0);
  const to = Number(m[1] ?? m[3] ?? 0);
  return { path, from: from > 0 ? from : null, to: from > 0 && to > from ? to : null };
}

/** 整段是一個檔案路徑時的位置；不是時為 null */
export function wholePath(text: string): FileRef | null {
  if (text.length > MAX + 20) return null;
  const m = WHOLE.exec(text);
  if (m === null || NOT_FILE.test(text)) return null;
  return ref(m[1]!, m.slice(2));
}

/** markdown 連結的網址 (已編碼)：`docs/%E5%A0%B1.md#L3` */
export function linkedPath(href: string | null): FileRef | null {
  if (href === null) return null;
  try {
    return wholePath(decodeURI(href));
  } catch {
    return null;
  }
}

/** 文字切成一般文字與路徑；依序接起來等於原文 */
export function splitPaths(text: string): PathPart[] {
  const out: PathPart[] = [];
  let last = 0;
  for (const m of text.matchAll(INLINE)) {
    const full = m[1]!;
    const lined = m[0].length > full.length;
    const path = lined ? full : (ENDS.exec(full)?.[0] ?? full).replace(TRAIL, "");
    const r = ref(path, lined ? m.slice(2) : []);
    // 只剩開頭 (`/tmp/`) 的不算
    if (r === null || path.split("/").filter(Boolean).length < 2) continue;
    const shown = lined ? m[0] : path;
    if (m.index > last) out.push(text.slice(last, m.index));
    out.push({ text: shown, ref: r });
    last = m.index + shown.length;
  }
  if (last < text.length || out.length === 0) out.push(text.slice(last));
  return out;
}

/** 行號：`:12`、`:12-20` */
export const lines = (f: FileRef): string => (f.from === null ? "" : f.to === null ? `:${f.from}` : `:${f.from}-${f.to}`);
const segments = (path: string): string[] => path.split("/").filter((s) => s !== "" && s !== ".");
/** 可能是同一個檔案：一個是另一個的結尾 (相對與絕對的寫法) */
const same = (a: string[], b: string[]): boolean => {
  const n = Math.min(a.length, b.length);
  return a.slice(-n).join("/") === b.slice(-n).join("/");
};

/** 縮寫：檔名與行號；`others` (同一則訊息的路徑) 有同名的另一個檔案時，前面多幾層資料夾到分得出來為止 */
export function shortName(file: FileRef, others: readonly FileRef[]): string {
  const own = segments(file.path);
  const twins = others.map((o) => segments(o.path)).filter((o) => o.at(-1) === own.at(-1) && !same(o, own));
  let n = 1;
  while (n < own.length && twins.some((o) => o.slice(-n).join("/") === own.slice(-n).join("/"))) n++;
  return own.slice(-n).join("/") + lines(file);
}

/** 不在 uran 內檢視、直接用本機的 App 開的 */
export const isBinary = (path: string): boolean => /\.(png|jpe?g|webp|gif|pdf|docx|xlsx|pptx|zip)$/i.test(path);

/** 使用者打的文字中，macOS 的檔案路徑：原文與檔名 */
export function macPath(text: string): { text: string; name: string } | null {
  const m = /(?<![\w./~-])(?:file:\/\/(?:localhost)?)?\/Users\/[^\s/"'`<>]+\/(?:\\ |[^\s"'`<>\\、。，；：！？「」])+/.exec(text);
  if (m === null) return null;
  const last = m[0].replace(/\/+$/, "").split("/").pop()!.replace(/\\ /g, " ").replace(/:\d+(?:[-:]\d+)?$/, "");
  let name = last;
  try {
    name = decodeURIComponent(last);
  } catch {
    // 本來就含有 `%`
  }
  return { text: m[0], name };
}

export const fileName = (path: string): string => path.replace(/\/+$/, "").split("/").pop() ?? path;
export const isMarkdown = (path: string): boolean => /\.(md|mdx)$/i.test(path);
