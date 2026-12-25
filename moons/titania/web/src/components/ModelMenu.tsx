// 輸入框下方的模型與思考深度：按鈕顯示目前的，選單改這段對話之後的回合 (docs/web/chats.md)。

import { useApi } from "../lib/useApi";
import { query } from "../lib/format";
import type { AgentDetail } from "../api/types";
import { MODEL_HINTS, turnLabel, turnOptions, type TurnChoice } from "../lib/agentModel";
import { EFFORTS } from "../lib/modes";
import { clean } from "../lib/text";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { InfoTip } from "./ui";

const HELP = "只改這段對話，下一個回合起生效；Agent 正在做的這個回合不變。\n對話很長時換模型，下一個回合要重讀整段對話，用量較高。";

/** used：最近一個回合實際使用的模型；value：這段對話指定的 (null 為 Agent 的設定)；onPick 只帶改的那一項 */
export function ModelMenu({ id, agent, used, value, disabled, onPick }: { id: string; agent: string; used?: string | null; value: TurnChoice; disabled?: boolean; onPick: (change: Partial<TurnChoice>) => void }) {
  const d = useApi<AgentDetail>(agent === "" ? null : `/api/agents/detail${query({ name: agent })}`);
  const own = d.data?.name === agent ? d.data : null;
  // 讀到 Agent 的設定前不先顯示「預設模型」(之後會跳成別的)
  if (own === null && !used && value.model === null) return null;
  const text = clean(turnLabel(value, { model: own?.model ?? null, effort: own?.effort ?? null }, used ?? null));
  const groups = [
    { key: "model", name: "模型", now: value.model, options: turnOptions(MODEL_HINTS, value.model, own?.model ?? null) },
    { key: "effort", name: "思考深度", now: value.effort, options: turnOptions(EFFORTS, value.effort, own?.effort ?? null) },
  ] as const;
  return (
    <Menu
      label={`模型與思考深度：${text}`}
      title="模型與思考深度"
      buttonClass="cmp-model"
      disabled={disabled}
      button={
        <>
          <span>{text}</span>
          <Icon name="down" size={12} />
        </>
      }
    >
      {({ close }) => (
        <div className="cmp-model-g">
          {groups.map((g) => (
            <div key={g.key} role="group" aria-labelledby={`${id}-${g.key}`}>
              <div className="menu-label">
                <span id={`${id}-${g.key}`}>{g.name}</span>
                {g.key === "model" && <InfoTip id={`${id}-help`} text={HELP} label="模型與思考深度的說明" />}
              </div>
              {g.options.map((o) => (
                <button
                  key={o.value ?? ""}
                  type="button"
                  role="menuitemradio"
                  aria-checked={o.value === g.now}
                  className="menu-item"
                  onClick={() => {
                    close();
                    if (o.value !== g.now) onPick({ [g.key]: o.value });
                  }}
                >
                  <span className="cmp-model-o">{clean(o.label)}</span>
                  {o.value === g.now && <Icon name="check" size={14} />}
                </button>
              ))}
            </div>
          ))}
        </div>
      )}
    </Menu>
  );
}
