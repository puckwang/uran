// 總覽的「我的 GitLab」與「追蹤」widget (docs/web/gitlab.md)：點一列在側邊欄開詳細 (GitLabDetail)。
// 資料由即時更新每 60 秒推送 (titania 的 GITLAB_INTERVAL)。

import { useState } from "react";
import type { GitLabRow, GitLabWatchItem } from "../api/types";
import { Icon } from "../components/Icon";
import { Btn, InlineError, When } from "../components/ui";
import { GITLAB_QUERY, minePath, refText, WATCH_PATH, type MineTab } from "../lib/gitlab";
import { href } from "../lib/router";
import { clean } from "../lib/text";
import { useApi } from "../lib/useApi";
import { AssignDialog, Author, LabelChip, NewsTag, refOf, WatchButton } from "./GitLab";
import { createdText, type MrDraft } from "./Tasks";
import type { Shared } from "./OverviewWidgets";

const TABS: { key: MineTab; label: string }[] = [
  { key: "review", label: "待我 Review" },
  { key: "mine", label: "我的 MR" },
  { key: "assigned", label: "指派給我" },
  { key: "mention", label: "提到我" },
];
/** widget 內最多幾列 (側邊欄為全部，最多 50) */
const ROWS = 8;

function TaskTag({ task }: { task: { id: number; status: string } | null }) {
  return task === null ? null : (
    <a className="tag" href={href({ page: "tasks", id: task.id })}>
      #{task.id} {clean(task.status)}
    </a>
  );
}

export function GitLabMineBody({ s, full }: { s: Shared; full: boolean }) {
  const [tab, setTab] = useState<MineTab>("review");
  const v = useApi<{ items: GitLabRow[] }>(minePath(tab), { poll: true, keep: true });
  const [assign, setAssign] = useState<MrDraft | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const rows = (v.data?.items ?? []).slice(0, full ? 50 : ROWS);
  return (
    <>
      <div className="gl-widget-tabs" role="tablist" aria-label="我的 GitLab">
        {TABS.map((t) => (
          <button key={t.key} type="button" role="tab" aria-selected={tab === t.key} className={tab === t.key ? "btn sm pri" : "btn sm"} onClick={() => setTab(t.key)}>
            {t.label}
          </button>
        ))}
      </div>
      <InlineError error={err ?? v.error} />
      {rows.length === 0 && !v.initial && !v.error && <p className="mute">沒有項目</p>}
      {rows.map((r) => (
        <div key={`${r.kind}${r.project_id}-${r.iid}`} className="gl-wrow">
          <div className="gl-wtop">
            <button type="button" className="linkish gl-wtitle" onClick={(e) => s.open({ kind: "gitlab", name: r.title, ref: refOf(r) }, e.currentTarget)}>
              {r.draft && <span className="tag">Draft</span>} {clean(r.title)}
            </button>
            <NewsTag news={r.news} />
          </div>
          <div className="gl-wmeta">
            <span className="mono dim">{refText(r.kind, r.path, r.iid)}</span>
            <Author name={r.mentioned_by ?? r.author} untrusted={r.mentioned_by === undefined && r.untrusted} />
            {full && r.labels.map((l) => <LabelChip key={l} name={l} />)}
            <TaskTag task={r.task} />
            <span className="dim">
              <Icon name="chat" size={12} /> {r.user_notes_count}
            </span>
            <span className="dim">
              <When ts={r.mentioned_at ?? r.updated_at} />
            </span>
            <button type="button" className="lnk gl-wact" title="指派給 Agent" onClick={() => setAssign({ kind: r.kind, project: r.path, iid: String(r.iid), agent: "", body: "" })}>
              ⇢ Agent
            </button>
            <WatchButton r={refOf(r)} watched={r.watched} onDone={(_, e) => (e ? setErr(e) : (setErr(null), v.reload()))} />
            <a className="lnk" href={r.web_url} target="_blank" rel="noopener noreferrer" title="在 GitLab 開啟">
              ↗
            </a>
          </div>
        </div>
      ))}
      {!full && (v.data?.items.length ?? 0) > ROWS && (
        <Btn className="sm" onClick={() => s.open({ kind: "widget", id: "glmine" })}>
          全部 ({v.data?.items.length})
        </Btn>
      )}
      {assign && <AssignDialog draft={assign} onClose={() => setAssign(null)} onCreated={(id) => (s.action.setNotice(createdText(id)), v.reload())} />}
    </>
  );
}

export function GitLabWatchBody({ s, full }: { s: Shared; full: boolean }) {
  const v = useApi<{ items: GitLabWatchItem[] }>(WATCH_PATH, { poll: true });
  const [err, setErr] = useState<string | null>(null);
  const all = v.data?.items ?? [];
  const rows = all.slice(0, full ? 200 : ROWS);
  return (
    <>
      <InlineError error={err ?? v.error} />
      {all.length === 0 && !v.initial && !v.error && (
        <p className="mute">
          沒有追蹤的項目：在 <a href={href({ page: "gitlab", query: GITLAB_QUERY })}>GitLab</a> 按 ☆ 加入
        </p>
      )}
      {rows.map((w) => {
        const ref = { kind: w.kind, project: w.project_id, iid: w.iid };
        const title = w.state.title ?? refText(w.kind, w.state.path ?? String(w.project_id), w.iid);
        return (
          <div key={`${w.kind}${w.project_id}-${w.iid}`} className="gl-wrow">
            <div className="gl-wtop">
              <button type="button" className="linkish gl-wtitle" onClick={(e) => s.open({ kind: "gitlab", name: title, ref }, e.currentTarget)}>
                {clean(title)}
              </button>
              <NewsTag news={w.news} />
            </div>
            <div className="gl-wmeta">
              <span className="mono dim">{refText(w.kind, w.state.path ?? String(w.project_id), w.iid)}</span>
              {w.state.state && w.state.state !== "opened" && <span className="tag">{clean(w.state.state)}</span>}
              <TaskTag task={w.task} />
              <span className="dim">
                <When ts={w.news_ms ?? w.state.updated_at ?? w.added_ms} />
              </span>
              <span className="gl-wact">
                <WatchButton r={ref} watched onDone={(_, e) => (e ? setErr(e) : (setErr(null), v.reload()))} />
              </span>
            </div>
          </div>
        );
      })}
      {!full && all.length > ROWS && (
        <Btn className="sm" onClick={() => s.open({ kind: "widget", id: "glwatch" })}>
          全部 ({all.length})
        </Btn>
      )}
    </>
  );
}
