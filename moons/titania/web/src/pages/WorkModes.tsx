// 設定 → 工作模式 (三種模式的說明與 Agent × 模式的表) 與 設定 → 任務佇列 的頂部 (開著的 Agent)。
// 表上的勾選直接儲存該 Agent (其他欄位維持原值)；放寬時先確認 (docs/web/screens.md#設定)。

import { useState } from "react";
import { api } from "../api/client";
import type { AgentDetail } from "../api/types";
import { AgentAvatar } from "../components/AgentAvatar";
import { Icon, type IconName } from "../components/Icon";
import { useOverview } from "../components/OverviewContext";
import { Btn, Confirm, InfoTip, LoadFailed, MessageBar, Tip, Txt } from "../components/ui";
import { baseBody, coordinateSummary, loosening, LOOSEN_FACTS, MODE_LABEL, modeFields, modeState, type ModeState } from "../lib/modes";
import { errorText } from "../lib/coreText";
import { query } from "../lib/format";
import { href } from "../lib/router";
import { clean } from "../lib/text";
import { useAction } from "../lib/useApi";
import { useAgentModes } from "../lib/useAgentModes";

/** 三種模式的說明卡 */
const MODE_CARDS: readonly { icon: IconName; title: string; text: string }[] = [
  { icon: "chat", title: MODE_LABEL.chat, text: "你直接對 Agent 下指令，看輸出、回答權限詢問。每個 Agent 都開著。" },
  { icon: "org", title: MODE_LABEL.coordinate, text: "主對話把工作拆成 Thread (自己或其他 Agent)，Thread 結束時叫醒主對話。" },
  { icon: "list", title: MODE_LABEL.tasks, text: "GitLab 觸發 (@bot、label、指定 reviewer) 的任務排隊，由開著的 Agent 接手執行。" },
];

/** 一個 Agent 改一個模式後的存檔 body 與放寬的項目 */
export function toggleMode(d: AgentDetail, mode: "coordinate" | "tasks", on: boolean): { body: Record<string, unknown>; loosen: string[] } {
  const before = modeState(d);
  const after: ModeState = { ...before, [mode]: on };
  return { body: { ...baseBody(d), ...modeFields(before, after) }, loosen: loosening(before, after) };
}

export function WorkModes() {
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
      <MessageBar error={act.error ?? error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="wm-cards">
        {MODE_CARDS.map((c) => (
          <section key={c.title} className="mode-card" aria-label={c.title}>
            <header className="mode-h">
              <span className="mode-ic">
                <Icon name={c.icon} />
              </span>
              <h3>{c.title}</h3>
            </header>
            <p className="mode-d">{c.text}</p>
          </section>
        ))}
      </div>
      <section className="fcard" aria-label="Agent 的工作模式">
        <h3>
          Agent 的工作模式 <InfoTip id="wm-help" text="對話一律開著。勾選後直接儲存；開啟指揮、任務佇列或放寬範圍時先確認，稽核記為放寬 (loosening)。層數、其他 Agent、同時執行數在 Agent 頁的「模式」修改。" label="工作模式的說明" />
        </h3>
        <div className="tablewrap">
          <table className="grid wm-table t-cards">
            <thead>
              <tr>
                <th>Agent</th>
                <th>{MODE_LABEL.chat}</th>
                <th>{MODE_LABEL.coordinate} (其他 Agent／層數)</th>
                <th>{MODE_LABEL.tasks} (同時執行)</th>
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
                        <AgentAvatar name={a.name} icon={a.icon ?? null} />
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
                          {s.tasks && <span>{s.parallel}</span>}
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
  const { agents, details, failed, error, reload } = useAgentModes();
  const on = (agents ?? []).filter((a) => a.configured && details?.get(a.name) && modeState(details.get(a.name)!).tasks);
  const ready = agents !== null && details !== null;
  return (
    <section className="fcard wm-queue" aria-label="開著任務佇列的 Agent">
      <h3>
        開著任務佇列的 Agent <InfoTip id="wm-queue-help" text="這一頁只影響「從 GitLab 建任務」與「誰能接任務」；連線、範圍、push、留言在「設定 → GitLab」。Agent 的開關在「設定 → 工作模式」或 Agent 頁的「模式」。" label="任務佇列的說明" />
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
        {ready && on.length === 0 && failed.size === 0 && <span className="dim">沒有 Agent 開著任務佇列：不輪詢 GitLab To-Do (GitLab tool 照常可用)</span>}
        {ready &&
          on.map((a) => (
            <a key={a.name} className="mode-chip on" href={href({ page: "agent", name: a.name, section: "modes" })}>
              <AgentAvatar name={a.name} icon={a.icon ?? null} />
              <Txt value={a.name} />
            </a>
          ))}
        {ready && on.length > 0 && <span className="dim">開著時輪詢 GitLab To-Do</span>}
        <span className="sp" />
        <a href={href({ page: "settings", section: "modes" })}>
          工作模式 <Icon name="next" size={12} />
        </a>
      </div>
    </section>
  );
}
