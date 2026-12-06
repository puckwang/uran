// CLAUDE.md 與 settings.json 的層級 (固定的說明文字；Environment、Agent 的名稱由呼叫端帶入，顯示前經 clean)

/** 編輯的位置：全域 (設定 → Claude)、Environment、Agent */
export type ClaudeScope = "global" | "environment" | "agent";
export type ClaudeFileKind = "memory" | "settings";

export interface Layer {
  id: string;
  name: string;
  /** 路徑或補充說明 */
  detail: string;
}

export interface Layers {
  /** 合併的規則 (一句話) */
  rule: string;
  layers: Layer[];
  /** 目前編輯的層 (layers 的 id) */
  current: string;
}

const MEMORY_RULE = "全部載入，後面的補充前面的";
const SETTINGS_RULE = "值：上面的優先；權限：任何一層 deny > ask > allow";

/** 層級與目前的位置；env、agent 為名稱 (沒有時以 <名稱>、<agent> 代替) */
export function claudeLayers(file: ClaudeFileKind, scope: ClaudeScope, names: { env?: string; agent?: string } = {}): Layers {
  const env = names.env || "<名稱>";
  const agent = names.agent || "<agent>";
  if (file === "memory") {
    return {
      rule: MEMORY_RULE,
      layers: [
        { id: "managed", name: "Managed", detail: "uran 規則，唯讀" },
        { id: "global", name: "全域", detail: "~/.uran/claude/CLAUDE.md，所有 Environment 共用" },
        { id: "environment", name: "Environment", detail: `~/.uran/environments/${env}/CLAUDE.md = 容器內 ~/.claude/CLAUDE.md` },
        { id: "agent", name: "Agent", detail: `/workspace/${agent}/CLAUDE.md，agent 也可修改` },
        { id: "repo", name: "repo 內的", detail: "只當作慣例參考" },
      ],
      current: scope,
    };
  }
  return {
    rule: SETTINGS_RULE,
    layers: [
      { id: "managed", name: "Managed", detail: "uran 的 managed-settings，唯讀" },
      { id: "agent", name: "Agent 的 Tool 權限", detail: "--settings，只有 permissions" },
      { id: "user", name: "全域 + Environment 合併", detail: "容器內 ~/.claude/settings.json；Environment 覆蓋全域，permissions 清單合併" },
    ],
    current: scope === "agent" ? "agent" : "user",
  };
}

/** 收合時的一行摘要 */
export function layerSummary(l: Layers, scope: ClaudeScope): string {
  const i = l.layers.findIndex((x) => x.id === l.current);
  const where = scope === "global" ? "全域" : scope === "environment" ? "Environment" : "Agent";
  const layer = l.layers[i];
  const part = layer && layer.id === "user" ? ` · ${where === "全域" ? "全域" : "Environment "}的部分` : "";
  return `第 ${i + 1} 層 (共 ${l.layers.length} 層)：${layer?.name ?? ""}${part}`;
}
