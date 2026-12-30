import { useHostApi } from "../lib/hosts";
import { useEffect, useRef, useState } from "react";

import type { RestartView } from "../api/types";
import { errorText } from "../lib/coreText";
import { asksFirst, restartBar, restarted, restartEffects } from "../lib/restart";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { Icon } from "./Icon";
import { Orbit } from "./Orbit";
import { POLL } from "./OverviewContext";
import { Btn, Dialog, MessageBar } from "./ui";

/** 有設定還沒套用時的橫幅：套用 (要重啟時先確認)、等待中的取消、進行中與失敗的原因 (系統頁、設定頁)；`saves` 改變時立即重讀 (儲存了設定) */
export function RestartBanner({ saves = 0 }: { saves?: number }) {
  const api = useHostApi();
  const { data, reload } = useApi<RestartView>("/api/system/restart/status", POLL);
  const act = useAction();
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (saves > 0) reload();
  }, [saves, reload]);
  const before = useRef<RestartView | null>(null);
  const { setNotice } = act;
  useEffect(() => {
    if (!data) return;
    if (restarted(before.current, data)) {
      setNotice(`${before.current?.restart ? "已重啟。" : ""}設定已生效；開著 session 的環境在 session 結束後套用`);
    }
    // 重啟開始或已不需要：不再問
    if (data.phase === "running" || !data.needed) setOpen(false);
    before.current = data;
  }, [data, setNotice]);
  const send = async (action: "wait" | "now" | "cancel") => {
    setOpen(false);
    await act.run(() => api("/api/system/restart", { method: "POST", body: { action } }));
    reload();
  };
  const bar = restartBar(data);
  const title = data?.restart ? "套用並重啟" : "套用設定";
  const reason = (e: string) => clean(errorText(e) ?? e);
  return (
    <>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {bar && (
        <div className="sys-outdated" role="region" aria-label={title}>
          {bar.kind === "running" ? <Orbit /> : <Icon name="alert" />}
          <div className="sys-outdated-b">
            <p className="sys-outdated-h">{bar.kind === "failed" ? "上次套用沒有完成" : bar.text}</p>
            {(bar.kind === "needed" || bar.kind === "failed") && bar.error !== null && (
              <p className="restart-why">
                {bar.kind === "needed" && "上次套用失敗："}
                {reason(bar.error)}。詳細在系統頁的 daemon log
              </p>
            )}
          </div>
          {bar.kind === "needed" && (
            <Btn success busy={act.busy} onClick={() => (data && asksFirst(data) ? setOpen(true) : void send("now"))}>
              {data?.restart ? "套用並重啟" : "套用"}
            </Btn>
          )}
          {bar.kind === "waiting" && (
            <>
              <Btn busy={act.busy} onClick={() => setOpen(true)}>
                立即重啟
              </Btn>
              <Btn busy={act.busy} onClick={() => void send("cancel")}>
                取消重啟
              </Btn>
            </>
          )}
        </div>
      )}
      <Dialog open={open && data !== null && data.phase !== "running"} title={title} onClose={() => setOpen(false)}>
        <div className="dialog-b">
          <ul className="restart-effects">{data && restartEffects(data).map((t) => <li key={t}>{t}</li>)}</ul>
        </div>
        <div className="dialog-f">
          {data?.phase === "idle" && !data.restart && (
            <Btn primary onClick={() => void send("now")}>
              套用
            </Btn>
          )}
          {data?.phase === "idle" && data.restart && (
            <Btn primary onClick={() => void send("wait")}>
              {data.turns > 0 ? "等回合結束後重啟" : "重啟"}
            </Btn>
          )}
          {data !== null && data.restart && (data.turns > 0 || data.phase === "waiting") && (
            <Btn className="danger" onClick={() => void send("now")}>
              {data.turns > 0 ? `立即重啟，中斷 ${data.turns} 個回合` : "立即重啟"}
            </Btn>
          )}
          <button type="button" className="btn" onClick={() => setOpen(false)} autoFocus>
            取消
          </button>
        </div>
      </Dialog>
    </>
  );
}
