// 一段遠端控制的對話 (docs/web/chats.md 的「遠端控制的對話」)：由 Agent 的 session 紀錄讀出最後的內容，唯讀。
// 要接著聊在 Claude 開啟：兩邊同時寫同一段對話會互相蓋掉。

import { useHref } from "../lib/hosts";
import { useMemo, useState } from "react";
import type { AgentView, RemoteLog } from "../api/types";
import { Icon } from "../components/Icon";
import { POLL } from "../components/OverviewContext";
import { ChatUsageDialog } from "../components/SessionUsage";
import { Cmd, CmdBar, DetailTitle, InlineError, Txt, When } from "../components/ui";
import { query } from "../lib/format";
import { usePageDetail } from "../lib/pageTitle";
import { chatToolsShown } from "../lib/prefs";
import { remoteHref } from "../lib/remote";

import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import type { ChatEvents } from "../lib/useChat";
import { Conversation } from "./Chats";

const nothing = () => {};

export function RemoteChatPage({ name, id }: { name: string; id: string }) {
  const href = useHref();
  const log = useApi<RemoteLog>(`/api/agents/remote-chat${query({ name, id })}`, { ...POLL, keep: true });
  const remote = useApi<AgentView[]>("/api/agents", POLL).data?.find((a) => a.name === name)?.remote;
  const [tools, setTools] = chatToolsShown.use();
  const [usage, setUsage] = useState(false);
  const d = log.data;
  const title = d?.title ? clean(d.title) : "遠端對話";
  usePageDetail(title);
  // 同一段內容重讀時沿用：不重畫
  const events = d?.events;
  // 只留最後幾個：放滿後數量不變，要看最後一個
  const end = events?.at(-1);
  const last = `${events?.length ?? 0}:${events?.[0]?.ts_ms}:${end?.ts_ms}:${end?.text?.length}`;
  const ev = useMemo<ChatEvents>(
    () => ({ chat: null, events: events ?? [], error: null, loading: events === undefined, synced: events !== undefined, older: false, replaced: 0, loadOlder: async () => false, release: nothing, refresh: async () => true }),
    [last, events === undefined],
  );
  return (
    <div className="page ch-remote-page">
      <DetailTitle
        parent="設定"
        parentHref={href({ page: "settings", section: "general" })}
        more={[
          { label: "管理 Agent", href: href({ page: "agents" }) },
          { label: clean(name), href: href({ page: "agent", name, section: "modes" }) },
        ]}
        title={<Txt value={title} />}
      />
      <CmdBar>
        <a className="cmd" href={remoteHref(remote?.url)} target="_blank" rel="noopener noreferrer">
          <Icon name="external" />在 Claude 開啟
        </a>
        <Cmd icon="tool" label={tools === "shown" ? "隱藏 tool 呼叫" : "顯示所有 tool 呼叫"} onClick={() => setTools(tools === "shown" ? "hidden" : "shown")} />
        <Cmd icon="chart" label="對話用量" onClick={() => setUsage(true)} />
        <Cmd icon="refresh" label="重新整理" onClick={log.reload} busy={log.refreshing} />
      </CmdBar>
      <ChatUsageDialog open={usage} agent={name} id={id} threads={false} onClose={() => setUsage(false)} />
      {d === null && log.error !== null ? (
        <InlineError error={log.error} onRetry={log.reload} />
      ) : (
        <>
          <p className="dim ch-remote-meta">
            唯讀，要接著聊請在 Claude 開啟
            {d && (
              <>
                {" · 最後更新 "}
                <When ts={d.last_ms} />
              </>
            )}
            {d?.truncated && " · 只列最後的內容，更早的在 Claude 看"}
          </p>
          <Conversation ev={ev} sent={0} agent={name} busy={false} hideTools={tools !== "shown"} onPermit={nothing} onPermitAll={nothing} onAnswer={nothing} />
        </>
      )}
    </div>
  );
}
