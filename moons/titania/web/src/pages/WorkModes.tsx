// 設定 → 工作模式 (三種模式的說明與 Agent × 模式的表) 與 設定 → 任務佇列 的頂部 (開著的 Agent)。
// 表上的勾選直接儲存該 Agent (其他欄位維持原值)；放寬時先確認 (docs/web/screens.md#設定)。

import { useHostApi, useHref } from "../lib/hosts";
import { useState } from "react";

import type { AgentDetail } from "../api/types";
import { AgentAvatar } from "../components/AgentAvatar";
import { Icon } from "../components/Icon";
import { useOverview } from "../components/OverviewContext";
import { Btn, Confirm, InfoTip, LoadFailed, MessageBar, Tip, Txt } from "../components/ui";
import { baseBody, coordinateSummary, loosening, LOOSEN_FACTS, MODE_HELP, MODE_LABEL, modeFields, modeState, type ModeState } from "../lib/modes";
import { errorText } from "../lib/coreText";
import { query } from "../lib/format";

import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";
import { useAgentModes } from "../lib/useAgentModes";

/** 三種模式的說明收在標題的一個 ⓘ：窄螢幕表格改為卡片時沒有欄名 */
const MODES_HELP = `${MODE_LABEL.chat}：${MODE_HELP.chat}\n${MODE_LABEL.coordinate}：${MODE_HELP.coordinate}\n${MODE_LABEL.tasks}：${MODE_HELP.tasks}\n勾選後直接儲存，其他設定在 Agent 頁的「模式」。`;

/** 一個 Agent 改一個模式後的存檔 body 與放寬的項目 */
export function toggleMode(d: AgentDetail, mode: "coordinate" | "tasks", on: boolean): { body: Record<string, unknown>; loosen: string[] } {
  const before = modeState(d);
  const after: ModeState = { ...before, [mode]: on };
  return { body: { ...baseBody(d), ...modeFields(before, after) }, loosen: loosening(before, after) };
}

export function WorkModes() {
  const api = useHostApi();
  const href = useHref();
  const { agents, details, failed, error, reload } = useAgentModes();
  const overview = useOverview();
  const act = useAction();
  const [ask, setAsk] = useState<{ name: string; items: string[]; body: Record<string, unknown> } | null>(null);
  const rows = (agents ?? []).filter((a) => a.configured);
  const send = (name: string, body: Record<string, unknown>) =>
    void act.run(() => api("/api/agents/save", { method: "POST", body }), `已儲存 ${name} 的工作模式`).then((ok) => {
      if (ok) {
        reload();
        overview.reload();
      }
    });
  // 存檔前重讀這個 Agent 的詳細資料：agents.save 會寫入 body 的每個欄位，開頁之後別處 (CLI、tune_self、Agent 頁) 改過的值
  // 若用開頁時的資料送出會被蓋回去
  const change = (d: AgentDetail, mode: "coordinate" | "tasks", on: boolean) => {
    // 儲存中不停用 (停用會失去焦點)，只忽略
    if (act.busy) return;
    let saved = false;
    void act
      .run(async () => {
        const fresh = await api<AgentDetail>(`/api/agents/detail${query({ name: d.name })}`);
        const { body, loosen } = toggleMode(fresh, mode, on);
        if (loosen.length > 0) {
          setAsk({ name: d.name, items: loosen, body });
          return;
        }
        await api("/api/agents/save", { method: "POST", body });
        saved = true;
      })
      .then((ok) => {
        if (ok && saved) {
          act.setNotice(`已儲存 ${d.name} 的工作模式`);
          reload();
          overview.reload();
        }
      });
  };
  return (
    <div className="form wm">
      <MessageBar error={act.error ?? (agents && error)} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <section className="fcard" aria-label="Agent 的工作模式">
        <h3>
          Agent 的工作模式 <InfoTip id="wm-help" text={MODES_HELP} label="工作模式的說明" />
        </h3>
        <div className="tablewrap">
          <table className="grid wm-table t-cards">
            <thead>
              <tr>
                <th>Agent</th>
                <th>{MODE_LABEL.chat}</th>
                <th>{MODE_LABEL.coordinate}</th>
                <th>{MODE_LABEL.tasks}</th>
                <th className="wm-link-h">
                  <span className="sr-only">Agent 頁</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {agents === null && (
                <tr>
                  <td colSpan={5}>{error ? <LoadFailed error={error} onRetry={reload} /> : <span className="skel skel-line" aria-hidden="true" />}</td>
                </tr>
              )}
              {agents !== null && rows.length === 0 && (
                <tr>
                  <td colSpan={5} className="dim">
                    沒有 Agent
                  </td>
                </tr>
              )}
              {rows.map((a) => {
                const d = details?.get(a.name);
                const s = d ? modeState(d) : null;
                const why = failed.get(a.name);
                // 不知道時不畫勾選框 (會看成關著)：讀取中為骨架，讀取失敗為「—」與原因
                const unknown = why === undefined ? <span className="skel skel-line" aria-hidden="true" /> : <span className="dim">—</span>;
                return (
                  <tr key={a.name}>
                    <td className="wm-name">
                      <span className="wm-agent">
                        <AgentAvatar name={a.name} />
                        <Txt value={a.name} />
                        {why !== undefined && (
                          <>
                            <Tip tone="bad" text={`讀不到 ${a.name} 的工作模式：${errorText(why) ?? why}`} />
                            <Btn className="sm" aria-label={`重試讀取 ${a.name} 的工作模式`} onClick={reload}>
                              重試
                            </Btn>
                          </>
                        )}
                      </span>
                    </td>
                    <td data-label={MODE_LABEL.chat}>
                      <input type="checkbox" checked disabled aria-label={`${a.name} 的對話 (一律開著)`} />
                    </td>
                    <td data-label={MODE_LABEL.coordinate}>
                      {d && s ? (
                        <label className="wm-cell">
                          <input type="checkbox" checked={s.coordinate} aria-disabled={act.busy || undefined} aria-label={`${a.name} 的指揮`} onChange={(e) => change(d, "coordinate", e.target.checked)} />
                          {s.coordinate && <Txt value={coordinateSummary(s)} />}
                        </label>
                      ) : (
                        unknown
                      )}
                    </td>
                    <td data-label={MODE_LABEL.tasks}>
                      {d && s ? (
                        <label className="wm-cell">
                          <input type="checkbox" checked={s.tasks} aria-disabled={act.busy || undefined} aria-label={`${a.name} 的任務佇列`} onChange={(e) => change(d, "tasks", e.target.checked)} />
                          {s.tasks && <span>同時 {s.parallel} 個</span>}
                        </label>
                      ) : (
                        unknown
                      )}
                    </td>
                    <td className="wm-link">
                      <a href={href({ page: "agent", name: a.name, section: "modes" })} aria-label={`${a.name} 的 Agent 頁`}>
                        Agent 頁 <Icon name="next" size={12} />
                      </a>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      </section>
      <Confirm
        message={ask ? `放寬 ${ask.name} 的工作模式：${ask.items.join("、")}` : null}
        facts={LOOSEN_FACTS}
        title="放寬工作模式"
        confirmLabel="儲存"
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          const a = ask;
          setAsk(null);
          if (a) send(a.name, a.body);
        }}
      />
    </div>
  );
}

/** 設定 → 任務佇列的頂部：開著任務佇列的 Agent；沒有時不輪詢 GitLab To-Do */
export function QueueAgents() {
  const href = useHref();
  const { agents, details, failed, error, reload } = useAgentModes();
  const on = (agents ?? []).filter((a) => a.configured && details?.get(a.name) && modeState(details.get(a.name)!).tasks);
  const ready = agents !== null && details !== null;
  return (
    <section className="fcard wm-queue" aria-label="開著任務佇列的 Agent">
      <h3>
        開著任務佇列的 Agent <InfoTip id="wm-queue-help" text="有 Agent 開著時，uran 才會查 GitLab To-Do。在「工作模式」開關。
連線、範圍、push 與留言在「設定 → GitLab」。" label="任務佇列的說明" />
      </h3>
      <div className="wm-queue-b">
        {error && !ready && <LoadFailed error={error} onRetry={reload} />}
        {ready && failed.size > 0 && (
          <>
            <span className="c-bad">讀不到 {[...failed.keys()].map((n) => clean(n)).join("、")} 的工作模式</span> <Tip tone="bad" text={[...failed.values()].map((x) => errorText(x) ?? x)[0]!} />
            <Btn className="sm" onClick={reload}>
              重試
            </Btn>
          </>
        )}
        {!ready && !error && <span className="skel skel-line" aria-hidden="true" />}
        {ready && on.length === 0 && failed.size === 0 && <span className="dim">沒有 Agent，不會查 GitLab To-Do</span>}
        {ready &&
          on.map((a) => (
            <a key={a.name} className="mode-chip on" href={href({ page: "agent", name: a.name, section: "modes" })}>
              <AgentAvatar name={a.name} />
              <Txt value={a.name} />
            </a>
          ))}
        <span className="sp" />
        <a href={href({ page: "settings", section: "modes" })}>
          工作模式 <Icon name="next" size={12} />
        </a>
      </div>
    </section>
  );
}
