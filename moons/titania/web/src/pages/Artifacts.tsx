// Artifacts 頁 (#/artifacts，docs/web/artifacts.md)：所有對話的 Agent 做給你看的；等你選的在前。

import { useState } from "react";
import { AgentName } from "../components/AgentAvatar";
import { HostPick } from "../components/HostBar";
import { Icon } from "../components/Icon";
import { Dropdown, Empty, LoadBar, MessageBar, SearchBox, When } from "../components/ui";
import { KIND_LABEL } from "../lib/artifact";
import { hostKey, HostTag, hostOf, ItemScope, useHost, useHref } from "../lib/hosts";
import { useArtifacts, useOpenArtifact } from "../lib/openArtifact";
import { clean } from "../lib/text";

export function Artifacts() {
  const { data, error, initial, refreshing, reload } = useArtifacts();
  const open = useOpenArtifact();
  const href = useHref();
  const scope = useHost();
  const [q, setQ] = useState("");
  const [agent, setAgent] = useState("");
  const all = data?.artifacts ?? [];
  const agents = [...new Set(all.map((a) => a.agent))].sort();
  const pick = agents.includes(agent) ? agent : "";
  const want = q.trim().toLowerCase();
  const rows = all
    .filter((a) => (pick === "" || a.agent === pick) && [a.title, a.name, a.chat_title].some((t) => clean(t).toLowerCase().includes(want)))
    .sort((a, b) => Number(b.waiting) - Number(a.waiting) || b.updated_ms - a.updated_ms);
  return (
    <div className="page">
      <div className="title">
        <h1>Artifacts</h1>
        <HostPick at="title" />
      </div>
      <MessageBar error={error} />
      {all.length > 0 && (
        <div className="ch-all-f">
          <SearchBox value={q} onChange={setQ} placeholder="名稱、檔名或對話" />
          {(agents.length > 1 || pick !== "") && <Dropdown label="Agent" value={pick} options={[{ value: "", label: "全部" }, ...agents.map((a) => ({ value: a, label: clean(a) }))]} onChange={setAgent} />}
        </div>
      )}
      <LoadBar on={refreshing && !initial} />
      <div className="tablewrap">
        <table className="grid af-t">
          <thead>
            <tr>
              <th>名稱</th>
              <th>Agent</th>
              <th>對話</th>
              <th>更新</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={4} loading={initial} error={data === null ? error : null} onRetry={reload}>{all.length > 0 ? "沒有符合的項目" : "Agent 做給你看的頁面、圖片與圖表會列在這裡"}</Empty>}
            {rows.map((a) => (
              <ItemScope key={hostKey(a.host, a.id)} of={a}>
                <tr>
                  <td className="af-name">
                    <button type="button" className="linkbtn" onClick={() => open?.({ host: hostOf(scope, a), chat: null, id: a.id, version: null })}>
                      <Icon name={a.kind === "image" ? "palette" : "doc"} size={14} />
                      {clean(a.title)}
                    </button>
                    {a.waiting && <span className="tag warn">等你選</span>}
                    <span className="dim">
                      {KIND_LABEL[a.kind]}
                      {a.versions[0]!.version > 1 && `，第 ${a.versions[0]!.version} 版`}
                    </span>
                    <HostTag host={a.host} />
                  </td>
                  <td>
                    <AgentName name={a.agent} />
                  </td>
                  <td>
                    <a href={href({ page: "chats", id: a.chat })}>{clean(a.chat_title)}</a>
                  </td>
                  <td className="af-when">
                    <When ts={a.updated_ms} />
                  </td>
                </tr>
              </ItemScope>
            ))}
          </tbody>
        </table>
      </div>
      {data?.truncated && <p className="dim">更早的沒有列出，從做出它的對話打開</p>}
    </div>
  );
}
