import { useMemo, useState, type FormEvent } from "react";
import { api, ApiError } from "../api/client";
import type { Created, TaskDetail, TaskView } from "../api/types";
import { Icon } from "../components/Icon";
import { href } from "../lib/router";
import { useOverview } from "../components/OverviewContext";
import { Blade, Btn, Cmd, CmdBar, CmdSep, Dialog, Dot, Dropdown, Empty, Field, Filters, MessageBar, PageTitle, Pager, SearchBox, Txt } from "../components/ui";
import { formatTime, query } from "../lib/format";
import { isOpenTask, taskLabel } from "../lib/labels";
import { matchText, useFilteredPage } from "../lib/paging";
import { clean } from "../lib/text";
import { useAction, useApi, useBusy } from "../lib/useApi";
import { useSelection } from "../lib/useSelection";
import { checkTaskBody, checkTaskTitle } from "../lib/validate";

type Scope = "open" | "all";
const SCOPES = [
  { value: "open" as Scope, label: "未結束" },
  { value: "all" as Scope, label: "全部" },
];
const byTitle = (t: TaskView, f: { q: string }) => matchText(t.title, f.q);

function NewTaskDialog({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated: () => void }) {
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [errors, setErrors] = useState<{ title?: string | null; body?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();

  const close = () => {
    setTitle("");
    setBody("");
    setErrors({});
    onClose();
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const local = { title: checkTaskTitle(title), body: checkTaskBody(body) };
    setErrors(local);
    if (local.title || local.body) return;
    // 送出中再按 (Enter 或連點) 不會重複送出
    await run(async () => {
      try {
        await api<Created>("/api/tasks", { method: "POST", body: { title, body } });
        onCreated();
        close();
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : "請求失敗";
        const field = err instanceof ApiError ? err.field : undefined;
        setErrors(field === "title" || field === "body" ? { [field]: msg } : { form: msg });
      }
    });
  };

  return (
    <Dialog open={open} title="新增任務" onClose={close}>
      <form onSubmit={submit} noValidate>
        <Field label="標題" error={errors.title}>
          <input name="title" value={title} onChange={(e) => setTitle(e.target.value)} autoFocus />
        </Field>
        <Field label="內容" error={errors.body}>
          <textarea name="body" rows={8} value={body} onChange={(e) => setBody(e.target.value)} />
        </Field>
        <MessageBar error={errors.form ?? null} />
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            新增
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

/** 只開 https 的 GitLab 網址 (伺服器只在 gitlab.url 之下時提供) */
export function safeLink(url: string | null | undefined): string | null {
  return typeof url === "string" && /^https:\/\/[^\s/?#@\\]+\/[^\s\\]*$/.test(url) ? url : null;
}

/** 任務詳情：事件時間軸、GitLab 連結、跳到稽核 (帶入篩選) */
function TaskTimeline({ id }: { id: number }) {
  const { data, error, initial } = useApi<TaskDetail>(`/api/tasks/${id}/events`);
  const link = safeLink(data?.url);
  return (
    <section className="tk-detail" aria-label="事件">
      <div className="tk-links">
        {link && (
          <a href={link} target="_blank" rel="noopener noreferrer" className="tk-link">
            <Icon name="external" />
            GitLab
          </a>
        )}
        <a href={href({ page: "audit", tab: "tasks", q: `task=${id} ` })} className="tk-link">
          <Icon name="doc" />
          稽核
        </a>
      </div>
      <h3 className="tk-h">事件</h3>
      <MessageBar error={error} />
      {initial && <span className="skel skel-line" aria-hidden="true" />}
      <ol className="tk-tl">
        {data?.events.map((e, i) => (
          <li key={i}>
            <span className="tk-ts">{formatTime(e.ts)}</span>
            <span className="tk-ev">
              <Txt value={e.event} />
            </span>
            <span className="tk-actor">
              <Txt value={e.actor} />
            </span>
          </li>
        ))}
      </ol>
    </section>
  );
}

export function Tasks() {
  const [scope, setScope] = useState<Scope>("open");
  const [filter, setFilter] = useState("");
  const [adding, setAdding] = useState(false);
  const [detail, setDetail] = useState<number | null>(null);
  const { data, error, initial, reload } = useApi<TaskView[]>(`/api/tasks${query({ status: scope })}`);
  const overview = useOverview();
  const action = useAction();

  const view = useFilteredPage(data, { q: filter }, byTitle);
  const rows = view.rows;
  const ids = useMemo(() => rows.map((t) => t.id), [rows]);
  const sel = useSelection(ids);
  const cancellable = rows.filter((t) => sel.selected.has(t.id) && isOpenTask(t.status));
  const shown = (data ?? []).find((t) => t.id === detail) ?? null;

  const refresh = () => {
    reload();
    overview.reload();
  };

  const cancel = async () => {
    const ok = await action.run(async () => {
      for (const t of cancellable) await api(`/api/tasks/${t.id}/cancel`, { method: "POST" });
    });
    if (ok) sel.clear();
    refresh();
  };

  return (
    <div className={shown ? "has-blade" : "no-blade"}>
      <div className="page">
        <PageTitle icon="list" title="任務" />
        <CmdBar>
          <Cmd icon="add" label="新增" onClick={() => setAdding(true)} />
          <Cmd icon="x" label="取消" onClick={cancel} disabled={cancellable.length === 0} busy={action.busy} />
          <CmdSep />
          <Cmd icon="refresh" label="重新整理" onClick={refresh} />
        </CmdBar>
        <MessageBar error={action.error ?? error} onClose={action.error ? () => action.setError(null) : undefined} />
        <Filters>
          <SearchBox value={filter} onChange={setFilter} placeholder="依標題篩選" />
          <Dropdown label="狀態" value={scope} options={SCOPES} onChange={setScope} />
        </Filters>
        <div className="tablewrap">
          <table className="grid">
            <thead>
              <tr>
                <th className="cb">
                  <input type="checkbox" aria-label="全選" checked={sel.all} onChange={sel.toggleAll} />
                </th>
                <th>ID</th>
                <th>標題</th>
                <th>狀態</th>
                <th>來源</th>
                <th>Agent</th>
                <th>建立時間</th>
              </tr>
            </thead>
            <tbody>
              {rows.length === 0 && <Empty cols={7} loading={initial} />}
              {rows.map((t) => {
                const l = taskLabel(t.status);
                return (
                  <tr key={t.id} className={sel.selected.has(t.id) || detail === t.id ? "picked" : undefined}>
                    <td className="cb">
                      <input type="checkbox" aria-label={`選取 ${t.id}`} checked={sel.selected.has(t.id)} onChange={() => sel.toggle(t.id)} />
                    </td>
                    <td>{t.id}</td>
                    <td className="ellipsis wide">
                      <button type="button" className="lnk" onClick={() => setDetail(t.id)}>
                        {clean(t.title)}
                      </button>
                    </td>
                    <td>
                      <Dot tone={l.tone}>{l.text}</Dot>
                    </td>
                    <td>
                      <Txt value={t.source} />
                      {t.untrusted && <span className="tag warn">untrusted</span>}
                    </td>
                    <td>{t.agent ? <Txt value={t.agent} /> : <span className="mute">—</span>}</td>
                    <td className="dim">{formatTime(t.created, false)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} selected={sel.selected.size} />
      </div>
      {shown && (
        <Blade title={<Txt value={shown.title} />} sub={<>任務 {shown.id} · {taskLabel(shown.status).text}</>} onClose={() => setDetail(null)}>
          <dl className="kv">
            <dt>來源</dt>
            <dd>
              <Txt value={shown.source} />
              {shown.untrusted && <span className="tag warn">untrusted</span>}
            </dd>
            <dt>Agent</dt>
            <dd>{shown.agent ? <Txt value={shown.agent} /> : "—"}</dd>
            <dt>建立時間</dt>
            <dd>{formatTime(shown.created)}</dd>
            <dt>更新時間</dt>
            <dd>{formatTime(shown.updated)}</dd>
          </dl>
          {shown.body !== "" && <pre className="pre">{clean(shown.body)}</pre>}
          <TaskTimeline id={shown.id} />
        </Blade>
      )}
      <NewTaskDialog open={adding} onClose={() => setAdding(false)} onCreated={refresh} />
    </div>
  );
}
