// Agent 的頭像：設定的圖示 (agents.<名稱>.icon) 或名稱的第一個字，底色固定 (lib/agentColor)。
// 只是裝飾：旁邊一定有名稱的文字。狀態 (status) 以外框顏色表示 (對話清單)，文字另外提供。

import { createContext, useContext } from "react";
import { AGENT_ICONS, type AgentIconName, agentInitial, agentTone } from "../lib/agentColor";
import { clean } from "../lib/text";
import { Icon } from "./Icon";

/** Agent 名稱 → 頭像圖示 (Shell 由 /api/agents 提供) */
export const AgentIcons = createContext<ReadonlyMap<string, string>>(new Map());

/** 外框的狀態色：done 完成 (綠)、run 執行中 (橘)、idle 閒置 (黑)、off 封存 (灰) */
export type AvatarRing = "done" | "run" | "idle" | "off" | "bad";

export function AgentAvatar({ name, size = "md", icon, ring }: { name: string; size?: "sm" | "md"; icon?: string | null; ring?: AvatarRing }) {
  const icons = useContext(AgentIcons);
  const pick = icon === undefined ? icons.get(name) : icon;
  const shown = pick && (AGENT_ICONS as readonly string[]).includes(pick) ? (pick as AgentIconName) : null;
  return (
    <span className={`av av-${agentTone(name)} av-${size}${ring ? ` av-ring av-ring-${ring}` : ""}`} aria-hidden="true">
      {shown ? <Icon name={shown} size={size === "sm" ? 12 : 16} /> : agentInitial(clean(name))}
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
