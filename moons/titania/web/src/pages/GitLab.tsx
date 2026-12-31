// GitLab 頁 (#/gitlab，docs/web/gitlab.md)：範圍內的 MR、Issue 清單，選一列在右側開詳細。
// 詳細 (GitLabDetail) 也用在總覽「我的 GitLab」與「追蹤」的側邊欄。
// 內容都來自 GitLab (不可信)：markdown 只組成 React 元素 (lib/markdown)，作者不在信任名單的標 `!`。

import { useGo, useHostApi, useHref, type Href, useSendText, useHost, hostKey } from "../lib/hosts";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { ApiError } from "../api/client";
import type {
  AgentView,
  ConfigView,
  GitLabChange,
  GitLabCommit,
  GitLabDiscussion,
  GitLabJob,
  GitLabKind,
  GitLabLabel,
  GitLabMilestone,
  GitLabMilestonesView,
  GitLabListView,
  GitLabOverview,
  GitLabPipeline,
  GitLabRow,
  GitLabUpdated,
  GitLabUranView,
  GitLabWatchItem,
  Dispatched,
  TermsView,
} from "../api/types";
import { ClashConfirm, StaleNote, type Clash } from "../components/Conflict";
import { useDirtyClose } from "../components/DirtyClose";
import { Icon } from "../components/Icon";
import { Waiting } from "../components/Orbit";
import { POLL } from "../components/OverviewContext";
import { TermsCallout } from "../components/Terms";
import { BadText, Blade, Btn, Cmd, CmdBar, CmdSep, Confirm, Dialog, Dot, Dropdown, Empty, Field, Filters, InlineError, LoadBar, LoadFailed, MessageBar, InfoTip, PageTitle, PlainBtn, SearchBox, SelectField, Spinner, TabList, tabId, Tip, Txt, When, type Fact, type ToastLink } from "../components/ui";
import {
  checkBranch,
  canDispatch,
  defaultBranch,
  dispatchedRows,
  dispatchItems,
  dispatchSummary,
  emptyDiff,
  forKind,
  GITLAB_QUERY,
  LIST_FILTERS,
  MAX_FILTER_LABELS,
  parseFilters,
  MAX_DISPATCH,
  rowKey,
  gitlabBase,
  isBot,
  itemPath,
  listPath,
  MAX_SEARCH,
  mergeBlock,
  mergePending,
  milestoneProjects,
  milestonesPath,
  milestoneTitles,
  newsText,
  pipelineText,
  refText,
  sameItem,
  scopedLabel,
  stateText,
  TABS,
  unresolved,
  WATCH_PATH,
  type GitLabQuery,
  type FilterText,
  type ItemRef,
  type ListFilters,
  type ListSort,
  type ListState,
  type Tab,
  type UpdatedWithin,
} from "../lib/gitlab";
import { actionLabel } from "../lib/approvals";
import { approvalLine } from "../lib/approvalText";
import { maybeApplied } from "../lib/coreText";
import { GitLabMarkdown, type GitLabContext } from "../lib/markdown";
import { phaseLabel, useTaskPhase } from "../lib/taskPhase";
import { APPROVAL_QUERY } from "../lib/router";
import { TICK_MS, useTick } from "../lib/stamp";
import { clean } from "../lib/text";
import { useRowGuard } from "../lib/useRowGuard";
import { useServerDraft } from "../lib/serverDraft";
import { useAction, useApi, useBusy, useReloadOn, type ApiState } from "../lib/useApi";
import { accPage, accRows, useDebounced, type PageAcc } from "../lib/paging";
import { ConfirmReminder } from "../components/ConfirmPanel";
import { onHost, unansweredCount, unansweredOf, useConfirmations, waitingFacts } from "../lib/confirmations";
import { createdLink, createdText, MrDialog, type MrDraft } from "./Tasks";
import { useVolatile } from "../lib/unsaved";
import { chatDraft, INTERNAL, markSending, setChatDraft, takeChatDraft, useChatDraft } from "../lib/chatDrafts";
import { gitlabView, lastAssigned } from "../lib/prefs";
import { checkGitlabTitle, checkNoteBody, checkTaskBody, nfc } from "../lib/validate";
import { AgentAvatar } from "../components/AgentAvatar";
import { NoQueueAgent } from "../components/ChatDialogs";
import { queueNames } from "../lib/modes";
import { Refd } from "../components/RefText";

const KINDS: { value: GitLabKind; label: string }[] = [
  { value: "mr", label: "Merge requests" },
  { value: "issue", label: "Issues" },
];
const STATES: Record<GitLabKind, { value: ListState; label: string }[]> = {
  mr: [
    { value: "opened", label: "Open" },
    { value: "merged", label: "Merged" },
    { value: "closed", label: "Closed" },
    { value: "all", label: "All" },
  ],
  issue: [
    { value: "opened", label: "Open" },
    { value: "closed", label: "Closed" },
    { value: "all", label: "All" },
  ],
};

export const refOf = (r: { kind: GitLabKind; project_id: number; iid: number }): ItemRef => ({ kind: r.kind, project: r.project_id, iid: r.iid });

/** 作者：不在信任名單時標 `!` (內容只顯示，不交給 Agent 當作指示) */
export function Author({ name, untrusted }: { name: string; untrusted: boolean }) {
  if (name === "") return <span className="mute">—</span>;
  return (
    <span className="gl-author">
      @{clean(name)}
      {untrusted && (
        <span className="tag warn" title="不在信任名單：內容只顯示，不會交給 Agent 當作指示">
          !
        </span>
      )}
    </span>
  );
}

/** label (`key::value` 顯示為 scoped label) */
export function LabelChip({ name }: { name: string }) {
  const sc = scopedLabel(name);
  return sc === null ? (
    <span className="chip gl-label">{clean(name)}</span>
  ) : (
    <span className="chip gl-label gl-scoped">
      <span className="gl-scope">{clean(sc.scope)}</span>
      {clean(sc.value)}
    </span>
  );
}

/** 追蹤 (☆) 的切換 */
export function WatchButton({ r, watched, onDone }: { r: ItemRef; watched: boolean; onDone: (msg: string | null, err?: string) => void }) {
  const api = useHostApi();
  const { busy, run } = useBusy();
  return (
    <PlainBtn
      className="lnk gl-star"
      aria-pressed={watched}
      aria-label={watched ? "取消追蹤" : "追蹤"}
      title={watched ? "取消追蹤" : "追蹤"}
      busy={busy}
      onClick={() =>
        void run(async () => {
          try {
            await api("/api/gitlab/watch", { method: "POST", body: { kind: r.kind, project: r.project, iid: r.iid, watch: !watched } });
            onDone(watched ? "已取消追蹤" : "已加入追蹤");
          } catch (e) {
            onDone(null, e instanceof ApiError ? e.message : "請求失敗");
          }
        })
      }
    >
      {watched ? "★" : "☆"}
    </PlainBtn>
  );
}

/** 任務的連結；`text`：另寫出狀態 (總覽的 widget) */
export function TaskChip({ task, text = false }: { task: { id: number; status: string } | null; text?: boolean }) {
  const href = useHref();
  const phase = useTaskPhase();
  if (task === null) return null;
  const l = phaseLabel(task.status, phase(task));
  return (
    <a className="gl-task" href={href({ page: "tasks", id: task.id })} title={`任務 #${task.id}：${l.text}`}>
      <Dot tone={l.tone}>
        #{task.id}
        {text && ` ${l.text}`}
      </Dot>
    </a>
  );
}

function TaskText({ task }: { task: { id: number; status: string } }) {
  const phase = useTaskPhase();
  return <span className="dim">{phaseLabel(task.status, phase(task)).text}</span>;
}

// ---------------------------------------------------------------- 清單

/** 打字停多久才查 (與其他讀取共用每分鐘的上限) */
const SEARCH_MS = 300;

const SORTS: { value: ListSort; label: string }[] = [
  { value: "updated_desc", label: "最近更新" },
  { value: "updated_asc", label: "最久沒更新" },
  { value: "created_desc", label: "最新建立" },
  { value: "created_asc", label: "最早建立" },
];
const WITHIN: { value: UpdatedWithin; label: string }[] = [
  { value: "", label: "不限" },
  { value: "1d", label: "1 天內" },
  { value: "7d", label: "7 天內" },
  { value: "30d", label: "30 天內" },
  { value: "90d", label: "90 天內" },
];
const DRAFTS: { value: ListFilters["draft"]; label: string }[] = [
  { value: "", label: "全部" },
  { value: "false", label: "不含 Draft" },
  { value: "true", label: "只看 Draft" },
];

/** 專案路徑：放不下時省略前面的群組，最後一段留著 */
export function PathText({ path }: { path: string }) {
  const p = clean(path);
  const at = p.lastIndexOf("/") + 1;
  return (
    <span className="gl-path">
      {at > 0 && <span className="gl-path-d">{p.slice(0, at)}</span>}
      <span className="gl-path-n">{p.slice(at)}</span>
    </span>
  );
}

export function GitLab({ query }: { query: GitLabQuery }) {
  const href = useHref();
  const go = useGo();
  // 相對時間 (更新) 每分鐘前進
  useTick(TICK_MS);
  const [page, setPage] = useState(1);
  /** 列表模式走過的頁 (上一頁)：伺服器會略過整頁都在範圍外的，頁碼不一定連續 */
  const [prevs, setPrevs] = useState<number[]>([]);
  const firstPage = () => {
    setPage(1);
    setPrevs([]);
  };
  const [search, setSearch] = useState(query.q);
  // 其他篩選與排序 (「更多篩選」，或點列上的 label、作者加入；不寫進網址)
  const [filters, setFilters] = useState<ListFilters>(LIST_FILTERS);
  // 換類型 (下拉、上一頁、連結) 時清掉另一種類型沒有的篩選：伺服器會拒絕
  const [kind, setKind] = useState(query.kind);
  if (kind !== query.kind) {
    setKind(query.kind);
    setFilters(forKind);
  }
  const filter = (patch: Partial<ListFilters>) => setFilters((f) => ({ ...f, ...patch }));
  const [more, setMore] = useState(false);
  const action = useAction();
  const set = (patch: Partial<GitLabQuery>, replace = false) => go({ page: "gitlab", query: { ...query, ...patch } }, replace);
  // 換篩選時回到第一頁
  const key = `${query.kind} ${query.state} ${query.project ?? ""} ${query.q} ${JSON.stringify(filters)}`;
  const keyRef = useRef(key);
  if (keyRef.current !== key) {
    keyRef.current = key;
    if (page !== 1) firstPage();
  }
  // 搜尋：停止輸入後才寫進網址 (換網址就會查一次)；網址由別處換掉時以網址為準
  const setLatest = useRef(set);
  setLatest.current = set;
  const searchTimer = useRef<number | undefined>(undefined);
  const searched = useRef(query.q);
  useEffect(() => {
    if (searched.current === query.q) return;
    searched.current = query.q;
    window.clearTimeout(searchTimer.current);
    setSearch(query.q);
  }, [query.q]);
  useEffect(() => () => window.clearTimeout(searchTimer.current), []);
  const onSearch = (v: string) => {
    setSearch(v);
    window.clearTimeout(searchTimer.current);
    const t = v.trim();
    if (Array.from(t).length > MAX_SEARCH) return;
    searchTimer.current = window.setTimeout(() => {
      if (searched.current === t) return;
      searched.current = t;
      setLatest.current({ q: t }, true);
    }, SEARCH_MS);
  };
  const list = useApi<GitLabListView>(listPath(query, page, filters), { keep: true, keepKey: key });
  // 條款風險：停止處理 GitLab 任務時一直顯示在頁面上 (titania/CLAUDE.md)
  const terms = useApi<TermsView>("/api/terms", POLL);
  // 含逗號的 label 無法以清單的 labels 參數篩選 (以逗號分隔)
  const addLabel = (l: string) => setFilters((f) => (l.includes(",") || f.labels.includes(l) || f.labels.length >= MAX_FILTER_LABELS ? f : { ...f, labels: [...f.labels, l] }));
  const setAuthor = (author: string) => filter({ author });
  const [view, setView] = gitlabView.use();
  // 卡片模式：無限捲動，接起已讀到的頁 (列表模式照舊換頁)
  const [acc, setAcc] = useState<PageAcc<GitLabRow>>({ key: "", pages: new Map() });
  useEffect(() => {
    const d = list.data;
    if (d && !list.loading) setAcc((a) => accPage(a, key, d.page, d.items));
  }, [list.data, list.loading, key]);
  const cards = view === "cards";
  const rows = cards ? accRows(acc, key) : (list.data?.items ?? []);
  const nextPage = list.data?.next_page ?? null;
  // 專案篩選的名稱：由看過的列得知 (網址只有 id)
  const paths = useRef(new Map<number, string>());
  for (const r of rows) paths.current.set(r.project_id, r.path);
  const projectName = query.project === null ? null : paths.current.get(query.project);
  const none = nextPage === null ? null : "這頁沒有範圍內的項目，下一頁可能有";
  const bottom = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    const el = bottom.current;
    if (!cards || !el || nextPage === null || list.loading || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver((es) => {
      if (es.some((e) => e.isIntersecting)) setPage(nextPage);
    });
    io.observe(el);
    return () => io.disconnect();
  }, [cards, nextPage, list.loading]);
  // 還沒有資料就讀取失敗 (卡片模式：某一頁；已載入的留著)
  const failed = list.data === null && list.error !== null;
  // 操作後重新讀取：卡片模式從第一頁重來 (只重讀最後一頁的話，前面的卡片會停在舊狀態)
  const reload = () => {
    if (cards && page !== 1) setPage(1);
    else list.reload();
  };
  const watched = (r: GitLabRow, msg: string | null, err?: string) => {
    if (err) return action.setError(err);
    action.setNotice(msg);
    if (!cards) return list.reload();
    // 卡片模式直接改這一張，不必從第一頁重讀
    setAcc((a) => ({ ...a, pages: new Map([...a.pages].map(([p, rs]) => [p, rs.map((x) => (rowKey(x) === rowKey(r) ? { ...x, watched: !r.watched } : x))])) }));
  };
  /** 已套用的篩選 (按一下移除) */
  const chips: { key: string; name: string; text: ReactNode; off: Partial<ListFilters> }[] = [
    ...filters.labels.map((l) => ({ key: `label ${l}`, name: "這個 label ", text: <LabelChip name={l} />, off: { labels: filters.labels.filter((x) => x !== l) } })),
    ...(["author", "assignee", "reviewer"] as const).filter((k) => filters[k] !== "").map((k) => ({ key: k, name: FILTER_NAME[k], text: `${FILTER_NAME[k]} @${clean(filters[k])}`, off: { [k]: "" } })),
    ...(["milestone", "target"] as const).filter((k) => filters[k] !== "").map((k) => ({ key: k, name: FILTER_NAME[k], text: `${FILTER_NAME[k]} ${clean(filters[k])}`, off: { [k]: "" } })),
    ...(filters.draft !== "" ? [{ key: "draft", name: " Draft ", text: DRAFTS.find((d) => d.value === filters.draft)?.label, off: { draft: "" as const } }] : []),
  ];
  const select = (r: ItemRef | null) => set({ item: r, tab: undefined });
  // 批次分派的選取 (換頁保留；分派後清空)
  const [picked, setPicked] = useState<ReadonlyMap<string, GitLabRow>>(new Map());
  useVolatile(picked.size > 0);
  const [dispatching, setDispatching] = useState(false);
  const toggle = (r: GitLabRow, on: boolean) =>
    setPicked((m) => {
      const next = new Map(m);
      if (!on) next.delete(rowKey(r));
      else if (next.size < MAX_DISPATCH) next.set(rowKey(r), r);
      return next;
    });
  const full = picked.size >= MAX_DISPATCH;
  const pickable = rows.filter(canDispatch);
  const allOnPage = pickable.length > 0 && pickable.every((r) => picked.has(rowKey(r)));
  const pickPage = (on: boolean) => {
    for (const r of pickable) toggle(r, on);
  };

  return (
    <div className={query.item !== null ? "has-blade" : "no-blade"}>
      <div className="page">
        <PageTitle title="GitLab" />
        <TermsCallout view={terms.data} />
        <CmdBar>
          <Cmd icon="refresh" label="重新整理" onClick={reload} busy={list.refreshing} />
          <CmdSep />
          <Cmd icon={view === "cards" ? "list" : "grid"} label={view === "cards" ? "列表" : "卡片"} onClick={() => {
            setView(view === "cards" ? "list" : "cards");
            firstPage();
          }} />
          {picked.size > 0 && (
            <>
              <CmdSep />
              <Cmd icon="bot" label={`分派給 Agent (${picked.size})`} onClick={() => setDispatching(true)} />
              <Cmd icon="x" label="清除選取" onClick={() => setPicked(new Map())} />
              {full && (
                <span className="dim" role="status">
                  一次最多 {MAX_DISPATCH} 個
                </span>
              )}
            </>
          )}
        </CmdBar>
        <MessageBar error={action.error ?? (list.data && list.error)} notice={action.notice} onClose={action.error ? () => action.setError(null) : undefined} />
        <Filters active={(query.state !== "opened" ? 1 : 0) + (query.project !== null ? 1 : 0) + (query.q !== "" ? 1 : 0) + chips.length + (filters.updated !== "" ? 1 : 0) + (filters.sort !== LIST_FILTERS.sort ? 1 : 0)}>
          <Dropdown
            label="類型"
            value={query.kind}
            options={KINDS}
            onChange={(v) => set({ kind: v, state: "opened", item: null, tab: undefined })}
          />
          <Dropdown label="狀態" value={query.state} options={STATES[query.kind]} onChange={(v) => set({ state: v })} />
          <Dropdown label="更新" value={filters.updated} options={WITHIN} onChange={(updated) => filter({ updated })} />
          <Dropdown label="排序" value={filters.sort} options={SORTS} onChange={(sort) => filter({ sort })} />
          <SearchBox
            value={search}
            onChange={onSearch}
            placeholder="搜尋標題與描述"
          />
          <Btn onClick={() => setMore(true)}>
            <Icon name="filter" /> 更多篩選
          </Btn>
          {query.project !== null && (
            <Btn className="sm" onClick={() => set({ project: null })}>
              專案 {projectName ? clean(projectName) : query.project} <Icon name="x" size={12} />
            </Btn>
          )}
          {chips.map((c) => (
            <Btn key={c.key} className="sm" title={`移除${c.name}篩選`} onClick={() => filter(c.off)}>
              {c.text} <Icon name="x" size={12} />
            </Btn>
          ))}
        </Filters>
        <LoadBar on={list.refreshing && !list.initial} />
        {view === "cards" ? (
          <GitLabCards rows={rows} loading={list.initial} error={failed ? list.error : null} onRetry={list.reload} current={query.item} picked={picked} full={full} onPick={toggle} onWatched={watched} onProject={(id) => set({ project: id })} onLabel={addLabel} onAuthor={setAuthor} none={none} hrefOf={(r) => href({ page: "gitlab", query: { ...query, item: refOf(r), tab: undefined } })} />
        ) : (
        <div className="tablewrap">
          <table className="grid gl-list">
            <thead>
              <tr>
                <th className="gl-sel">
                  <input type="checkbox" aria-label="選取這頁可分派的項目" checked={allOnPage} disabled={pickable.length === 0 || (full && !allOnPage)} onChange={(e) => pickPage(e.target.checked)} />
                </th>
                <th className="gl-star-h" aria-label="追蹤" />
                <th className="t-opt">編號</th>
                <th className="gl-title">標題</th>
                <th className="tk-opt">作者</th>
                <th>uran</th>
                <th className="tk-opt">留言</th>
                <th className="tk-opt">更新</th>
              </tr>
            </thead>
            <tbody>
              {rows.length === 0 && <Empty cols={8} loading={list.initial} error={failed ? list.error : null} onRetry={list.reload}>{none}</Empty>}
              {rows.map((r) => {
                const ref = refOf(r);
                const number = (
                  <span className="gl-num">
                    <button type="button" className="lnk" title={`只看這個專案：${clean(r.path)}`} aria-label={clean(r.path)} onClick={() => set({ project: r.project_id })}>
                      <PathText path={r.path} />
                    </button>
                    {r.kind === "mr" ? "!" : "#"}
                    {r.iid}
                  </span>
                );
                return (
                  <tr key={`${r.kind}${r.project_id}-${r.iid}`} className={sameItem(ref, query.item) ? "picked" : undefined}>
                    <td className="gl-sel">
                      <PickBox r={r} on={picked.has(rowKey(r))} full={full} onChange={(on) => toggle(r, on)} />
                    </td>
                    <td>
                      <WatchButton r={ref} watched={r.watched} onDone={(m, e) => watched(r, m, e)} />
                    </td>
                    <td className="mono dim t-opt">{number}</td>
                    <td className="ellipsis wide gl-title">
                      <a className="lnk" href={href({ page: "gitlab", query: { ...query, item: ref, tab: undefined } })}>
                        {r.draft && <span className="tag">Draft</span>} {clean(r.title)}
                      </a>
                      {r.labels.map((l) => (
                        <LabelBtn key={l} name={l} onPick={addLabel} />
                      ))}
                      <span className="t-more t-sub mono">{number}</span>
                    </td>
                    <td className="tk-opt">
                      <AuthorBtn r={r} onPick={setAuthor} />
                    </td>
                    <td>
                      <TaskChip task={r.task} />
                    </td>
                    <td className="tk-opt dim">{r.user_notes_count}</td>
                    <td className="tk-opt dim">
                      <When ts={r.updated_at} />
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        )}
        {cards ? (
          <div ref={bottom} className="gl-more" role="status">
            {rows.length > 0 && `${rows.length} 筆`}
            {failed && rows.length > 0 && !list.loading ? (
              <>
                {" · "}
                <BadText>讀取失敗</BadText>{" "}
                <Btn className="sm" onClick={list.reload}>
                  重試
                </Btn>
              </>
            ) : nextPage !== null || failed ? (list.loading && rows.length > 0 ? " · 載入中…" : "") : rows.length > 0 ? " · 已到底" : ""}
          </div>
        ) : (
        <div className="gl-pager">
          {(prevs.length > 0 || nextPage !== null) && (
            <>
              <Btn className="sm" disabled={prevs.length === 0} onClick={() => {
                setPage(prevs.at(-1) ?? 1);
                setPrevs(prevs.slice(0, -1));
              }}>
                <Icon name="prev" size={12} /> 上一頁
              </Btn>
              <span className="dim">第 {prevs.length + 1} 頁</span>
              <Btn className="sm" disabled={nextPage === null || list.loading} onClick={() => {
                if (nextPage === null) return;
                setPrevs([...prevs, page]);
                setPage(nextPage);
              }}>
                下一頁 <Icon name="next" size={12} />
              </Btn>
            </>
          )}
          <span className="dim">{rows.length} 筆</span>
        </div>
        )}
      </div>
      {more && (
        <FilterDialog
          kind={query.kind}
          projects={query.project !== null ? [query.project] : milestoneProjects(rows, paths.current.keys())}
          filters={filters}
          onClose={() => setMore(false)}
          onApply={(f) => {
            setMore(false);
            filter(f);
          }}
        />
      )}
      {dispatching && (
        <DispatchDialog
          rows={[...picked.values()]}
          onClose={() => setDispatching(false)}
          onDispatched={(done) => {
            // 成功的不再選取 (失敗的留著重試)；清單重新讀取以顯示新任務
            setPicked((prev) => {
              const next = new Map(prev);
              for (const r of done) next.delete(rowKey(r));
              return next;
            });
            reload();
          }}
          onDone={(msg) => {
            setDispatching(false);
            setPicked(new Map());
            action.setNotice(msg);
          }}
        />
      )}
      {query.item !== null && (
        <Blade title={<span className="mono">{refText(query.item.kind, paths.current.get(query.item.project) ?? "", query.item.iid)}</span>} onClose={() => select(null)}>
          <GitLabDetail key={`${query.item.kind}${query.item.project}-${query.item.iid}`} r={query.item} tab={query.tab} onTab={(t) => set({ tab: t }, true)} onChanged={reload} onGone={(msg) => (set({ item: null, tab: undefined }, true), action.setNotice(msg))} />
        </Blade>
      )}
    </div>
  );
}

const FILTER_NAME = { author: "作者", assignee: "Assignee", reviewer: "Reviewer", milestone: "Milestone", target: "目標分支", labels: "Label" } as const;

/** 各專案的 milestone 合在一起；讀不到的專案略過，`failed` 為全部讀不到 */
function useMilestones(projects: readonly number[]): { titles: { title: string; note: string }[]; failed: boolean } {
  const api = useHostApi();
  const [state, setState] = useState<{ titles: { title: string; note: string }[]; failed: boolean }>({ titles: [], failed: false });
  const key = projects.join(",");
  useEffect(() => {
    const ids = key === "" ? [] : key.split(",").map(Number);
    const ctl = new AbortController();
    void Promise.allSettled(ids.map((p) => api<GitLabMilestonesView>(milestonesPath(p), { signal: ctl.signal }))).then((rs) => {
      if (ctl.signal.aborted) return;
      const ok = rs.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
      setState({ titles: milestoneTitles(ok), failed: ids.length > 0 && ok.length === 0 });
    });
    return () => ctl.abort();
  }, [key]);
  return state;
}

/** 「更多篩選」：以輸入的方式篩選 (label、人、milestone、目標分支、Draft)；全部留空為不篩選 */
function FilterDialog({ kind, projects, filters, onApply, onClose }: { kind: GitLabKind; /** 列出哪些專案的 milestone */ projects: readonly number[]; filters: ListFilters; onApply: (f: Partial<ListFilters>) => void; onClose: () => void }) {
  const [text, setText] = useState<FilterText>({ ...filters, labels: filters.labels.join(", ") });
  const [draft, setDraft] = useState(filters.draft);
  const [errors, setErrors] = useState<Partial<Record<keyof FilterText, string>>>({});
  // 開啟時的專案：對話框開著時清單重讀不再換
  const [from] = useState(projects);
  const ms = useMilestones(from);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const r = parseFilters(text, filters.labels);
    setErrors(r.errors);
    if (Object.keys(r.errors).length === 0) onApply({ ...r.value, draft });
  };
  const field = (k: keyof FilterText, help: string, list?: string) => (
    <Field label={FILTER_NAME[k]} help={help} htmlFor={`gl-f-${k}`} error={errors[k] ?? null}>
      <input id={`gl-f-${k}`} name={k} value={text[k]} list={list} autoComplete="off" autoCapitalize="none" spellCheck={false} aria-invalid={errors[k] ? true : undefined} onChange={(e) => setText({ ...text, [k]: e.target.value })} />
    </Field>
  );
  return (
    <Dialog open title="更多篩選" onClose={onClose}>
      <form onSubmit={submit} noValidate>
        <div className="dialog-b">
          {field("author", "GitLab 帳號，例如 alice")}
          {field("assignee", "GitLab 帳號，例如 alice")}
          {kind === "mr" && field("reviewer", "GitLab 帳號，例如 alice")}
          {field("labels", "多個以逗號分隔，要全部符合")}
          {field("milestone", ms.failed ? "讀不到 milestone 清單，請輸入完整的標題；None 為沒有 milestone 的" : "從清單選，或輸入完整的標題；None 為沒有 milestone 的", "gl-f-milestones")}
          <datalist id="gl-f-milestones">
            <option value="None">沒有 milestone</option>
            {ms.titles.map((m) => (
              <option key={m.title} value={m.title}>
                {clean(m.note)}
              </option>
            ))}
          </datalist>
          {kind === "mr" && field("target", "完整的分支名稱，例如 main")}
          {kind === "mr" && <SelectField name="draft" label="Draft" value={draft} options={DRAFTS} onChange={setDraft} />}
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary>
            套用
          </Btn>
          <Btn
            onClick={() => {
              setText({ labels: "", author: "", assignee: "", reviewer: "", milestone: "", target: "" });
              setDraft("");
              setErrors({});
            }}
          >
            全部清除
          </Btn>
          <Btn onClick={onClose}>取消</Btn>
        </div>
      </form>
    </Dialog>
  );
}

/** 選取一項 (已有開啟中的 uran 任務，或選滿時不能選) */
function PickBox({ r, on, full, onChange }: { r: GitLabRow; on: boolean; full: boolean; onChange: (on: boolean) => void }) {
  const ok = canDispatch(r);
  return (
    <input
      type="checkbox"
      checked={on}
      disabled={!on && (!ok || full)}
      aria-label={`選取 ${refText(r.kind, r.path, r.iid)}`}
      title={!ok ? "已有開啟中的 uran 任務" : full && !on ? `一次最多分派 ${MAX_DISPATCH} 個` : "選取後可批次分派給 Agent"}
      onChange={(e) => onChange(e.target.checked)}
    />
  );
}

/** 列上的 label：點了只看這個 label */
function LabelBtn({ name, onPick }: { name: string; onPick: (name: string) => void }) {
  return (
    <button type="button" className="gl-chipbtn" title="只看這個 label" onClick={() => onPick(name)}>
      <LabelChip name={name} />
    </button>
  );
}

/** 列上的作者：點了只看這個作者 */
function AuthorBtn({ r, onPick }: { r: GitLabRow; onPick: (name: string) => void }) {
  if (r.author === "") return <Author name="" untrusted={false} />;
  return (
    <button type="button" className="gl-chipbtn" title="只看這個作者" onClick={() => onPick(r.author)}>
      <Author name={r.author} untrusted={r.untrusted} />
    </button>
  );
}

/** 卡片檢視 (同總覽的處理序列)：專案與編號、狀態、標題、作者與 label、uran 任務、留言數與更新時間 */
function GitLabCards({ rows, loading, error, onRetry, current, picked, full, onPick, onWatched, onProject, onLabel, onAuthor, none, hrefOf }: { rows: GitLabRow[]; loading: boolean; error: string | null; onRetry: () => void; current: ItemRef | null; picked: ReadonlyMap<string, GitLabRow>; full: boolean; onWatched: (r: GitLabRow, msg: string | null, err?: string) => void; onPick: (r: GitLabRow, on: boolean) => void; onProject: (id: number) => void; onLabel: (name: string) => void; onAuthor: (name: string) => void; none: string | null; hrefOf: (r: GitLabRow) => string }) {
  if (rows.length === 0) {
    if (loading) return <Waiting text="讀取 GitLab 中" />;
    return <div className="empty">{error !== null ? <LoadFailed error={error} onRetry={onRetry} /> : (none ?? "沒有符合的項目")}</div>;
  }
  return (
    <div className="bd-tks gl-cards">
      {rows.map((r) => {
        const on = picked.has(rowKey(r));
        const cls = ["bd-tk", "gl-card", on ? "on" : "", sameItem(refOf(r), current) ? "cur" : "", r.task && !canDispatch(r) ? "busy" : ""].filter(Boolean).join(" ");
        return (
          <article key={rowKey(r)} className={cls} aria-label={refText(r.kind, r.path, r.iid)}>
            <header>
              <PickBox r={r} on={on} full={full} onChange={(v) => onPick(r, v)} />
              <span className="mono gl-card-ref">
                <button type="button" className="lnk" title="只看這個專案" onClick={() => onProject(r.project_id)}>
                  {clean(r.path)}
                </button>
                {refText(r.kind, "", r.iid)}
              </span>
              <span className="sp" />
              {r.draft && <span className="tag">Draft</span>}
              <span className="dim">{stateText(r.state)}</span>
              <WatchButton r={refOf(r)} watched={r.watched} onDone={(m, e) => onWatched(r, m, e)} />
            </header>
            <h3 className="bd-tk-b gl-card-t">
              <a className="lnk" href={hrefOf(r)}>
                <Txt value={r.title} />
              </a>
            </h3>
            {r.labels.length > 0 && (
              <div className="bd-meta gl-card-l">
                {r.labels.slice(0, 6).map((l) => (
                  <LabelBtn key={l} name={l} onPick={onLabel} />
                ))}
                {r.labels.length > 6 && <span className="dim">+{r.labels.length - 6}</span>}
              </div>
            )}
            <div className="bd-meta dim">
              <AuthorBtn r={r} onPick={onAuthor} />
              <span>
                <Icon name="chat" size={12} /> {r.user_notes_count}
              </span>
              <span>
                <When ts={r.updated_at} />
              </span>
            </div>
            {r.task && (
              <footer className="gl-card-f">
                <TaskChip task={r.task} />
                {r.task.agent && <AgentAvatar name={r.task.agent} size="sm" />}
                <TaskText task={r.task} />
              </footer>
            )}
          </article>
        );
      })}
    </div>
  );
}

/** 批次分派：選取的 MR、Issue 各建立一個指定給 Agent 的任務；可選立即開始 (依 Agent 的同時執行數，超過的排隊) */
function DispatchDialog({ rows, onClose, onDispatched, onDone }: { rows: GitLabRow[]; onClose: () => void; onDispatched: (done: GitLabRow[]) => void; onDone: (msg: string) => void }) {
  const api = useHostApi();
  const agentList = useApi<AgentView[]>("/api/agents");
  const agents = queueNames(agentList.data ?? []);
  const [agent, setAgent] = useState("");
  const [body, setBody] = useState("");
  const [start, setStart] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const { busy, run } = useBusy();
  const last = lastAssigned.get();
  const pick = agents.includes(agent) ? agent : agents.includes(last) ? last : (agents[0] ?? "");
  const untrusted = rows.filter((r) => r.untrusted).length;
  const title = `分派 ${rows.length} 個項目給 Agent`;
  const { close, ask } = useDirtyClose({ dirty: !busy && body !== "", title, onClose });
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const note = nfc(body);
    const bad = checkTaskBody(note);
    if (bad) {
      setError(bad);
      return;
    }
    if (pick === "") {
      setError("沒有可分派的 Agent");
      return;
    }
    await run(async () => {
      try {
        const r = await api<Dispatched>("/api/tasks/dispatch", { method: "POST", body: { agent: pick, items: dispatchItems(rows), body: note, start } });
        lastAssigned.set(pick);
        const failed = r.results.filter((x) => x.state === "failed");
        const summary = dispatchSummary(r.results);
        onDispatched(dispatchedRows(rows, r.results));
        if (failed.length > 0) setError(`${summary}：${failed.map((x) => `${refText(x.kind === "issue" ? "issue" : "mr", x.project, x.iid)} ${x.note ?? ""}`).join("；")}`);
        else onDone(`已分派給 ${pick}：${summary}`);
      } catch (x) {
        setError(x instanceof ApiError ? x.message : "請求失敗");
      }
    });
  };
  return (
    <>
    <Dialog open title={title} onClose={close}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="dialog-b">
          <ul className="gl-dispatch">
            {rows.map((r) => (
              <li key={rowKey(r)}>
                <span className="mono">
                  <Txt value={refText(r.kind, r.path, r.iid)} />
                </span>{" "}
                <Txt value={r.title} />
                {r.untrusted && <span className="tag warn">不受信任</span>}
              </li>
            ))}
          </ul>
          <SelectField name="agent" label="Agent" value={pick} options={agents.map((a) => ({ value: a, label: a }))} onChange={setAgent} />
          <InlineError error={agentList.error && `讀不到 Agent 清單：${agentList.error}`} onRetry={agentList.reload} />
          {agentList.data !== null && agents.length === 0 && <NoQueueAgent />}
          <Field label="給 Agent 的說明 (每個任務共用，可留空)" error={null}>
            <textarea name="body" rows={4} value={body} onChange={(e) => setBody(e.target.value)} />
          </Field>
          <label className="check">
            <input type="checkbox" checked={start} onChange={(e) => setStart(e.target.checked)} />
            立即開始 (超過 Agent 同時執行數的排隊)
            <InfoTip id="gl-dispatch-help" text="依「設定 → 管理 Agent」的「同時執行的任務」開始，前面的結束後依序開始下一個。不受信任的項目只建立任務，要在任務清單個別確認後開始" label="立即開始的說明" />
          </label>
          {start && untrusted > 0 && <Tip tone="warn" text={`${untrusted} 個不受信任的項目不會自動開始`} />}
          <InlineError error={error} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy} disabled={agents.length === 0}>
            分派
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
    {ask}
    </>
  );
}

// ---------------------------------------------------------------- 詳細

const TAB_LABEL: Record<Tab, string> = { commits: "Commits", pipelines: "Pipelines", changes: "變更", uran: "uran" };
const sections = (kind: GitLabKind): { key: Tab | "overview"; label: string }[] => [{ key: "overview", label: "概要" }, ...TABS[kind].map((key) => ({ key, label: TAB_LABEL[key] }))];
/** 送出失敗的原因是 GitLab 上已有更新 (oberon)：重讀後才能再送 */
const STALE = /(?:changed on GitLab since it was opened|new commits were pushed); reload/;

/** GitLab 還在算能不能 merge 時的自動重讀：間隔與次數 */
const MERGE_POLL_MS = 5000;
const MERGE_POLLS = 6;

/** 由 Issue 建立 MR 後的訊息與它的連結 */
const mrCreatedText = (iid: number) => `已建立分支與 MR !${iid}`;
function mrCreatedLink(notice: string | null, project: number, href: Href): ToastLink | null {
  const iid = /^已建立分支與 MR !([1-9][0-9]*)$/.exec(notice ?? "")?.[1];
  return iid === undefined ? null : { href: href({ page: "gitlab", query: { ...GITLAB_QUERY, item: { kind: "mr", project, iid: Number(iid) } } }), label: `查看 !${iid}` };
}

/** 送出一個更新；成功時顯示 `done` (可由結果組成) 並重讀。`key`：轉圈的按鈕 */
type Send = (body: Record<string, unknown>, done: string | ((r: GitLabUpdated) => string), key?: string) => Promise<boolean>;

type Pending = { title: string; message: string; label: string; danger?: boolean; facts?: readonly Fact[]; body: Record<string, unknown>; done: string };

/**
 * 一個 MR 或 Issue 的詳細：分頁、屬性、操作。概要回來後記下已開啟 (`gitlab.seen`)。
 * `tab`、`onTab`：分頁由網址決定時 (GitLab 頁)；`onGone`：項目不再能在 uran 讀取 (設為機密)
 */
export function GitLabDetail({ r, tab, onTab, onChanged, onGone }: { r: ItemRef; tab?: Tab | undefined; onTab?: (t: Tab | undefined) => void; onChanged?: () => void; onGone: (msg: string) => void }) {
  const href = useHref();
  const api = useHostApi();
  const [own, setOwn] = useState<Tab | undefined>();
  const section = (onTab ? tab : own) ?? "overview";
  const setSection = (s: Tab | "overview") => (onTab ?? setOwn)(s === "overview" ? undefined : s);
  const [page, setPage] = useState(1);
  const ov = useApi<GitLabOverview>(itemPath(r, "overview", page), { keep: true, keepKey: "x" });
  const action = useAction();
  const [confirm, setConfirm] = useState<Pending | null>(null);
  const [dialog, setDialog] = useState<null | "labels" | "people-reviewers" | "people-assignees" | "edit" | "milestone" | "due" | "branch" | "assign">(null);
  const [squash, setSquash] = useState(false);
  const config = useApi<ConfigView>("/api/settings/config");
  const prefix = config.data?.entries.find((x) => x.key === "gitlab.branch_prefix")?.value;
  const bot = config.data?.entries.find((x) => x.key === "gitlab.bot_username")?.value;
  // 討論換頁失敗時 ov.data 為 null：保留這個項目上一次的概要，只在原位顯示錯誤
  const last = useRef<GitLabOverview | null>(null);
  if (ov.data) last.current = ov.data;
  const kept = last.current && sameItem(refOf(last.current), r) ? last.current : null;
  const o = ov.data ?? kept;
  /** 追蹤：清單以外的入口 (總覽、連結) 沒有列的資料，由追蹤清單判斷 */
  const watch = useApi<{ items: GitLabWatchItem[] }>(WATCH_PATH);
  const isWatched = (watch.data?.items ?? []).some((w) => sameItem({ kind: w.kind, project: w.project_id, iid: w.iid }, r));
  /** 按「重新整理」、送出成功後加 1：開著的分頁重讀 */
  const [rev, setRev] = useState(0);
  const panel = useId();
  // 概要回來後、重讀到新的狀態 (新留言、新 commit 等) 後記下 (core 以概要的快取為這次的基準；之後的新動態以這次為準)
  const loaded = o && sameItem(refOf(o), r) ? JSON.stringify([o.updated_at, o.state, o.user_notes_count, o.sha ?? null]) : null;
  useEffect(() => {
    if (loaded === null) return;
    void api("/api/gitlab/seen", { method: "POST", body: { kind: r.kind, project: r.project, iid: r.iid } }).catch(() => undefined);
  }, [loaded, r.kind, r.project, r.iid]);
  useEffect(() => {
    if (o?.squash_on_merge !== undefined) setSquash(o.squash_on_merge);
  }, [o?.squash_on_merge]);
  // GitLab 還在算能不能 merge：每幾秒重讀，數次後停止 (之後可按「重新整理」)
  const pending = o !== null && o !== undefined && mergePending(o) && dialog === null;
  const polls = useRef(0);
  const { reload: readAgain } = ov;
  useEffect(() => {
    if (!pending) {
      if (dialog === null) polls.current = 0;
      return;
    }
    if (ov.loading || polls.current >= MERGE_POLLS) return;
    const id = window.setTimeout(() => {
      polls.current += 1;
      readAgain();
    }, MERGE_POLL_MS);
    return () => window.clearTimeout(id);
  }, [pending, dialog, ov.loading, readAgain]);
  const refresh = () => {
    polls.current = 0;
    ov.reload();
    watch.reload();
    setRev((n) => n + 1);
  };
  const gl: GitLabContext = useMemo(() => ({ base: o ? gitlabBase(o.web_url, o.path) : null, path: o?.path ?? null }), [o]);

  /** 送出中的操作 (只有按下的那顆轉圈，其他停用)；`key` 預設為 action，同一種操作有多個按鈕時另外指定 */
  const [doing, setDoing] = useState<string | null>(null);
  const on = (key: string) => action.busy && doing === key;
  const sendText = useSendText();
  const send: Send = async (body, done, key = String(body.action)) => {
    if (action.busy) return false;
    setDoing(key);
    const gone = body.action === "confidential";
    let result: GitLabUpdated = { ok: true };
    const ok = await action.run(async () => {
      try {
        result = await sendText<GitLabUpdated>("/api/gitlab/update", { kind: r.kind, project: r.project, iid: r.iid, ...body });
      } catch (e) {
        // 內容已過時，或結果不明 (可能已生效)：重讀，看得到現況再決定
        if (e instanceof ApiError && (STALE.test(e.message) || maybeApplied(e.message))) ov.reload();
        throw e;
      }
    }, gone || typeof done !== "string" ? undefined : done);
    const text = typeof done === "string" ? done : done(result);
    if (ok && gone) {
      onChanged?.();
      onGone(text);
    } else if (ok) {
      if (typeof done !== "string") action.setNotice(text);
      ov.reload();
      onChanged?.();
      setRev((n) => n + 1);
    }
    return ok;
  };

  // merge 前的提醒：開這個 MR 或接手它任務的對話、這個 MR 的任務與待核准所屬對話還沒回答的待追認 (都沒有待追認時不讀)
  const confirms = onHost(useConfirmations().list, useHost());
  const uran = useApi<GitLabUranView>(r.kind === "mr" && o?.state === "opened" && unansweredCount(confirms) > 0 ? itemPath(r, "uran") : null);
  useReloadOn(rev, uran.reload);
  // 還沒讀到或讀取失敗 (null)：在按鈕旁與對話框說明
  const waiting = confirms !== null && unansweredCount(confirms) === 0 ? [] : confirms === null || uran.data === null ? null : unansweredOf(confirms, uran.data.tasks.map((t) => t.id), [...uran.data.chats, ...uran.data.approvals.flatMap((a) => (a.chat ? [a.chat] : []))]);

  if (o === null) {
    return ov.error ? <InlineError error={ov.error} onRetry={ov.reload} /> : <Waiting text="讀取 GitLab 中" />;
  }
  const isMr = r.kind === "mr";
  const head = o.sha ?? null;
  const mb = isMr ? mergeBlock(o) : null;
  const open = o.state === "opened";

  return (
    <div className="gl-detail">
      <header className="gl-head">
        <span className={`chip gl-state gl-${o.state}`}>{stateText(o.state)}</span>
        {o.draft && <span className="tag">Draft</span>}
        <h3 className="gl-h">{clean(o.title)}</h3>
        {watch.data && (
          <WatchButton
            r={r}
            watched={isWatched}
            onDone={(msg, err) => {
              if (err) return action.setError(err);
              action.setNotice(msg);
              watch.reload();
              onChanged?.();
            }}
          />
        )}
        <p className="dim">
          <span className="mono">{refText(r.kind, o.path, o.iid)}</span> · <Author name={o.author} untrusted={o.untrusted} /> · <When ts={o.created_at} />
          {isMr && (
            <>
              {" "}
              · <span className="mono">{clean(o.source_branch ?? "")}</span> → <span className="mono">{clean(o.target_branch ?? "")}</span>
            </>
          )}
        </p>
        <div className="tk-actions">
          <a className="btn sm" href={o.web_url} target="_blank" rel="noopener noreferrer">
            在 GitLab 看 <Icon name="external" size={12} />
          </a>
          <Btn className="sm" busy={ov.refreshing} onClick={refresh}>
            <Icon name="refresh" size={12} /> 重新整理
          </Btn>
          <Btn className="sm" onClick={() => setDialog("assign")}>
            <Icon name="bot" size={12} /> 指派給 Agent
          </Btn>
        </div>
      </header>
      <MessageBar error={action.error} notice={action.notice} link={createdLink(action.notice, href) ?? mrCreatedLink(action.notice, r.project, href)} onClose={action.error ? () => action.setError(null) : undefined} />
      {ov.data && <InlineError error={ov.error && `重新讀取失敗，顯示的可能不是最新：${ov.error}`} onRetry={ov.reload} />}
      <TabList label="分頁" items={sections(r.kind)} current={section} onPick={setSection} panel={panel} className="tabs gl-tabs" tabClass={(on) => (on ? "tab on" : "tab")} />
      {/* 變更的 diff 用整個寬度：屬性欄收起 */}
      <div className={section === "changes" ? "gl-body wide" : "gl-body"}>
        <div className="gl-main" role="tabpanel" id={panel} aria-labelledby={tabId(panel, section)}>
          {/* 換分頁時不卸載：打到一半的留言、回覆與展開的討論留著 */}
          <div className="gl-main" hidden={section !== "overview"}>
              {o.description === "" ? <p className="mute">沒有描述</p> : <GitLabMarkdown source={o.description} gl={gl} />}
              {o.description_truncated && <Truncated url={o.web_url} />}
              {isMr && mb && (
                <section className="gl-merge" aria-label="merge">
                  <p>
                    Pipeline：{o.head_pipeline ? <span className={`gl-pl gl-pl-${o.head_pipeline.status}`}>{pipelineText(o.head_pipeline.status)}</span> : <span className="mute">沒有</span>} · 核准 {o.approved_by?.length ?? 0}/
                    {(o.approved_by?.length ?? 0) + (o.approvals_left ?? 0)}
                    {(o.approved_by ?? []).length > 0 && <span className="dim"> ({(o.approved_by ?? []).map((u) => `@${clean(u)}`).join("、")})</span>}
                  </p>
                  <p className={mb.ok ? "c-ok" : "dim"}>{mb.reason}</p>
                  {open && <ConfirmReminder items={waiting} />}
                  {open && waiting === null && <InlineError error={uran.error} onRetry={uran.reload} />}
                  {open && head !== null && (
                    <div className="tk-actions">
                      <Btn
                        className="sm"
                        busy={on("approve")}
                        disabled={action.busy}
                        onClick={() =>
                          setConfirm({ title: "Approve", message: `以 bot 身分 approve ${refText(r.kind, o.path, o.iid)}？`, label: "Approve", facts: [["HEAD", head.slice(0, 12)]], body: { action: "approve", sha: head }, done: "已 approve" })
                        }
                      >
                        Approve
                      </Btn>
                      <Btn className="sm" busy={on("unapprove")} disabled={action.busy} onClick={() => setConfirm({ title: "Unapprove", message: "取消 bot 的核准？", label: "Unapprove", body: { action: "unapprove", sha: head }, done: "已取消核准" })}>
                        Unapprove
                      </Btn>
                      <Btn
                        className="sm"
                        primary
                        busy={on("merge")}
                        disabled={!mb.ok || action.busy}
                        onClick={() =>
                          setConfirm({
                            title: "Merge",
                            message: `Merge ${refText(r.kind, o.path, o.iid)}？`,
                            label: "Merge",
                            danger: true,
                            facts: [
                              ["分支", `${clean(o.source_branch ?? "")} → ${clean(o.target_branch ?? "")}`],
                              ["HEAD", head],
                              ["Pipeline", o.head_pipeline ? pipelineText(o.head_pipeline.status) : "沒有"],
                              ["未解決的討論", String(unresolved(o))],
                              ["衝突", o.has_conflicts ? "有" : "沒有"],
                              ["核准", `${o.approved_by?.length ?? 0} (還需要 ${o.approvals_left ?? 0})`],
                              ["刪除來源分支", o.force_remove_source_branch ? "是 (MR 的設定)" : "否 (MR 的設定)"],
                              ...waitingFacts(waiting),
                            ],
                            body: { action: "merge", sha: head, squash },
                            done: "已 merge",
                          })
                        }
                      >
                        Merge
                      </Btn>
                      <label className="check">
                        <input type="checkbox" checked={squash} onChange={(e) => setSquash(e.target.checked)} />
                        Squash
                      </label>
                    </div>
                  )}
                </section>
              )}
              <Activity r={r} o={o} gl={gl} isMr={isMr} bot={typeof bot === "string" ? bot : null} send={send} busy={action.busy} on={on} askDelete={(id) => setConfirm({ title: "刪除留言", message: "刪除 bot 的這則留言？", label: "刪除", danger: true, body: { action: "delete_note", note_id: id }, done: "已刪除" })} />
              {ov.data === null && <InlineError error={ov.error} onRetry={ov.reload} />}
              {o.next_page !== null && (ov.data !== null || ov.error === null) && (
                <Btn className="sm" busy={ov.loading && page !== o.page} onClick={() => setPage(o.next_page ?? 1)}>
                  下一頁的討論
                </Btn>
              )}
              {page > 1 && (
                <Btn className="sm" onClick={() => setPage(1)}>
                  回到第一頁
                </Btn>
              )}
              <Composer draft={draftKey(r)} onSend={(body, internal) => send(internal ? { action: "comment", body, internal: true } : { action: "comment", body }, "已留言")} busy={on("comment")} locked={action.busy} />
          </div>
          {section === "commits" && <Commits r={r} rev={rev} />}
          {section === "pipelines" && <Pipelines r={r} rev={rev} busy={action.busy} retrying={on("retry_pipeline")} onRetry={(id) => void send({ action: "retry_pipeline", pipeline_id: id }, "已重新執行 pipeline")} />}
          {section === "changes" && <Changes r={r} rev={rev} url={o.web_url} />}
          {section === "uran" && <UranSection r={r} rev={rev} />}
        </div>
        <aside className="gl-side" aria-label="屬性" hidden={section === "changes"}>
          <Attr label="Assignee" onEdit={() => setDialog("people-assignees")}>
            {o.assignees.length === 0 ? <span className="mute">—</span> : o.assignees.map((u) => <div key={u}>@{clean(u)}</div>)}
          </Attr>
          {isMr && (
            <Attr label="Reviewers" onEdit={() => setDialog("people-reviewers")}>
              {(o.reviewers ?? []).length === 0 ? <span className="mute">—</span> : (o.reviewers ?? []).map((u) => <div key={u}>@{clean(u)}</div>)}
            </Attr>
          )}
          <Attr label="Labels" onEdit={() => setDialog("labels")}>
            {o.labels.length === 0 ? <span className="mute">—</span> : o.labels.map((l) => <LabelChip key={l} name={l} />)}
          </Attr>
          <Attr label="Milestone" onEdit={() => setDialog("milestone")}>
            {o.milestone ? clean(o.milestone.title) : <span className="mute">—</span>}
          </Attr>
          {!isMr && (
            <Attr label="到期日" onEdit={() => setDialog("due")}>
              {o.due_date ? clean(o.due_date) : <span className="mute">—</span>}
            </Attr>
          )}
          <div className="gl-side-actions">
            <Btn className="sm" onClick={() => setDialog("edit")}>
              <Icon name="edit" size={12} /> 編輯標題與描述
            </Btn>
            {isMr && open && (
              <Btn className="sm" busy={on("draft")} disabled={action.busy} onClick={() => void send({ action: "draft", draft: !o.draft }, o.draft ? "已標為 Ready" : "已標為 Draft")}>
                {o.draft ? "標為 Ready" : "標為 Draft"}
              </Btn>
            )}
            {o.state !== "merged" && (
              <Btn
                className="sm"
                busy={on("state")}
                disabled={action.busy}
                onClick={() =>
                  setConfirm(
                    open
                      ? { title: "關閉", message: `關閉 ${refText(r.kind, o.path, o.iid)}？`, label: "關閉", danger: true, body: { action: "state", state: "close" }, done: "已關閉" }
                      : { title: "重新開啟", message: `重新開啟 ${refText(r.kind, o.path, o.iid)}？`, label: "重新開啟", body: { action: "state", state: "reopen" }, done: "已重新開啟" },
                  )
                }
              >
                {open ? "關閉" : "重新開啟"}
              </Btn>
            )}
            {!isMr && open && (
              <Btn className="sm" busy={config.initial} disabled={typeof prefix !== "string"} onClick={() => setDialog("branch")}>
                <Icon name="branch" size={12} /> 建立分支與 MR
              </Btn>
            )}
            {!isMr && open && <InlineError error={config.error && `讀不到分支前綴的設定，不能建立分支：${config.error}`} onRetry={config.reload} />}
            {!isMr && (
              <Btn
                className="sm"
                busy={on("confidential")}
                disabled={action.busy}
                onClick={() =>
                  setConfirm({ title: "設為機密", message: "設為機密 (confidential)？", label: "設為機密", danger: true, facts: [["之後", "uran 不再列出、不能在 uran 讀寫"]], body: { action: "confidential", confidential: true }, done: `${refText(r.kind, o.path, o.iid)} 已設為機密` })
                }
              >
                設為機密
              </Btn>
            )}
          </div>
        </aside>
      </div>
      <Confirm
        message={confirm?.message ?? null}
        title={confirm?.title ?? ""}
        confirmLabel={confirm?.label ?? ""}
        danger={confirm?.danger}
        facts={confirm?.facts}
        onCancel={() => setConfirm(null)}
        onConfirm={() => {
          const c = confirm;
          setConfirm(null);
          if (c) void send(c.body, c.done);
        }}
      />
      {dialog === "labels" && <LabelsDialog busy={action.busy} r={r} current={o.labels} onClose={() => setDialog(null)} onSave={(add, remove) => send({ action: "labels", add, remove }, "已更新 label")} />}
      {(dialog === "people-assignees" || dialog === "people-reviewers") && (
        <PeopleDialog
          busy={action.busy}
          title={dialog === "people-reviewers" ? "Reviewers" : "Assignee"}
          current={dialog === "people-reviewers" ? (o.reviewers ?? []) : o.assignees}
          onClose={() => setDialog(null)}
          onSave={(add, remove) => send({ action: dialog === "people-reviewers" ? "reviewers" : "assignees", add, remove }, "已更新")}
        />
      )}
      {dialog === "edit" && <EditDialog busy={action.busy} reading={ov.loading} o={o} at={ov.at} onClose={() => setDialog(null)} onSave={(b) => send({ action: "edit", ...b, updated_at: o.updated_at }, "已更新")} />}
      {dialog === "milestone" && <MilestoneDialog busy={action.busy} project={r.project} current={o.milestone ?? null} onClose={() => setDialog(null)} onSave={(id) => send({ action: "milestone", milestone_id: id }, "已更新 milestone")} />}
      {dialog === "due" && <DueDialog busy={action.busy} current={o.due_date ?? ""} onClose={() => setDialog(null)} onSave={(d) => send({ action: "due_date", due_date: d }, "已更新到期日")} />}
      {dialog === "branch" && typeof prefix === "string" && (
        <BranchDialog busy={action.busy} prefix={prefix} iid={o.iid} title={o.title} onClose={() => setDialog(null)} onSave={(branch, title) => send({ action: "create_mr", branch, title }, (x) => (x.iid ? mrCreatedText(x.iid) : "已建立分支與 MR"))} />
      )}
      {dialog === "assign" && <AssignDialog draft={{ kind: r.kind, project: o.path, projectId: r.project, iid: String(o.iid), agent: "", body: "" }} onClose={() => setDialog(null)} onCreated={(id) => (action.setNotice(createdText(id)), setRev((n) => n + 1), onChanged?.())} onLate={action.setError} />}
    </div>
  );
}

function Truncated({ url }: { url: string }) {
  return (
    <p className="dim">
      內容過長已截斷，
      <a href={url} target="_blank" rel="noopener noreferrer">
        在 GitLab 看 ↗
      </a>
    </p>
  );
}

function Attr({ label, onEdit, children }: { label: string; onEdit: () => void; children: ReactNode }) {
  return (
    <div className="gl-attr">
      <div className="gl-attr-h">
        <span>{label}</span>
        <button type="button" className="lnk" onClick={onEdit}>
          編輯
        </button>
      </div>
      <div>{children}</div>
    </div>
  );
}

/** 行內的文字按鈕；busy 時轉圈並停用 */
function LinkBtn({ className, busy, disabled, onClick, children }: { className?: string; busy: boolean; disabled: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <PlainBtn className={className ? `lnk ${className}` : "lnk"} busy={busy} disabled={disabled} onClick={onClick}>
      {busy && <Spinner size={12} />} {children}
    </PlainBtn>
  );
}

/** 活動：討論串依時間排序；已解決的收合 */
function Activity({ r, o, gl, isMr, bot, send, busy, on, askDelete }: { r: ItemRef; o: GitLabOverview; gl: GitLabContext; isMr: boolean; bot: string | null; send: Send; busy: boolean; on: (key: string) => boolean; askDelete: (id: number) => void }) {
  const [shown, setShown] = useState<ReadonlySet<string>>(new Set());
  const [reply, setReply] = useState<string | null>(null);
  const items: GitLabDiscussion[] = o.discussions;
  const idOf = (d: GitLabDiscussion, i: number) => d.discussion_id ?? `n${i}`;
  const host = useHost();
  const { box } = useRowGuard(items.map(idOf));
  const toggle = (id: string) => {
    const s = new Set(shown);
    if (!s.delete(id)) s.add(id);
    setShown(s);
  };
  return (
    <section className="gl-activity" aria-label="活動" tabIndex={-1} {...box}>
      <h4 className="tk-h">活動</h4>
      {items.length === 0 && <p className="mute">沒有留言</p>}
      {items.map((d, i) => {
        if (d.truncated) return <Truncated key={`t${i}`} url={o.web_url} />;
        const notes = d.notes ?? [];
        const id = idOf(d, i);
        const folded = d.resolved === true && !shown.has(id);
        return (
          <article key={id} className={notes[0]?.system ? "gl-thread gl-system" : "gl-thread"} data-row={id}>
            {d.resolved === true && (
              <button type="button" className="lnk dim" aria-expanded={!folded} onClick={() => toggle(id)} data-row-focus="">
                已解決的討論 ({notes.length} 則)
                <Icon name={folded ? "down" : "up"} size={12} />
              </button>
            )}
            {!folded &&
              notes.map((n) => (
                <div key={n.note_id} className="gl-note">
                  <p className="gl-note-h dim">
                    <Author name={n.author} untrusted={n.untrusted} /> · <When ts={n.created_at} />
                    {n.internal && <span className="tag warn">internal</span>}
                    {n.file && (
                      <span className="mono">
                        {" "}
                        · {clean(n.file)}
                        {n.line != null ? `:${n.line}` : ""}
                      </span>
                    )}
                    {!n.system && isBot(n.author, bot) && (
                      <button type="button" className="lnk gl-del" onClick={() => askDelete(n.note_id)} title="只能刪除 bot 的留言">
                        刪除
                      </button>
                    )}
                  </p>
                  {n.system ? <p className="dim"><Refd text={clean(n.body)} project={gl.path} /></p> : <GitLabMarkdown source={n.body} gl={gl} />}
                  {n.body_truncated && <Truncated url={o.web_url} />}
                </div>
              ))}
            {d.discussion_id && !notes[0]?.system && !folded && (
              <div className="tk-actions">
                <button type="button" className="lnk" aria-expanded={reply === id} onClick={() => setReply(reply === id ? null : id)} data-row-focus="">
                  回覆
                </button>
                {isMr && d.resolvable && (
                  <LinkBtn busy={on(`resolve:${id}`)} disabled={busy} onClick={() => void send({ action: "resolve", discussion_id: d.discussion_id, resolved: !d.resolved }, d.resolved ? "已重新開啟討論" : "已解決討論", `resolve:${id}`)}>
                    {d.resolved ? "重新開啟" : "解決"}
                  </LinkBtn>
                )}
              </div>
            )}
            {reply === id && d.discussion_id && !folded && (
              <Composer
                key={id}
                reply
                draft={draftKey(r, id)}
                onSend={async (body) => {
                  const ok = await send({ action: "comment", body, discussion_id: d.discussion_id }, "已回覆", `reply:${id}`);
                  // 送出期間又打了字時不收起；已改開別串的也不動
                  if (ok && chatDraft(hostKey(host, draftKey(r, id))) === "") setReply((x) => (x === id ? null : x));
                  return ok;
                }}
                busy={on(`reply:${id}`)}
                locked={busy}
              />
            )}
          </article>
        );
      })}
    </section>
  );
}

/** 打到一半的留言 (`thread`：回覆的討論) 的草稿：換項目、換頁再回來還在 (lib/chatDrafts) */
const draftKey = (r: ItemRef, thread = "") => `gitlab ${r.kind} ${r.project} ${r.iid} ${thread}`;

/** 留言 (預覽為 markdown；送出的內容由 core 清洗)。`draft`：草稿的 key；`locked`：有其他操作送出中，先不能送出 */
function Composer({ draft: item, onSend, busy, locked, reply = false }: { draft: string; onSend: (body: string, internal: boolean) => Promise<boolean>; busy: boolean; locked: boolean; reply?: boolean }) {
  // 各台的專案編號會相同
  const draft = hostKey(useHost(), item);
  const [text, onText] = useChatDraft(draft);
  const [error, setError] = useState<string | null>(null);
  // 「internal note」與文字一起保留：換項目再回來、送出失敗還原時不會變成公開留言
  const flag = `${draft}${INTERNAL}`;
  const [mark, setMark] = useChatDraft(flag);
  const internal = mark !== "";
  const setInternal = (v: boolean) => setMark(v ? "1" : "");
  const [preview, setPreview] = useState(false);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (locked || text.trim() === "") return;
    const body = nfc(text);
    const bad = checkNoteBody(body);
    setError(bad);
    if (bad) return;
    // 先清空，等待期間可以接著打；失敗時還原 (同對話的輸入框)
    const restore = takeChatDraft(draft);
    // 重新載入時不留下已送出的那則的勾選 (會套到下一則)
    const done = markSending(flag);
    setPreview(false);
    const sent = await onSend(body, internal);
    if (!sent) restore();
    // 送出後清除勾選 (等待期間又打的字留著原本的勾選)；失敗時還原的文字含 internal 的內容，一定勾回來 (期間登出時文字已清除，不還原)
    const rest = chatDraft(draft) !== "";
    if (sent && !rest) setChatDraft(flag, "");
    if (!sent && internal && rest) setChatDraft(flag, "1");
    // 最後才取消標記：重新載入中斷的送出，上面勾回來的不算使用者新勾的
    done();
  };
  return (
    <form className="gl-compose" onSubmit={(e) => void submit(e)} noValidate>
      {preview ? (
        <GitLabMarkdown source={text} gl={{ base: null, path: null }} />
      ) : (
        <textarea name="comment" rows={reply ? 3 : 5} value={text} aria-label={reply ? "回覆內容" : "留言"} aria-invalid={error ? true : undefined} placeholder={reply ? "回覆" : "留言 (以 bot 身分發出)"} onChange={(e) => onText(e.target.value)} autoFocus={reply} />
      )}
      {error && (
        <span className="field-e" role="alert">
          {error}
        </span>
      )}
      <div className="tk-actions">
        <Btn type="submit" primary busy={busy} disabled={locked || text.trim() === ""}>
          {reply ? "回覆" : "留言"}
        </Btn>
        <Btn className="sm" onClick={() => setPreview(!preview)}>
          {preview ? "編輯" : "預覽"}
        </Btn>
        {!reply && (
          <label className="check">
            <input type="checkbox" checked={internal} onChange={(e) => setInternal(e.target.checked)} />
            internal note
          </label>
        )}
      </div>
    </form>
  );
}

/** 分頁內容的讀取失敗 (可重試)、載入中與沒有資料；有資料時為 null */
function SectionState({ v, n, none }: { v: ApiState<unknown>; n: number; none: string }) {
  if (v.error) return <InlineError error={v.error} onRetry={v.reload} />;
  if (v.data === null) return <Waiting text="讀取中" small />;
  return n === 0 ? <p className="mute">{none}</p> : null;
}

function Commits({ r, rev }: { r: ItemRef; rev: number }) {
  const [page, setPage] = useState(1);
  const v = useApi<{ items: GitLabCommit[]; next_page: number | null }>(itemPath(r, "commits", page), { keep: true });
  useReloadOn(rev, v.reload);
  const items = v.data?.items ?? [];
  return (
    <>
      <SectionState v={v} n={items.length} none="沒有 commit" />
      <ul className="gl-rows">
        {items.map((c) => (
          <li key={c.sha}>
            <a className="mono" href={c.web_url} target="_blank" rel="noopener noreferrer">
              {c.sha.slice(0, 8)}
            </a>{" "}
            {clean(c.title)} <span className="dim">· {clean(c.author)} · <When ts={c.created_at} /></span>
          </li>
        ))}
      </ul>
      <PageBtns page={page} next={v.data?.next_page ?? null} onPage={setPage} />
    </>
  );
}

function PageBtns({ page, next, onPage }: { page: number; next: number | null; onPage: (p: number) => void }) {
  if (page === 1 && next === null) return null;
  return (
    <div className="gl-pager">
      <Btn className="sm" disabled={page <= 1} onClick={() => onPage(page - 1)}>
        上一頁
      </Btn>
      <Btn className="sm" disabled={next === null} onClick={() => onPage(next ?? page)}>
        下一頁
      </Btn>
    </div>
  );
}

function Pipelines({ r, rev, busy, retrying, onRetry }: { r: ItemRef; rev: number; busy: boolean; retrying: boolean; onRetry: (id: number) => void }) {
  const v = useApi<{ items: GitLabPipeline[]; jobs: GitLabJob[]; jobs_more: boolean; jobs_error?: string }>(itemPath(r, "pipelines"));
  useReloadOn(rev, v.reload);
  const items = v.data?.items ?? [];
  return (
    <>
      <SectionState v={v} n={items.length} none="沒有 pipeline" />
      <ul className="gl-rows">
        {items.map((p, i) => (
          <li key={p.id}>
            <span className={`gl-pl gl-pl-${p.status}`}>{pipelineText(p.status)}</span>{" "}
            <a href={p.web_url} target="_blank" rel="noopener noreferrer">
              #{p.id}
            </a>{" "}
            <span className="mono dim">{(p.sha ?? "").slice(0, 8)}</span> <When ts={p.created_at} />
            {p.fork && <span className="tag">在 fork 執行</span>}
            {i === 0 && !p.fork && (
              <LinkBtn className="gl-retry" busy={retrying} disabled={busy} onClick={() => onRetry(p.id)}>
                重新執行
              </LinkBtn>
            )}
          </li>
        ))}
      </ul>
      <InlineError error={v.data?.jobs_error ?? null} onRetry={v.reload} />
      {(v.data?.jobs ?? []).length > 0 && (
        <table className="grid">
          <thead>
            <tr>
              <th>Stage</th>
              <th>Job</th>
              <th>狀態</th>
            </tr>
          </thead>
          <tbody>
            {(v.data?.jobs ?? []).map((j) => (
              <tr key={j.id}>
                <td>{clean(j.stage)}</td>
                <td>
                  <a href={j.web_url} target="_blank" rel="noopener noreferrer">
                    {clean(j.name)}
                  </a>
                </td>
                <td>
                  <span className={`gl-pl gl-pl-${j.status}`}>{pipelineText(j.status)}</span>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {v.data?.jobs_more && items[0] && (
        <p className="dim">
          只列出前 100 個 job，
          <a href={items[0].web_url} target="_blank" rel="noopener noreferrer">
            在 GitLab 看全部 ↗
          </a>
        </p>
      )}
    </>
  );
}

/** 每個檔案的 diff：大檔案 (GitLab 收合或截斷) 預設收合；`url`：MR 的網址 */
function Changes({ r, rev, url }: { r: ItemRef; rev: number; url: string }) {
  const [page, setPage] = useState(1);
  const v = useApi<{ items: GitLabChange[]; next_page: number | null }>(itemPath(r, "changes", page), { keep: true });
  useReloadOn(rev, v.reload);
  const items = v.data?.items ?? [];
  return (
    <>
      <SectionState v={v} n={items.length} none="沒有變更" />
      {items.map((c) => {
        const empty = emptyDiff(c);
        return (
        <details key={`${c.old_path}>${c.new_path}`} className="gl-file" open={!c.collapsed && !c.truncated}>
          <summary className="mono">
            {c.new_file ? "新增 " : c.deleted_file ? "刪除 " : c.renamed_file ? `${clean(c.old_path)} → ` : ""}
            {clean(c.new_path)}
            {c.truncated && <span className="tag warn">已截斷</span>}
          </summary>
          {empty !== null || c.truncated ? (
            <p className="dim">
              {empty ?? "內容過長已截斷"}
              {url !== "" && (
                <>
                  ，
                  <a href={`${url}/diffs`} target="_blank" rel="noopener noreferrer">
                    在 GitLab 看 ↗
                  </a>
                </>
              )}
            </p>
          ) : null}
          {empty === null && (
            <pre className="pre gl-diff">
              {c.diff.split("\n").map((l, i) => (
                <span key={i} className={l.startsWith("+") ? "d-add" : l.startsWith("-") ? "d-del" : l.startsWith("@@") ? "d-hunk" : undefined}>
                  {l}
                  {"\n"}
                </span>
              ))}
            </pre>
          )}
        </details>
        );
      })}
      <PageBtns page={page} next={v.data?.next_page ?? null} onPage={setPage} />
    </>
  );
}

function UranSection({ r, rev }: { r: ItemRef; rev: number }) {
  const href = useHref();
  const phase = useTaskPhase();
  const v = useApi<GitLabUranView>(itemPath(r, "uran"));
  useReloadOn(rev, v.reload);
  if (v.error) return <InlineError error={v.error} onRetry={v.reload} />;
  const d = v.data;
  if (d === null) return <Waiting text="讀取中" small />;
  return (
    <>
      <h4 className="tk-h">任務</h4>
      {d.tasks.length === 0 && <p className="mute">沒有任務</p>}
      <ul className="gl-rows">
        {d.tasks.map((t) => {
          const l = phaseLabel(t.status, phase(t));
          const agent = t.agent ?? t.assignee;
          return (
            <li key={t.id}>
              <a href={href({ page: "tasks", id: t.id })}>#{t.id}</a> <Dot tone={l.tone}>{l.text}</Dot> {clean(t.title)}
              {agent && <span className="dim"> · {clean(agent)}</span>}
            </li>
          );
        })}
      </ul>
      <h4 className="tk-h">待核准</h4>
      {d.approvals.length === 0 && <p className="mute">沒有</p>}
      <ul className="gl-rows">
        {d.approvals.map((a) => (
          <li key={a.id}>
            <a href={href({ page: "approvals", filter: { ...APPROVAL_QUERY, q: `#${a.id}` } })}>#{a.id}</a> {clean(actionLabel(a.action))} <span className="dim">{clean(approvalLine(a))}</span>
          </li>
        ))}
      </ul>
    </>
  );
}

// ---------------------------------------------------------------- 對話框

/** 一次最多改幾個 label (伺服器的上限) */
const MAX_LABEL_CHANGES = 20;

/** label：只能選專案已有的 (以搜尋縮小，最多 200 個) */
function LabelsDialog({ busy, r, current, onClose, onSave }: { r: ItemRef; current: string[]; busy: boolean; onClose: () => void; onSave: (add: string[], remove: string[]) => Promise<boolean> }) {
  const [q, setQ] = useState("");
  const [picked, setPicked] = useState<Set<string>>(new Set(current));
  // 打字停 300 ms 才查 (與其他讀取共用每分鐘的上限)
  const t = useDebounced(q.trim(), 300);
  const v = useApi<{ items: GitLabLabel[]; more: boolean }>(itemPath(r, "labels", 1, Array.from(t).length <= MAX_SEARCH ? t : ""), { keep: true });
  const add = [...picked].filter((l) => !current.includes(l));
  const remove = current.filter((l) => !picked.has(l));
  const changes = add.length + remove.length;
  const toggle = (n: string) => {
    const s = new Set(picked);
    if (s.has(n)) s.delete(n);
    else s.add(n);
    setPicked(s);
  };
  const shown = v.data?.items ?? [];
  return (
    <Dialog open title="Labels" onClose={onClose}>
      <div className="dialog-b">
        <SearchBox value={q} onChange={setQ} placeholder="搜尋 label" />
        <InlineError error={v.error} onRetry={v.reload} />
        {v.initial && <Waiting text="讀取 label 中" small />}
        <ul className="gl-pick">
          {current
            .filter((l) => !shown.some((x) => x.name === l))
            .map((l) => (
              <li key={l}>
                <label className="check">
                  <input type="checkbox" checked={picked.has(l)} onChange={() => toggle(l)} />
                  <LabelChip name={l} />
                </label>
              </li>
            ))}
          {shown.map((l) => (
            <li key={l.name}>
              <label className="check" title={clean(l.description)}>
                <input type="checkbox" checked={picked.has(l.name)} onChange={() => toggle(l.name)} />
                <LabelChip name={l.name} />
              </label>
            </li>
          ))}
        </ul>
        {v.data !== null && !v.loading && shown.length === 0 && <p className="mute">{t === "" ? "這個專案沒有 label" : "沒有符合的 label"}</p>}
        {v.data?.more && <p className="dim">還有更多 label，以搜尋縮小</p>}
        {changes > MAX_LABEL_CHANGES && <InlineError error={`一次最多改 ${MAX_LABEL_CHANGES} 個 (目前 ${changes} 個)`} />}
      </div>
      <div className="dialog-f">
        <Btn
          primary
          busy={busy}
          disabled={changes === 0 || changes > MAX_LABEL_CHANGES}
          onClick={() =>
            void onSave(add, remove).then((ok) => {
              if (ok) onClose();
            })
          }
        >
          儲存
        </Btn>
        <Btn onClick={onClose}>取消</Btn>
      </div>
    </Dialog>
  );
}

const USER_RE = /^[A-Za-z0-9_][A-Za-z0-9_.-]{0,254}$/;

/** 編輯項目的一個屬性：Enter 送出，成功才關閉。`dirty`：改過內容，關閉與換頁前先問 */
function EditForm({ title, label = "儲存", wide, busy, disabled, dirty = false, onSave, onClose, children }: { title: string; label?: string; wide?: boolean; busy: boolean; disabled: boolean; dirty?: boolean; onSave: () => Promise<boolean>; onClose: () => void; children: ReactNode }) {
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!busy && !disabled) void onSave().then((ok) => ok && onClose());
  };
  const { close, ask } = useDirtyClose({ dirty, title, onClose });
  return (
    <>
    <Dialog open wide={wide} title={title} onClose={close}>
      <form onSubmit={submit} noValidate>
        <div className="dialog-b">{children}</div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy} disabled={disabled}>
            {label}
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
    {ask}
    </>
  );
}

function PeopleDialog({ busy, title, current, onClose, onSave }: { busy: boolean; title: string; current: string[]; onClose: () => void; onSave: (add: string[], remove: string[]) => Promise<boolean> }) {
  const [text, setText] = useState(current.join(", "));
  const names = [...new Set(text.split(/[\s,]+/).map((x) => x.replace(/^@/, "")).filter((x) => x !== ""))];
  const bad = names.filter((n) => !USER_RE.test(n));
  const add = names.filter((n) => !current.includes(n));
  const remove = current.filter((n) => !names.includes(n));
  const n = add.length + remove.length;
  return (
    <EditForm title={title} busy={busy} disabled={bad.length > 0 || n === 0 || n > 10} dirty={text !== current.join(", ")} onSave={() => onSave(add, remove)} onClose={onClose}>
      <Field label="GitLab username (以逗號或空白分隔)" error={bad.length > 0 ? `不合格：${bad.map(clean).join("、")}` : n > 10 ? "一次最多改 10 個" : null}>
        <input name="people" className="mono" value={text} onChange={(e) => setText(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
      </Field>
    </EditForm>
  );
}

const EDIT_LABEL = { title: "標題", description: "描述" };

/** 草稿逐欄對照 GitLab 的內容：開啟之後別處改了標題或描述才要處理衝突，其他更新 (例如留言) 重讀後可直接儲存 */
function EditDialog({ busy, reading, o, at, onClose, onSave }: { busy: boolean; reading: boolean; o: GitLabOverview; at: number; onClose: () => void; onSave: (b: { title?: string; description?: string }) => Promise<boolean> }) {
  const form = useServerDraft({ title: o.title, description: o.description }, at, false);
  const { title, description: desc } = form.draft;
  const [clash, setClash] = useState<Clash[]>([]);
  const body: { title?: string; description?: string } = {};
  if (title !== o.title) body.title = nfc(title);
  if (desc !== o.description) body.description = nfc(desc);
  // 沒有改的不送，也不檢查 (GitLab 上原本的內容可能不合 uran 的規則)
  const titleBad = body.title === undefined ? null : checkGitlabTitle(body.title);
  const descBad = body.description === undefined ? null : checkNoteBody(body.description);
  const save = async () => {
    if (form.conflicts.length === 0) return onSave(body);
    setClash(form.conflicts.map((k) => ({ label: EDIT_LABEL[k], theirs: o[k], mine: form.draft[k] })));
    return false;
  };
  return (
    <>
    <EditForm title="編輯標題與描述" wide busy={busy} disabled={reading || Object.keys(body).length === 0 || (body.description !== undefined && o.description_truncated === true) || titleBad !== null || descBad !== null} dirty={form.dirty} onSave={save} onClose={onClose}>
      {o.description_truncated && <InlineError error="描述過長已截斷，這裡只能改標題：描述在 GitLab 編輯" />}
      {o.description_stripped && !o.description_truncated && <InlineError error="描述含看不見的字元 (例如組合 emoji)，這裡已移除：儲存描述後 GitLab 上也會消失" />}
      <Field label="標題" error={titleBad}>
        <input name="title" value={title} maxLength={255} onChange={(e) => form.edit({ title: e.target.value })} />
      </Field>
      <Field label="描述" error={descBad}>
        <textarea name="description" rows={12} value={desc} readOnly={o.description_truncated} onChange={(e) => form.edit({ description: e.target.value })} />
      </Field>
      {form.conflicts.length > 0 && <StaleNote what={form.conflicts.map((k) => EDIT_LABEL[k]).join("、")} onReset={form.reset} />}
    </EditForm>
    <ClashConfirm
      rows={clash}
      onCancel={() => setClash([])}
      onConfirm={() => {
        setClash([]);
        void onSave(body).then((ok) => ok && onClose());
      }}
    />
    </>
  );
}

/** milestone：從專案 (含上層群組) 進行中的選一個；目前的不在清單上 (已關閉、讀不到) 時仍列出 */
function MilestoneDialog({ busy, project, current: now, onClose, onSave }: { busy: boolean; project: number; current: GitLabMilestone | null; onClose: () => void; onSave: (id: number | null) => Promise<boolean> }) {
  const [q, setQ] = useState("");
  /** `null`：無；`undefined`：還沒改 */
  const [picked, setPicked] = useState<number | null | undefined>(undefined);
  /** 選到的標題：換搜尋字後不在清單上也列出 */
  const [title, setTitle] = useState("");
  const t = useDebounced(q.trim(), 300);
  const v = useApi<GitLabMilestonesView>(milestonesPath(project, Array.from(t).length <= MAX_SEARCH ? t : ""), { keep: true });
  const shown = v.data?.items ?? [];
  const current = now === null ? null : (now.id ?? undefined);
  const value = picked === undefined ? current : picked;
  const missing = (id: number | null | undefined) => typeof id === "number" && !shown.some((m) => m.id === id);
  const rows: { id: number | null; title: string; note: string }[] = [
    { id: null, title: "無", note: "" },
    ...(now !== null && missing(current) ? [{ id: current as number, title: clean(now.title), note: "目前" }] : []),
    ...(picked !== current && missing(picked) ? [{ id: picked as number, title, note: "" }] : []),
    ...shown.map((m) => ({ id: m.id, title: clean(m.title), note: [m.id === current ? "目前" : "", m.group ? "群組" : ""].filter((x) => x !== "").join("、") })),
  ];
  return (
    <Dialog open title="Milestone" onClose={onClose}>
      <div className="dialog-b">
        <SearchBox value={q} onChange={setQ} placeholder="搜尋 milestone" />
        <InlineError error={v.error} onRetry={v.reload} />
        {v.initial && <Waiting text="讀取 milestone 中" small />}
        <ul className="gl-pick">
          {rows.map((m) => (
            <li key={m.id ?? "none"}>
              <label className="check">
                <input
                  type="radio"
                  name="milestone"
                  checked={value === m.id}
                  onChange={() => {
                    setPicked(m.id);
                    setTitle(m.title);
                  }}
                />
                {m.title}
                {m.note !== "" && <span className="dim">{m.note}</span>}
              </label>
            </li>
          ))}
        </ul>
        {v.data !== null && !v.loading && shown.length === 0 && <p className="mute">{t === "" ? "這個專案沒有進行中的 milestone" : "沒有符合的 milestone"}</p>}
        {v.data?.more && <p className="dim">還有更多 milestone，以搜尋縮小</p>}
      </div>
      <div className="dialog-f">
        <Btn
          primary
          busy={busy}
          disabled={picked === undefined || picked === current}
          onClick={() => {
            if (picked !== undefined) void onSave(picked).then((ok) => ok && onClose());
          }}
        >
          儲存
        </Btn>
        <Btn onClick={onClose}>取消</Btn>
      </div>
    </Dialog>
  );
}

function DueDialog({ busy, current, onClose, onSave }: { busy: boolean; current: string; onClose: () => void; onSave: (d: string | null) => Promise<boolean> }) {
  const [v, setV] = useState(current);
  const ok = v === "" || /^\d{4}-\d{2}-\d{2}$/.test(v);
  return (
    <EditForm title="到期日" busy={busy} disabled={!ok || v === current} onSave={() => onSave(v === "" ? null : v)} onClose={onClose}>
      <Field label="日期 (空白為移除)">
        <input name="due" type="date" value={v} onChange={(e) => setV(e.target.value)} />
      </Field>
    </EditForm>
  );
}

function BranchDialog({ busy, prefix, iid, title, onClose, onSave }: { busy: boolean; prefix: string; iid: number; title: string; onClose: () => void; onSave: (branch: string, title: string) => Promise<boolean> }) {
  const [first] = useState({ branch: defaultBranch(prefix, iid, title), title: `Draft: ${title}`.slice(0, 255) });
  const [branch, setBranch] = useState(first.branch);
  const [mrTitle, setMrTitle] = useState(first.title);
  const branchBad = checkBranch(branch, prefix);
  const titleBad = checkGitlabTitle(nfc(mrTitle));
  return (
    <EditForm title="由 Issue 建立分支與 MR" label="建立" busy={busy} disabled={branchBad !== null || titleBad !== null} dirty={branch !== first.branch || mrTitle !== first.title} onSave={() => onSave(branch, nfc(mrTitle))} onClose={onClose}>
      <Field label={`分支 (以 ${clean(prefix)} 開頭)`} error={branchBad}>
        <input name="branch" className="mono" value={branch} maxLength={255} onChange={(e) => setBranch(e.target.value)} spellCheck={false} autoCapitalize="none" />
      </Field>
      <Field label="MR 標題" error={titleBad}>
        <input name="title" value={mrTitle} maxLength={255} onChange={(e) => setMrTitle(e.target.value)} />
      </Field>
    </EditForm>
  );
}

/** 指派給 Agent：沿用「由 MR 或 Issue 建立任務」；讀取 Agent 清單時也先開啟 */
export function AssignDialog({ draft, onClose, onCreated, onLate }: { draft: MrDraft; onClose: () => void; onCreated: (id: number) => void; onLate: (msg: string) => void }) {
  const agentList = useApi<AgentView[]>("/api/agents");
  const agents = agentList.data ? queueNames(agentList.data) : null;
  return <MrDialog initial={draft} agents={agents} agentsError={agentList.error} onAgentsRetry={agentList.reload} onClose={onClose} onCreated={onCreated} onLate={onLate} assign />;
}

/** 一列的新動態 (我的 GitLab、追蹤) */
export function NewsTag({ news }: { news: GitLabRow["news"] }) {
  const t = newsText(news);
  return t === "" ? null : <span className="chip run gl-news">{t}</span>;
}
