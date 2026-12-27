// 對話標題列的稍後喚醒 (Agent 設的，docs/web/schedules.md)：只顯示下一次的時間，點開看內容、立即喚醒或取消。

import { useHostApi } from "../lib/hosts";
import type { ScheduleView } from "../api/types";
import { shortTime } from "../lib/format";
import { wakesOf } from "../lib/schedules";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { POLL } from "./OverviewContext";
import { MessageBar, Txt } from "./ui";

const when = (w: ScheduleView) => (w.next_ms !== null && w.next_ms > Date.now() ? `${shortTime(w.next_ms)} 喚醒` : "等著喚醒");

export function ChatWakes({ chat }: { chat: string }) {
  const api = useHostApi();
  const { data, reload } = useApi<ScheduleView[]>("/api/schedules", { ...POLL, keep: true });
  const act = useAction();
  const wakes = wakesOf(data ?? [], chat);
  const send = (id: number, action: "run" | "remove") => void act.run(() => api("/api/schedules/act", { method: "POST", body: { id, action } })).then(reload);
  const text = wakes.length === 0 ? "" : `${when(wakes[0]!)}${wakes.length > 1 ? ` +${wakes.length - 1}` : ""}`;
  return (
    <>
      <MessageBar error={act.error} onClose={() => act.setError(null)} />
      {wakes.length > 0 && (
        <Menu
          label={`${text}：Agent 設定的喚醒`}
          title="Agent 設定的喚醒"
          buttonClass="ch-wakes"
          disabled={act.busy}
          button={
            <>
              <Icon name="clock" size={14} />
              {text}
            </>
          }
        >
          {({ close }) =>
            wakes.map((w) => (
              <div key={w.id} role="group" aria-label={clean(w.title)} className="ch-wakes-i">
                <div className="menu-label" title={clean(w.text)}>
                  {when(w)}
                  <span className="ch-wakes-t">
                    <Txt value={w.title} />
                  </span>
                </div>
                {(["run", "remove"] as const).map((a) => (
                  <button
                    key={a}
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    aria-label={`${a === "run" ? "立即喚醒" : "取消喚醒"}：${clean(w.title)}`}
                    onClick={() => {
                      close();
                      send(w.id, a);
                    }}
                  >
                    <Icon name={a === "run" ? "play" : "x"} />
                    {a === "run" ? "立即喚醒" : "取消喚醒"}
                  </button>
                ))}
              </div>
            ))
          }
        </Menu>
      )}
    </>
  );
}
