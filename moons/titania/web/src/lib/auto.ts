// Agent、Auto、Environment 的純函式：名稱檢查、規則的草稿、任務剩餘時間、順序、MR 參照、清單模式的文字

import type { RuleView, TaskKind } from "../api/types";
import { splitList } from "./settings";
import type { Check } from "./validate";
import { clean } from "./text";

/** Agent 與 Environment 的名稱 (proto 的 Name：`[a-z][a-z0-9-]{0,31}`) */
export function checkName(s: string): Check {
  return /^[a-z][a-z0-9-]{0,31}$/.test(s) ? null : "1 到 32 個字元：小寫英文字母開頭，只能用 a-z、0-9、-";
}

/** 1..=max 的整數 (只收半形數字) */
export function checkRange(s: string, min: number, max: number): Check {
  return /^[0-9]{1,5}$/.test(s) && Number(s) >= min && Number(s) <= max ? null : `${min} 到 ${max}`;
}

/** 規則的編輯中狀態：專案與群組為多行文字 */
export interface RuleDraft {
  kinds: TaskKind[];
  projects: string;
  groups: string;
}

export const ruleDraft = (r: RuleView): RuleDraft => ({
  kinds: r.kinds.filter((k): k is TaskKind => k === "mr" || k === "issue" || k === "task"),
  projects: r.projects.join("\n"),
  groups: r.groups.join("\n"),
});

/** 清單的單一項目：1..=255 bytes、不含空白 (proto 的 Words) */
function checkItems(items: string[], max: number): Check {
  if (items.length > max) return `最多 ${max} 項`;
  for (const x of items) if (new TextEncoder().encode(x).length > 255) return "每項最多 255 bytes";
  return null;
}

/** 草稿 → 送出的規則；不合格時回第幾條規則的錯誤 */
export function rulesFromDrafts(drafts: readonly RuleDraft[]): { rules: RuleView[] } | { error: string } {
  const rules: RuleView[] = [];
  for (const [i, d] of drafts.entries()) {
    const projects = splitList(d.projects);
    const groups = splitList(d.groups);
    if (d.kinds.length === 0) return { error: `規則 ${i + 1}：至少選一種任務類型` };
    const e = checkItems(projects, 100) ?? checkItems(groups, 100);
    if (e) return { error: `規則 ${i + 1}：${e}` };
    rules.push({ kinds: [...d.kinds], projects, groups });
  }
  return { rules };
}

const KIND_TEXT: Record<string, string> = { mr: "MR", issue: "Issue", task: "任務" };

export const kindText = (k: string) => (Object.hasOwn(KIND_TEXT, k) ? KIND_TEXT[k]! : clean(k));

/** 規則的一行摘要：`MR、Issue · 專案 group/app · 群組 team` (沒有專案與群組時為「所有專案」) */
export function ruleText(r: RuleView): string {
  const scope = [r.projects.length > 0 ? `專案 ${r.projects.join("、")}` : "", r.groups.length > 0 ? `群組 ${r.groups.join("、")}` : ""].filter(Boolean);
  return `${r.kinds.map(kindText).join("、")} · ${scope.length > 0 ? scope.join(" · ") : "所有專案"}`;
}

/** 執行中任務的剩餘秒數 (每個任務 task_minutes 分鐘)；已超過為 0 */
export function taskLeftSeconds(startedMs: number, taskMinutes: number, now: number = Date.now()): number {
  return Math.max(0, Math.floor((startedMs + taskMinutes * 60_000 - now) / 1000));
}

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
