// 設定的內建規則：分類、模式的文字與放寬的確認內容；純函式 (可單元測試)

import { PERMISSION_MODES, type PermissionMode, type PermissionView } from "../api/types";
import type { Fact } from "../components/ui";
import { matchText } from "./paging";

export const MODE_LABEL: Record<PermissionMode, string> = { deny: "拒絕", ask: "詢問", notify: "執行並通知", silent: "執行，不通知" };

/** 分類的名稱與放寬後的風險 (分類由 core 決定，見 docs/configuration.md「權限模式」) */
const KINDS: Record<string, { label: string; risk: string }> = {
  action: { label: "要核准的動作", risk: "Agent 不等你核准就執行" },
  high: { label: "高風險", risk: "可能讀到或改掉憑證、remote、registry，或改到你在主機上會執行的檔案" },
  upload: { label: "上傳 (curl、wget)", risk: "Agent 可以把檔案或資料送到白名單內的網域" },
  source: { label: "臨時換套件來源", risk: "安裝套件時不經過 uran 的套件代理" },
  shell: { label: "由 stdin 執行 shell", risk: "其他規則看不到從 stdin 執行的內容" },
  stdin: { label: "由 stdin 執行程式", risk: "其他規則看不到從 stdin 執行的內容" },
  redefine: { label: "讓指令代表別的", risk: "之後的指令可能不是字面上的意思" },
  claude_files: { label: "專案的 Claude 設定", risk: "Agent 可以改自己之後會讀的指示" },
  background: { label: "背景執行", risk: "指令在回合結束後仍繼續執行" },
  path: { label: "以完整路徑執行", risk: "以完整路徑執行系統的指令" },
  other: { label: "其他", risk: "Agent 可以執行這類操作" },
};
/** 不認得的分類 (較新的 core) 當成其他 */
const kindOf = (kind: string) => (Object.hasOwn(KINDS, kind) ? KINDS[kind]! : KINDS.other!);
export const kindLabel = (kind: string): string => kindOf(kind).label;

/** 動作的說明；規則以原文顯示 */
const ACTION_LABEL: Record<string, string> = {
  package: "允許新套件",
  component: "安裝環境元件",
  forward: "轉送 port 到主機",
  transfer: "把任務交給其他 Agent",
  schedule: "建立定期排程",
};
export const actionLabel = (p: PermissionView): string | null => (p.kind === "action" && Object.hasOwn(ACTION_LABEL, p.name) ? ACTION_LABEL[p.name]! : null);

export type KindFilter = "all" | string;
export type StateFilter = "all" | "changed" | PermissionMode;
export interface PermFilters {
  q: string;
  kind: KindFilter;
  state: StateFilter;
}

export function byPermission(p: PermissionView, f: PermFilters): boolean {
  return (
    matchText(`${p.name} ${actionLabel(p) ?? ""} ${kindLabel(p.kind)}`, f.q) &&
    (f.kind === "all" || p.kind === f.kind) &&
    (f.state === "all" || (f.state === "changed" ? p.mode !== p.default : p.mode === f.state))
  );
}

/** 清單中出現的分類，依固定順序 */
export function kindOptions(list: readonly PermissionView[]): { value: string; label: string }[] {
  const order = Object.keys(KINDS);
  const seen = [...new Set(list.map((p) => p.kind))].sort((a, b) => (order.indexOf(a) + 1 || 99) - (order.indexOf(b) + 1 || 99));
  return [{ value: "all", label: "全部" }, ...seen.map((k) => ({ value: k, label: kindLabel(k) }))];
}

/** 可以「拒絕」的動作 (同 core 的 `DENIABLE`) */
const DENIABLE: readonly string[] = ["forward"];

/** 其他動作沒有「拒絕」(core 只接受 ask、notify、silent) */
export const modesFor = (list: readonly PermissionView[]): readonly PermissionMode[] => (list.some((p) => p.kind === "action" && !DENIABLE.includes(p.name)) ? PERMISSION_MODES.filter((m) => m !== "deny") : PERMISSION_MODES);

const rank = (m: PermissionMode) => PERMISSION_MODES.indexOf(m);

/** 改成 `mode` (`null` 為恢復預設) 後會變寬的項目 */
export function loosened(list: readonly PermissionView[], mode: PermissionMode | null): PermissionView[] {
  return list.filter((p) => rank(mode ?? p.default) > rank(p.mode));
}

const SHOWN = 5;

/** 放寬前要確認的內容；沒有放寬時為 null */
export function loosenFacts(list: readonly PermissionView[], mode: PermissionMode | null): Fact[] | null {
  const wide = loosened(list, mode);
  if (wide.length === 0) return null;
  const names = wide.slice(0, SHOWN).map((p) => `${actionLabel(p) ?? p.name}：${MODE_LABEL[p.mode]} → ${MODE_LABEL[mode ?? p.default]}`);
  if (wide.length > SHOWN) names.push(`還有 ${wide.length - SHOWN} 項`);
  return [
    ["放寬", names.join("；")],
    ["風險", [...new Set(wide.map((p) => kindOf(p.kind).risk))].join("；")],
    ["稽核", "記為放寬 (loosening)"],
  ];
}

/** 存檔後的訊息：動作立即生效，規則要重建 agent 容器 */
export function savedText(list: readonly PermissionView[]): string {
  const rules = list.some((p) => p.kind !== "action");
  return `已儲存 ${list.length} 項${rules ? "；規則在重建 agent 容器後生效 (系統 → 套用)" : ""}`;
}
