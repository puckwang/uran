import { useEffect, useState } from "react";
import type { AuditPage, AuditSource } from "../api/types";
import { Cmd, CmdBar, Dropdown, Empty, Filters, MessageBar, PageTitle, Pager, SearchBox, Txt } from "../components/ui";
import { formatTime, query } from "../lib/format";
import { clampPage, pageCount, usePageSize } from "../lib/paging";
import { useApi } from "../lib/useApi";
import { checkAuditQuery } from "../lib/validate";

const TABS: { value: AuditSource; label: string }[] = [
  { value: "host", label: "主機" },
  { value: "tasks", label: "任務事件" },
];
const DAYS = [
  { value: 1, label: "過去 1 天" },
  { value: 7, label: "過去 7 天" },
  { value: 30, label: "過去 30 天" },
  { value: 90, label: "過去 90 天" },
];
const MAX_PAGE = 1000;

/** 稽核：伺服器分頁 (page、size 參數)，外觀與其他頁共用 Pager；換頁時保留舊資料到新資料到達 */
export function Audit() {
  const [source, setSource] = useState<AuditSource>("host");
  const [days, setDays] = useState(7);
  const [draft, setDraft] = useState("");
  const [q, setQ] = useState("");
  const [page, setPage] = useState(1);
  const [qError, setQError] = useState<string | null>(null);
  const [size] = usePageSize();
  // 換每頁筆數時回到第 1 頁
  const [lastSize, setLastSize] = useState(size);
  if (size !== lastSize) {
    setLastSize(size);
    setPage(1);
  }
  const { data, error, initial, reload } = useApi<AuditPage>(`/api/audit${query({ source, days, q, page, size })}`, {
    keep: true,
    keepKey: `${source}|${days}|${q}|${size}`,
  });

  const total = data?.total ?? 0;
  const pages = Math.min(MAX_PAGE, pageCount(total, size));
  const entries = data?.entries ?? [];
  // 資料變少 (例如紀錄被輪替) 時回到最後一頁
  useEffect(() => {
    if (data && page > pages) setPage(Math.max(1, pages));
  }, [data, page, pages]);

  const search = () => {
    const err = checkAuditQuery(draft);
    setQError(err);
    if (err) return;
    setQ(draft);
    setPage(1);
  };

  return (
    <div className="page">
      <PageTitle icon="doc" title="稽核" />
      <CmdBar>
        <Cmd icon="refresh" label="重新整理" onClick={reload} />
      </CmdBar>
      <MessageBar error={qError ?? error} />
      <Filters>
        <div className="seg" role="tablist" aria-label="來源">
          {TABS.map((t) => (
            <button
              key={t.value}
              type="button"
              role="tab"
              aria-selected={source === t.value}
              className={source === t.value ? "on" : undefined}
              onClick={() => {
                setSource(t.value);
                setPage(1);
              }}
            >
              {t.label}
            </button>
          ))}
        </div>
        <SearchBox value={draft} onChange={setDraft} placeholder="關鍵字" onSubmit={search} />
        <Dropdown
          label="時間"
          value={days}
          options={DAYS}
          onChange={(d) => {
            setDays(d);
            setPage(1);
          }}
        />
      </Filters>
      <div className="tablewrap">
        <table className="grid mono">
          <thead>
            <tr>
              <th>時間</th>
              <th>事件</th>
              <th>內容</th>
            </tr>
          </thead>
          <tbody>
            {entries.length === 0 && <Empty cols={3} loading={initial} />}
            {entries.map((e, i) => (
              <tr key={`${page}-${i}`}>
                <td className="dim">{formatTime(e.ts)}</td>
                <td>
                  <Txt value={e.event} />
                </td>
                <td className="wrap-cell">
                  <Txt value={e.summary} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <Pager page={page} pages={pages} total={total} onPage={(p) => setPage(clampPage(p, pages))} />
    </div>
  );
}
