// 設定的內建規則：逐條調整 managed-settings 的規則與要核准的動作 (docs/web/screens.md「設定」)。

import { useHostApi } from "../lib/hosts";
import { useMemo, useState } from "react";

import type { PermissionMode, PermissionView } from "../api/types";
import { Select } from "../components/Select";
import { activeCount, Btn, Cmd, CmdBar, CmdSep, Confirm, Dropdown, Empty, Filters, InfoTip, LoadBar, MessageBar, Pager, SearchBox, Txt, type Fact } from "../components/ui";
import { actionLabel, byPermission, kindLabel, kindOptions, loosenFacts, MODE_LABEL, modesFor, savedText, type StateFilter } from "../lib/permissions";
import { useFilteredPage } from "../lib/paging";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { useSelection } from "../lib/useSelection";

const HELP =
  "所有 Agent 共用。「要核准的動作」立即生效，其他在重建 agent 容器後生效。\nForce push 在「權限」；丟棄變更在「Agent 共用設定」。";

const STATES: { value: StateFilter; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "changed", label: "改過的" },
  ...(Object.entries(MODE_LABEL) as [PermissionMode, string][]).map(([value, label]) => ({ value, label })),
];

const options = (modes: readonly PermissionMode[]) => modes.map((m) => ({ value: m, label: MODE_LABEL[m] }));

interface Ask {
  list: PermissionView[];
  mode: PermissionMode | null;
  facts: Fact[];
}

export function PermissionRules() {
  const api = useHostApi();
  const { data, error, initial, refreshing, reload } = useApi<PermissionView[]>("/api/settings/permissions");
  const [q, setQ] = useState("");
  const [kind, setKind] = useState("all");
  const [state, setState] = useState<StateFilter>("all");
  const view = useFilteredPage(data, { q, kind, state }, byPermission);
  const rows = view.rows;
  const keys = useMemo(() => rows.map((p) => p.name), [rows]);
  const sel = useSelection(keys);
  const picked = rows.filter((p) => sel.selected.has(p.name));
  const act = useAction();
  const [ask, setAsk] = useState<Ask | null>(null);
  /** 選取的項目要改成的模式 */
  const [bulk, setBulk] = useState<PermissionMode>("ask");
  const bulkModes = modesFor(picked);
  const bulkMode = bulkModes.includes(bulk) ? bulk : "ask";

  const save = async (list: PermissionView[], mode: PermissionMode | null) => {
    const ok = await act.run(() => api("/api/settings/permissions", { method: "POST", body: { names: list.map((p) => p.name), mode } }), savedText(list));
    if (ok) sel.clear();
    reload();
  };
  const change = (list: PermissionView[], mode: PermissionMode | null) => {
    const facts = loosenFacts(list, mode);
    if (facts) setAsk({ list, mode, facts });
    else void save(list, mode);
  };

  return (
    <>
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={reload} busy={refreshing} />
        {/* 批次修改：選了規則才出現 */}
        {picked.length > 0 && (
          <>
            <CmdSep />
            <span className="perm-n">已選 {picked.length} 項</span>
            <Select className="perm-bulk" prefix="選取的改成" value={bulkMode} options={options(bulkModes)} disabled={act.busy} onChange={setBulk} />
            <Btn disabled={act.busy} onClick={() => change(picked, bulkMode)}>
              套用
            </Btn>
            <Btn disabled={!picked.some((p) => p.mode !== p.default) || act.busy} onClick={() => change(picked, null)}>
              恢復預設
            </Btn>
          </>
        )}
      </CmdBar>
      <MessageBar error={act.error ?? (data && error)} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      <Filters
        active={activeCount([
          [kind, "all"],
          [state, "all"],
        ])}
      >
        <SearchBox value={q} onChange={setQ} placeholder="篩選規則" />
        <Dropdown label="分類" value={kind} options={kindOptions(data ?? [])} onChange={setKind} />
        <Dropdown label="模式" value={state} options={STATES} onChange={setState} />
      </Filters>
      <LoadBar on={refreshing && !initial} />
      <div className="tablewrap">
        <table className="grid perm-t">
          <thead>
            <tr>
              <th className="cb">
                <input type="checkbox" aria-label="全選" checked={sel.all} onChange={sel.toggleAll} />
              </th>
              <th>
                規則 <InfoTip id="perm-help" text={HELP} label="內建規則的說明" />
              </th>
              <th className="t-opt-s">分類</th>
              <th>模式</th>
              <th className="t-opt-s">預設</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && <Empty cols={5} loading={initial} error={data === null ? error : null} onRetry={reload} />}
            {rows.map((p) => {
              const title = actionLabel(p);
              const name = title ?? clean(p.name);
              return (
                <tr key={p.name} className={sel.selected.has(p.name) ? "picked" : undefined}>
                  <td className="cb">
                    <input type="checkbox" aria-label={`選取 ${name}`} checked={sel.selected.has(p.name)} onChange={() => sel.toggle(p.name)} />
                  </td>
                  <td className="t-main">
                    {title ?? <Txt className="mono" value={p.name} />}
                    <span className="t-more-s t-sub">
                      {kindLabel(p.kind)}，預設{MODE_LABEL[p.default]}
                    </span>
                  </td>
                  <td className="t-opt-s">{kindLabel(p.kind)}</td>
                  <td className="perm-mode">
                    <Select label={`${name} 的模式`} value={p.mode} options={options(modesFor([p]))} disabled={act.busy} onChange={(m) => m !== p.mode && change([p], m)} />
                  </td>
                  <td className="t-opt-s">
                    {p.mode === p.default ? (
                      <span className="dim">{MODE_LABEL[p.default]}</span>
                    ) : (
                      <Btn className="sm" disabled={act.busy} aria-label={`${name} 恢復預設 (${MODE_LABEL[p.default]})`} onClick={() => change([p], null)}>
                        恢復為{MODE_LABEL[p.default]}
                      </Btn>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} selected={picked.length} />
      <Confirm
        message={ask === null ? null : ask.list.length === 1 ? "放寬這一項？" : `更改 ${ask.list.length} 項，其中有放寬？`}
        title="放寬內建規則"
        confirmLabel="確認放寬"
        danger
        facts={ask?.facts}
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          const a = ask;
          setAsk(null);
          if (a) void save(a.list, a.mode);
        }}
      />
    </>
  );
}
