// Agent 的模型與 permission mode 的前端檢查與選項；core 存檔時以設定的規則再檢查一次

/** 模型欄位的建議值 */
export const MODEL_HINTS = ["opus", "sonnet", "haiku", "fable"] as const;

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

/** 一段對話指定的模型與思考深度；null 為 Agent 的設定 */
export interface TurnChoice {
  model: string | null;
  effort: string | null;
}

/** 對話的選單：Agent 的設定 (標出是什麼)、固定的選項；目前的值不在其中時 (完整的 model ID) 也列出 */
export function turnOptions(options: readonly string[], now: string | null, agent: string | null): { value: string | null; label: string }[] {
  const rest = now === null || options.includes(now) ? options : [now, ...options];
  return [{ value: null, label: agent === null ? "Agent 的設定" : `Agent 的設定 (${agent})` }, ...rest.map((o) => ({ value: o, label: o }))];
}

/** 輸入框下方的按鈕：實際使用的模型 (還沒有時為接下來要用的)，有指定思考深度時接在後面 */
export function turnLabel(chat: TurnChoice, agent: TurnChoice, used: string | null): string {
  const effort = chat.effort ?? agent.effort;
  return [used ?? chat.model ?? agent.model ?? "預設模型", ...(effort === null ? [] : [effort])].join(" · ");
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
  "Agent 做事前要不要先問你，下一個 session 生效。\n任務要問你的操作會在對話中詢問；不受信任的任務一律拒絕。\nplan 只能提出計畫，不能改檔。bypassPermissions 不能用。";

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

/** 勾選清單切換一項，保持 `options` 的順序 */
export function toggle(options: readonly string[], picked: readonly string[], name: string, on: boolean): string[] {
  return options.filter((n) => (n === name ? on : picked.includes(n)));
}
