// Agent、任務、環境的純函式：名稱檢查、執行時間、順序、MR 參照、清單模式的文字

import type { Check } from "./validate";
import { clean } from "./text";

/** Agent 與環境的名稱 (proto 的 Name：`[a-z][a-z0-9-]{0,31}`) */
export function checkName(s: string): Check {
  return /^[a-z][a-z0-9-]{0,31}$/.test(s) ? null : NAME_RULE;
}

/** 名稱的上限 (字元) 與規則 (說明 icon) */
export const NAME_MAX = 32;
export const NAME_RULE = "1 到 32 個字元：小寫英文字母開頭，只能用 a-z、0-9、-";

/** 輸入中的名稱：空白時不提示 (送出時才檢查必填) */
export function liveName(s: string): Check {
  return s === "" ? null : checkName(s);
}

/** 1..=max 的整數 (只收半形數字) */
export function checkRange(s: string, min: number, max: number): Check {
  return /^[0-9]{1,5}$/.test(s) && Number(s) >= min && Number(s) <= max ? null : `${min} 到 ${max}`;
}

const KIND_TEXT: Record<string, string> = { mr: "MR", issue: "Issue", task: "任務" };

export const kindText = (k: string) => (Object.hasOwn(KIND_TEXT, k) ? KIND_TEXT[k]! : clean(k));

/** 執行的秒數 (還沒結束時算到現在) */
export function runSeconds(startedMs: number, endedMs: number | null, now: number = Date.now()): number {
  return Math.max(0, Math.floor(((endedMs ?? now) - startedMs) / 1000));
}

/** 失敗的結果 (`failed: …`) */
export const isFailedResult = (r: string | null | undefined) => typeof r === "string" && r.startsWith("failed");

/** 把第 i 項往前 (-1) 或往後 (+1) 移；超出範圍時不變 */
export function moveItem<T>(list: readonly T[], i: number, delta: -1 | 1): T[] {
  const j = i + delta;
  const out = [...list];
  if (i < 0 || i >= out.length || j < 0 || j >= out.length) return out;
  [out[i], out[j]] = [out[j]!, out[i]!];
  return out;
}

/** 由任務的 GitLab 網址或標題取出 MR 的專案與 iid (取不到的為空字串) */
export function mrRef(title: string, url: string | null | undefined): { project: string; iid: string } {
  const m = typeof url === "string" ? /^https:\/\/[^/]+\/(.+?)\/-\/merge_requests\/(\d+)(?:[/?#]|$)/.exec(url) : null;
  if (m) return { project: m[1]!, iid: m[2]! };
  const t = /(?:^|\s)!(\d+)\b/.exec(title);
  return { project: "", iid: t ? t[1]! : "" };
}

/** GitLab 專案路徑的一段：同 GitLab 的規則 (英數、`_`、`.`、`-`，不以 `-` 開頭，不為 `.`、`..`) */
const SEGMENT = /^(?!\.{1,2}$)[A-Za-z0-9_.][A-Za-z0-9_.-]{0,254}$/;

/**
 * 貼上的 MR 或 Issue 網址 → 類型、專案、iid。
 * 只接受 `gitlab.url` 之下的網址 (位元組完全相等的前綴，不做大小寫或編碼的正規化)；
 * 未設定 `gitlab.url`、其他主機、帳密、編碼過的路徑或不認得的格式一律回錯誤訊息 (fail closed)。
 */
export function gitlabRef(url: string, base: string | null): { kind: "mr" | "issue"; project: string; iid: string } | string {
  const root = (base ?? "").replace(/\/+$/, "");
  if (!/^https:\/\/[^/?#@\s]+$/.test(root)) return "尚未設定 GitLab 網址";
  const text = url.trim();
  if (!text.startsWith(`${root}/`)) return `只接受 ${root} 的網址`;
  const m = /^(.+?)\/-\/(merge_requests|issues)\/([1-9][0-9]{0,9})(?:[/?#].*)?$/.exec(text.slice(root.length + 1));
  if (!m) return "不是 MR 或 Issue 的網址";
  const project = m[1]!;
  if (project.length > 255 || !project.split("/").every((x) => SEGMENT.test(x))) return "不是 MR 或 Issue 的網址";
  return { kind: m[2] === "issues" ? "issue" : "mr", project, iid: m[3]! };
}

/** 看起來像網址 (要解析的輸入) */
export const looksLikeUrl = (s: string) => /^\s*[a-z][a-z0-9+.-]*:\/\//i.test(s);

/** 是不是 MR 的任務 (標題以 MR 開頭或網址是 MR) */
export const isMrTask = (title: string, url?: string | null) => /^MR\b/.test(title) || (typeof url === "string" && url.includes("/-/merge_requests/"));

export const LIST_MODES = [
  { value: "inherit", label: "繼承全域" },
  { value: "append", label: "全域加上自己的" },
  { value: "ignore", label: "只用自己的" },
] as const;

export const modeText = (m: string) => LIST_MODES.find((x) => x.value === m)?.label ?? clean(m);

/** settings.json 需為 JSON 物件 */
export function checkSettingsJson(text: string): string | null {
  if (text.trim() === "") return null;
  try {
    const v: unknown = JSON.parse(text);
    return typeof v === "object" && v !== null && !Array.isArray(v) ? null : "需為 JSON 物件";
  } catch {
    return "不是有效的 JSON";
  }
}

const AGENT = "([a-z][a-z0-9-]{0,31})";
/** core 的等待原因 (core 的 waiting_reason) → 中文；整句比對，不認得的照原樣 */
const WAITING: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^held \(checking the item on GitLab; it starts after the check\)$/, () => "保留中 (正在向 GitLab 確認，之後開始)"],
  [/^held \(waiting for the user's approval\)$/, () => "保留中 (等待使用者回應)"],
  [/^held \(waiting for the user's answer: uran task questions\)$/, () => "保留中 (等待使用者回答)"],
  [new RegExp(`^(untrusted; )?assigned to ${AGENT}: start it, or tell ${AGENT} to take it in a chat$`), (m) => `${m[1] ? "不受信任；" : ""}已指派給 ${m[2]}：開始，或在對話中請它接手`],
  [/^(untrusted; )?not assigned: assign it to an agent, or tell an agent to take it in a chat$/, (m) => `${m[1] ? "不受信任；" : ""}未指派：指派給 Agent，或在對話中請 Agent 接手`],
  [/^the GitLab connector \(oberon\) is not connected$/, () => "GitLab connector (oberon) 未連線"],
  [new RegExp(`^Environment ${AGENT} is locked by a decoy file; check the audit log, then uran decoy ack ${AGENT}$`), (m) => `環境 ${m[1]} 被誘餌檔鎖住`],
  [/^cannot read the decoy locks$/, () => "讀不到誘餌檔的鎖"],
];

export function waitingReason(reason: string): string {
  for (const [re, text] of WAITING) {
    const m = re.exec(reason);
    if (m) return text(m);
  }
  return reason;
}
