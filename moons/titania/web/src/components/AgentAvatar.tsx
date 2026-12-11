// Agent 的頭像：名稱的第一個字與固定的顏色 (lib/agentColor)。只是裝飾：旁邊一定有名稱的文字

import { agentInitial, agentTone } from "../lib/agentColor";
import { clean } from "../lib/text";

export function AgentAvatar({ name, size = "md" }: { name: string; size?: "sm" | "md" }) {
  return (
    <span className={`av av-${agentTone(name)} av-${size}`} aria-hidden="true">
      {agentInitial(clean(name))}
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
