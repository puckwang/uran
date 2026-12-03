import { useState } from "react";
import { api } from "../api/client";
import type { ApprovalView } from "../api/types";
import { useOverview } from "../components/OverviewContext";
import { Blade, Btn, Cmd, CmdBar, CmdSep, Dot, Dropdown, Empty, Filters, MessageBar, PageTitle, Pager, Txt } from "../components/ui";
import { formatRemaining, formatTime, query } from "../lib/format";
import { approvalLabel } from "../lib/labels";
import { useFilteredPage } from "../lib/paging";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";

type Scope = "pending" | "all";
const SCOPES = [
  { value: "pending" as Scope, label: "待核准" },
  { value: "all" as Scope, label: "全部" },
];
const any = () => true;

export function Approvals() {
  const [scope, setScope] = useState<Scope>("pending");
  const [picked, setPicked] = useState<number | null>(null);
  const { data, error, initial, reload } = useApi<ApprovalView[]>(`/api/approvals${query({ status: scope })}`);
  const overview = useOverview();
  const action = useAction();
  const view = useFilteredPage(data, {}, any);
  const rows = view.rows;
  const shown = (data ?? []).find((a) => a.id === picked) ?? null;
  const decidable = shown?.status === "pending";

  const refresh = () => {
    reload();
    overview.reload();
  };

  /** 送出中的動作 (按鈕顯示轉圈)；送出中兩個按鈕都停用 */
  const [pending, setPending] = useState<"approve" | "deny" | null>(null);
  const decide = async (verb: "approve" | "deny") => {
    if (!shown || !decidable) return;
    // 送出中再按會被 action.run 忽略 (不重複送出)
    await action.run(async () => {
      setPending(verb);
      try {
        await api(`/api/approvals/${shown.id}/${verb}`, { method: "POST" });
      } finally {
        setPending(null);
      }
    });
    refresh();
  };

  return (
    <div className={shown ? "has-blade" : "no-blade"}>
      <div className="page">
        <PageTitle icon="shield" title="核准" />
        <CmdBar>
          <Cmd icon="check" label="核准" onClick={() => decide("approve")} disabled={!decidable || action.busy} busy={pending === "approve"} />
          <Cmd icon="x" label="拒絕" onClick={() => decide("deny")} disabled={!decidable || action.busy} busy={pending === "deny"} />
          <CmdSep />
          <Cmd icon="refresh" label="重新整理" onClick={refresh} />
        </CmdBar>
        <MessageBar error={action.error ?? error} onClose={action.error ? () => action.setError(null) : undefined} />
        <Filters>
          <Dropdown label="狀態" value={scope} options={SCOPES} onChange={setScope} />
        </Filters>
        <div className="tablewrap">
          <table className="grid">
            <thead>
              <tr>
                <th>動作</th>
                <th>Agent</th>
                <th>任務</th>
                <th>狀態</th>
                <th>到期</th>
              </tr>
            </thead>
            <tbody>
              {rows.length === 0 && <Empty cols={5} loading={initial} />}
              {rows.map((a) => {
                const l = approvalLabel(a.status);
                return (
                  <tr key={a.id} className={a.id === picked ? "picked" : undefined}>
                    <td className="ellipsis wide">
                      <button type="button" className="lnk" onClick={() => setPicked(a.id)}>
                        {clean(a.action)}
                      </button>
                    </td>
                    <td>
                      <Txt value={a.agent} />
                    </td>
                    <td>{a.task_id}</td>
                    <td>
                      <Dot tone={l.tone}>{l.text}</Dot>
                    </td>
                    <td className="dim">{a.status === "pending" ? formatRemaining(a.expires) : "—"}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} />
      </div>
      {shown && (
        <Blade
          title={<Txt value={shown.action} />}
          sub={
            <>
              <Txt value={shown.agent} /> · 任務 {shown.task_id} · {approvalLabel(shown.status).text}
            </>
          }
          onClose={() => setPicked(null)}
        >
          <dl className="kv">
            <dt>建立時間</dt>
            <dd>{formatTime(shown.created)}</dd>
            <dt>到期</dt>
            <dd>{formatTime(shown.expires)}</dd>
          </dl>
          <pre className="pre">{clean(shown.summary)}</pre>
          {decidable && (
            <div className="actions">
              <Btn primary onClick={() => decide("approve")} disabled={action.busy} busy={pending === "approve"}>
                核准
              </Btn>
              <Btn onClick={() => decide("deny")} disabled={action.busy} busy={pending === "deny"}>
                拒絕
              </Btn>
            </div>
          )}
        </Blade>
      )}
    </div>
  );
}
