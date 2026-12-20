// Agent 的模型與監督 (supervisor) 的前端檢查與選項；core 存檔時以設定的規則再檢查一次
import type { AgentView } from "../api/types";

/** 一個 supervisor 最多監督幾個 Agent (core 的 `MAX_SUPERVISES`) */
export const MAX_SUPERVISES = 16;

/** 模型欄位的建議值 */
export const MODEL_HINTS = ["opus", "sonnet", "haiku"] as const;

/** 模型選單的「其他」：選了才顯示輸入完整 model ID 的欄位 */
export const MODEL_CUSTOM = "*";

/** 模型選單：預設 (空字串)、別名、其他 */
export const MODEL_OPTIONS: readonly { value: string; label: string }[] = [{ value: "", label: "預設" }, ...MODEL_HINTS.map((m) => ({ value: m, label: m })), { value: MODEL_CUSTOM, label: "其他 (輸入 model ID)" }];

/** 近 7 天實際用到的模型 (hook 回報的 token，依回合數多到少；沒有名稱的不算) */
export function usedModels(tokens: readonly { model: string; turns: number }[]): string[] {
  return [...tokens].filter((t) => t.model.trim() !== "" && t.turns > 0).sort((a, b) => b.turns - a.turns || a.model.localeCompare(b.model)).map((t) => t.model);
}

/** 模型選單：「預設」標出實際用到的模型 (多個時列出回合最多的，其他以「等」表示) */
export function modelOptions(used: readonly string[]): readonly { value: string; label: string }[] {
  if (used.length === 0) return MODEL_OPTIONS;
  const label = `預設 (實際：${used[0]}${used.length > 1 ? " 等" : ""})`;
  return [{ value: "", label }, ...MODEL_OPTIONS.slice(1)];
}

/** 存的模型不是選單裡的別名 (例如完整的 model ID)：選單顯示「其他」 */
export function isCustomModel(model: string | null | undefined): boolean {
  const t = (model ?? "").trim();
  return t !== "" && !(MODEL_HINTS as readonly string[]).includes(t);
}

// 同 proto 的 `model_ok`：小寫英數開頭，之後為小寫英數與 `.-_[]`，1..=64
const MODEL_RE = /^[a-z0-9][a-z0-9._[\]-]{0,63}$/;

/** Agent 的 permission mode (同 proto 的 `PERMISSION_MODES`，不含 bypassPermissions)；空字串為沿用 settings.json */
export const PERMISSION_MODE_OPTIONS = [
  { value: "", label: "沿用 settings.json" },
  { value: "default", label: "default (每次詢問)" },
  { value: "acceptEdits", label: "acceptEdits (自動接受編輯)" },
  { value: "plan", label: "plan (只規劃不修改)" },
  { value: "auto", label: "auto (分類器判斷)" },
  { value: "dontAsk", label: "dontAsk (未允許的一律拒絕)" },
] as const;

export const PERMISSION_MODE_HELP =
  "session 與 Auto 的 permissions.defaultMode，下一個 session 生效。Auto 為 headless，需要詢問的操作一律拒絕；plan 時 Auto 不把任務交給這個 Agent。bypassPermissions 一律禁用。";

/** 選單的值 → API 的值 (空字串為 null) */
export function parsePermissionMode(s: string): string | null {
  return PERMISSION_MODE_OPTIONS.some((o) => o.value === s && s !== "") ? s : null;
}

/** 模型欄位：空白為 Claude Code 的預設 (`null`)；格式不對時回錯誤訊息 */
export function parseModel(s: string): { model: string | null } | { error: string } {
  const t = s.trim();
  if (t === "") return { model: null };
  return MODEL_RE.test(t) ? { model: t } : { error: "小寫英數開頭，只能有小寫英數與 . - _ [ ]，最多 64 字" };
}

/** 設定中、不是自己、沒有監督別人的 Agent：可以被 `self` 監督 */
export function superviseOptions(agents: readonly AgentView[], self: string): string[] {
  return agents.filter((a) => a.configured && a.name !== self && a.supervises.length === 0).map((a) => a.name);
}

/** 設定中、不是自己、沒有被別人監督的 Agent：可以監督 `self` */
export function supervisorOptions(agents: readonly AgentView[], self: string): string[] {
  const supervised = new Set(agents.flatMap((a) => a.supervises));
  return agents.filter((a) => a.configured && a.name !== self && !supervised.has(a.name)).map((a) => a.name);
}

/** 兩層與上限的檢查：同時監督別人又被監督、超過上限時回錯誤訊息 */
export function checkSupervision(supervises: readonly string[], supervisors: readonly string[]): string | null {
  if (supervises.length > 0 && supervisors.length > 0) return "只有兩層：不能同時監督別人又被監督，請取消其中一邊";
  if (supervises.length > MAX_SUPERVISES) return `最多監督 ${MAX_SUPERVISES} 個 Agent`;
  return null;
}

/** 新增的監督關係 (`supervisor → 被監督者`)：存檔前要確認 */
export function addedPairs(self: string, before: { supervises: readonly string[]; supervisors: readonly string[] }, after: { supervises: readonly string[]; supervisors: readonly string[] }): string[] {
  return [
    ...after.supervises.filter((n) => !before.supervises.includes(n)).map((n) => `${self} → ${n}`),
    ...after.supervisors.filter((n) => !before.supervisors.includes(n)).map((n) => `${n} → ${self}`),
  ];
}

/** 勾選清單切換一項，保持 `options` 的順序 */
export function toggle(options: readonly string[], picked: readonly string[], name: string, on: boolean): string[] {
  return options.filter((n) => (n === name ? on : picked.includes(n)));
}

/** 新增監督關係的確認說明 */
export const SUPERVISE_FACTS = [
  ["supervisor 可以", "看被監督 Agent 的任務、todo、session 與最近 1 小時的 tool 使用，並送建議給它"],
  ["supervisor 不能", "claim、轉移、完成或停止被監督 Agent 的任務"],
  ["身分", "agent 的身分未認證，其他 agent 可以冒用 supervisor 的名稱送建議"],
] as const;
