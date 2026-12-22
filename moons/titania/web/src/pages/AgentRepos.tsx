// Agent 頁的「負責的 Repository」：這個 Agent 登記的 repo (push 只能推這些)，可刪除登記 (docs/web/screens.md「Agent 頁」)。

import { useMemo, useState } from "react";
import { api } from "../api/client";
import type { DashboardView, RepoEntry } from "../api/types";
import { POLL } from "../components/OverviewContext";
import { Confirm, Empty, InfoTip, InlineError, MessageBar, Txt, When } from "../components/ui";
import { clean } from "../lib/text";
import { sortRepos } from "../lib/upkeep";
import { useAction, useApi } from "../lib/useApi";
import { PathText } from "./GitLab";

const HELP =
  "Agent 以 checkout、clone、link_repo 取得 repo 後自動登記。push 只能推這些 repo，而且只能推到登記的專案。刪除只收回 push，不刪 workspace 的檔案，Agent 再次登記後才能再 push。每個 Agent 最多 500 筆。";

export function AgentRepos({ agent }: { agent: string }) {
  const { data, error, initial, reload } = useApi<DashboardView>("/api/dashboard?range=1h", POLL);
  const rows = useMemo(() => sortRepos(data?.repos ?? []).filter((r) => r.agent === agent), [data, agent]);
  const act = useAction();
  const [ask, setAsk] = useState<RepoEntry | null>(null);
  const remove = (r: RepoEntry) =>
    // path 為清單上的原樣 (core 以位元組完全相等比對)
    void act.run(() => api("/api/repos/remove", { method: "POST", body: { agent: r.agent, path: r.path } }), `已刪除 ${clean(r.path)} 的登記`).then(reload);
  return (
    <section id="ag-sec-repos" tabIndex={-1} className="dsec" aria-label="負責的 Repository">
      <h2 className="ag-h">
        負責的 Repository <span className="ag-h-n">{data ? rows.length : "—"}</span> <InfoTip id="ag-repos-help" text={HELP} label="負責的 Repository 的說明" />
      </h2>
      {data !== null && <InlineError error={error} />}
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <div className="tablewrap">
        <table className="grid t-cards">
          <thead>
            <tr>
              <th>路徑</th>
              <th>專案</th>
              <th>登記時間</th>
              <th className="up-acts-h au-act">操作</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={4} loading={initial} error={data === null ? error : null} onRetry={reload} />}
            {rows.map((r) => (
              <tr key={r.path}>
                <td className="mono up-url t-full" title={clean(r.path)}>
                  <Txt value={r.path} />
                </td>
                <td className="mono" title={r.project ? clean(r.project) : undefined}>{r.project ? <PathText path={r.project} /> : <span className="mute">—</span>}</td>
                <td className="dim"><When ts={r.created_ms} /></td>
                <td className="au-act">
                  <button type="button" className="btn sm" aria-label={`刪除 ${clean(r.path)} 的登記`} disabled={act.busy} onClick={() => setAsk(r)}>
                    刪除
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <Confirm
        message={ask ? `刪除 ${ask.agent} 登記的 ${ask.path}？` : null}
        facts={[
          ["檔案", "只刪登記，不刪 workspace 的檔案"],
          ["之後", "這個路徑不能 push，直到 Agent 再次登記"],
        ]}
        title="刪除 repo 登記"
        confirmLabel="刪除登記"
        danger
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          const r = ask;
          setAsk(null);
          if (r) remove(r);
        }}
      />
    </section>
  );
}
