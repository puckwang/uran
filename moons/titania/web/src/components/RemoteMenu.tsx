// 對話標題列的遠端控制 (docs/web/chats.md)：開關、狀態、在 Claude 開啟、最近的遠端對話。
// 同 Agent 頁「模式」的遠端控制；設定的總開關關著時不能開。

import { api } from "../api/client";
import type { AgentDetail, AgentView, ConfigView } from "../api/types";
import { agentBody, agentForm } from "../lib/agentForm";
import { shortTime } from "../lib/format";
import { REMOTE_RISK, remoteHref, remoteStep } from "../lib/remote";
import { query } from "../lib/format";
import { href } from "../lib/router";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { Icon } from "./Icon";
import { Menu } from "./Menu";
import { POLL } from "./OverviewContext";
import { CopyButton, Dot, MessageBar, Txt } from "./ui";

/** 列出幾段最近的對話 (其餘在 Agent 頁) */
const RECENT = 3;

export function RemoteMenu({ agent }: { agent: string }) {
  const list = useApi<AgentView[]>("/api/agents", { ...POLL, keep: true });
  const allowed = useApi<ConfigView>("/api/settings/config").data?.entries.find((x) => x.key === "agent.remote_control")?.value !== false;
  const act = useAction();
  const view = list.data?.find((a) => a.name === agent);
  if (!view?.configured) return null;
  const remote = view.remote ?? null;
  const step = remote && remoteStep(agent, remote.state);
  const text = `遠端控制：${!allowed ? "設定已關閉" : step ? step.text : "關"}`;
  // 存檔會寫入每個欄位：先重讀，別處剛改過的值不會被蓋回去
  const toggle = () =>
    void act
      .run(async () => {
        const fresh = await api<AgentDetail>(`/api/agents/detail${query({ name: agent })}`);
        await api("/api/agents/save", { method: "POST", body: agentBody(fresh, { ...agentForm(fresh), remote: remote === null }) });
      }, remote ? "已關閉遠端控制" : "已開啟遠端控制")
      .then(() => list.reload());
  return (
    <>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <Menu
        label={text}
        title={text}
        buttonClass={`icon-btn ch-remote${allowed && step ? ` on c-${step.tone}` : ""}`}
        disabled={act.busy}
        button={<Icon name="phone" />}
      >
        {({ close }) => (
          <div className="ch-remote-menu">
            {allowed ? (
              <button type="button" role="menuitemcheckbox" aria-checked={remote !== null} className="menu-item" onClick={toggle}>
                <Icon name={remote ? "check" : "phone"} />
                遠端控制 {clean(agent)}
              </button>
            ) : (
              <>
                <p className="ch-remote-note">設定關閉了所有 Agent 的遠端控制</p>
                <a role="menuitem" className="menu-item" href={href({ page: "settings", section: "agent" })} onClick={() => close()}>
                  <Icon name="gear" />
                  到設定開啟
                </a>
              </>
            )}
            {allowed && !remote && <p className="ch-remote-note">用手機的 Claude app 或 claude.ai/code 操作這個 Agent</p>}
            {allowed && remote && step && (
              <>
                <p className="ch-remote-note c-warn">{REMOTE_RISK}</p>
                <p className="ch-remote-note" role="status">
                  <Dot tone={step.tone}>{step.text}</Dot>
                </p>
                {step.command && (
                  <p className="ch-remote-note">
                    在終端機執行 <code>{step.command}</code>
                    <CopyButton text={step.command} label="指令" />，{step.then}
                  </p>
                )}
                {remote.message && (
                  <p className="ch-remote-note dim">
                    <Txt value={remote.message} />
                  </p>
                )}
                {remote.state === "on" && (
                  <a role="menuitem" className="menu-item" href={remoteHref(remote.url)} target="_blank" rel="noopener noreferrer" onClick={() => close()}>
                    <Icon name="external" />在 Claude 開啟
                  </a>
                )}
                {remote.chats.some((c) => c.id) && (
                  <>
                    <div className="menu-sep" role="separator" />
                    <div className="menu-label">最近的遠端對話 (唯讀)</div>
                    {remote.chats
                      .filter((c) => c.id)
                      .slice(0, RECENT)
                      .map((c) => (
                        <a key={c.id} role="menuitem" className="menu-item" href={href({ page: "remoteChat", name: agent, id: c.id! })} title={clean(c.title) || undefined} onClick={() => close()}>
                          <Icon name="chat" />
                          <span className="ellipsis">{c.title ? <Txt value={c.title} /> : "(沒有標題)"}</span>
                          <span className="ch-remote-t dim num">{shortTime(c.last_ms)}</span>
                        </a>
                      ))}
                  </>
                )}
              </>
            )}
          </div>
        )}
      </Menu>
    </>
  );
}
