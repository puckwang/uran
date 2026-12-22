// Agent 的頭像：設定的圖示 (agents.<名稱>.icon) 或名稱的第一個字，底色固定 (lib/agentColor)。
// 只是裝飾：旁邊一定有名稱的文字。狀態 (status) 以外框顏色表示 (對話清單)，文字另外提供。

import { createContext, useContext } from "react";
import { AGENT_ICONS, type AgentIconName, agentInitial, agentTone } from "../lib/agentColor";
import { clean } from "../lib/text";
import { Icon } from "./Icon";

/** Agent 名稱 → 頭像圖示 (Shell 由 /api/agents 提供) */
export const AgentIcons = createContext<ReadonlyMap<string, string>>(new Map());

/** 外框的狀態色：done 完成 (綠)、run 執行中 (橘)、idle 閒置 (黑)、off 封存 (灰) */
/** 外框：live 為執行中 (同 run 的顏色，外框有一段弧轉圈)；wait 為等你處理 */
export type AvatarRing = "done" | "run" | "live" | "wait" | "idle" | "off" | "bad";

/**
 * progress：計畫的完成比例 (0–1)。有外框時，外框改為進度環：完成的部分為狀態色，其餘為淡色
 * (CSP 不允許 inline style，以 SVG 的屬性畫)
 */
export function AgentAvatar({ name, size = "md", icon, ring, progress = null }: { name: string; size?: "sm" | "md"; icon?: string | null; ring?: AvatarRing; progress?: number | null }) {
  const icons = useContext(AgentIcons);
  const pick = icon === undefined ? icons.get(name) : icon;
  const shown = pick && (AGENT_ICONS as readonly string[]).includes(pick) ? (pick as AgentIconName) : null;
  const prog = ring && progress !== null && Number.isFinite(progress);
  const av = (
    <span className={`av av-${agentTone(name)} av-${size}${ring && !prog ? ` av-ring av-ring-${ring}` : ""}`} aria-hidden="true">
      {shown ? <Icon name={shown} size={size === "sm" ? 12 : 16} /> : agentInitial(clean(name))}
    </span>
  );
  if (!prog) return av;
  const pct = Math.round(Math.min(1, Math.max(0, progress!)) * 100);
  return (
    <span className={`av-prog av-prog-${size} av-ring-${ring}`} aria-hidden="true">
      <svg viewBox="0 0 32 32" focusable="false">
        <circle className="av-prog-bg" cx="16" cy="16" r="14.5" pathLength="100" />
        {pct > 0 && <circle className="av-prog-fg" cx="16" cy="16" r="14.5" pathLength="100" strokeDasharray={`${pct} 100`} transform="rotate(-90 16 16)" />}
      </svg>
      {av}
    </span>
  );
}

/** 頭像 + 名稱 */
export function AgentName({ name }: { name: string }) {
  return (
    <span className="av-name">
      <AgentAvatar name={name} size="sm" />
      <span>{clean(name)}</span>
    </span>
  );
}
