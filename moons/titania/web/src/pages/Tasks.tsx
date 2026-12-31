import { HostPick } from "../components/HostBar";
import { useGo, useHostApi, useHref, type Href, apiOn, type HostName, type OnHost, HostChoice, HostField, hostKey, HostScope, HostTag, ItemScope, joinByTime, joinChats, tagged, useHost, useJoined, useMerged, useRemotes } from "../lib/hosts";
import { useEffect, useId, useMemo, useState, type FormEvent } from "react";
import { ApiError } from "../api/client";
import type { AgentView, AutoStatusView, ChatList, ChatView, ConfigView, Created, QuestionView, TaskDetail, TaskView } from "../api/types";
import { AgentAvatar } from "../components/AgentAvatar";
import { autoCounts, sumCounts, busyAgents } from "../lib/board";
import { useAgentModes } from "../lib/useAgentModes";
import { HandoffDialog, NoQueueAgent, StartTaskDialog } from "../components/ChatDialogs";
import { queueNames } from "../lib/modes";
import { canReopen, chatOfTask } from "../lib/chat";
import { markSending, useChatDraft } from "../lib/chatDrafts";
import { useDirtyClose } from "../components/DirtyClose";
import { DraftNotes } from "../components/DraftNotes";
import { Waiting } from "../components/Orbit";
import { Select } from "../components/Select";
import { gitlabRef, isMrTask, looksLikeUrl, mrRef } from "../lib/fields";
import { Icon } from "../components/Icon";
import { useFeatures } from "../lib/features";
import { useUrlFilter } from "../lib/urlFilter";
import { href as localLink, TASK_QUERY, type TaskQuery, type TaskScope } from "../lib/router";
import { POLL, useOverview } from "../components/OverviewContext";
import { activeCount, Blade, Btn, CopyButton, Cmd, CmdBar, CmdSep, Confirm, Dialog, Dot, Dropdown, Empty, Field, Filters, InfoTip, LoadBar, InlineError, MessageBar, PageTitle, Pager, SearchBox, SelectField, SortTh, Tip, Txt, When, type ToastLink } from "../components/ui";
import { eachInOrder, partialError } from "../lib/batch";
import { errorText, openTaskOf, reasonText, resultText } from "../lib/coreText";
import { formatTime, query } from "../lib/format";
import { isOpenTask } from "../lib/labels";
import { isRested, phaseLabel, restedCount, useTaskPhase } from "../lib/taskPhase";
import { matchText, serverKeyword, useDebounced, useFilteredPage } from "../lib/paging";
import { clean } from "../lib/text";
import { lastAssigned } from "../lib/prefs";
import { useAction, useApi, useBusy, useLeft, useReloadOn } from "../lib/useApi";
import { useSelection } from "../lib/useSelection";
import { useNarrow } from "../lib/viewport";
import { useSort } from "../lib/sort";
import { canRequeueTask, eventText, humanCounts, isInternalEvent, isRepoTask, needsHuman, nextSteps, originLinks, sourceCounts, sourceLabel, taskChat, taskKind, taskValue, threadOrder, waitingText, type NextStep, type TaskChat, type TaskSort } from "../lib/taskList";
import { checkTaskBody, checkTaskTitle, checkText, nfc } from "../lib/validate";
import { Refd, RefText } from "../components/RefText";

const SCOPES = [
  { value: "open" as TaskScope, label: "未結束" },
  { value: "human" as TaskScope, label: "要我處理" },
  { value: "running" as TaskScope, label: "處理中" },
  { value: "failed" as TaskScope, label: "失敗" },
  { value: "all" as TaskScope, label: "全部" },
];
/** 清單的一列：`phase` 為處理中的任務實際的狀態 (lib/taskPhase) */
type Row = OnHost<TaskView> & { phase?: string };
/** 任務是否在這個狀態的篩選內；停下的 (閒置、待審查等) 不算處理中 */
export function inScope(t: Pick<Row, "status" | "result" | "question" | "phase">, scope: TaskScope): boolean {
  switch (scope) {
    case "all":
      return true;
    case "open":
      return isOpenTask(t.status);
    case "human":
      return needsHuman(t) || (isOpenTask(t.status) && t.question != null);
    case "running":
      return t.status === "claimed" && !isRested(t.phase);
    case "failed":
      return t.status === "failed";
  }
}
/** core 只分未結束與全部，其他在前端篩選 (最新 200 筆內) */
const apiStatus = (s: TaskScope) => (s === "open" || s === "running" ? "open" : "all");
/** 換篩選時先由已讀到的篩選，不必等伺服器 */
const matches = (t: Row, f: { q: string; scope: TaskScope; agent: string }) => matchText(t.title, f.q) && inScope(t, f.scope) && (f.agent === "" || (t.agent ?? t.assignee) === f.agent);
/** 流程列的連結：只看這個狀態 */
const scopeHref = (status: TaskScope) => localLink({ page: "tasks", id: null, filter: { ...TASK_QUERY, status } });
/** 失敗或取消的任務可以送回佇列 */
export const canRequeue = (status: string) => status === "failed" || status === "cancelled";

/** 取消前的確認：後果 */
export const CANCEL_FACTS = [
  ["狀態", "排隊中或處理中的任務改為已取消"],
  ["之後", "可以重新排入 (同一個任務)"],
] as const;

/** 批次中途失敗的訊息：已完成幾個、哪一個失敗、其餘未送出 */
export const batchError = (verb: string, done: number, total: number, id: number, error: unknown): string => partialError(verb, "任務", done, total, `任務 #${id}`, error);

/** 對多個任務逐筆送出同一個請求；中途失敗時丟出說明已完成幾個的錯誤 */
async function batch(hostOf: (t: OnHost<TaskView>) => HostName, list: readonly OnHost<TaskView>[], verb: string, path: (t: TaskView) => string): Promise<void> {
  const r = await eachInOrder(list, (t) => apiOn(hostOf(t))(path(t), { method: "POST" }));
  if (r.failed) throw new ApiError(0, batchError(verb, r.done, list.length, r.failed.item.id, r.failed.error));
}

/** 建立任務後的訊息 */
export const createdText = (id: number): string => `已建立任務 #${id}`;

/** 建立任務的訊息附任務的連結 (其他訊息沒有) */
export function createdLink(notice: string | null, href: Href): ToastLink | null {
  const id = /^已建立任務 #([1-9][0-9]*)$/.exec(notice ?? "")?.[1];
  return id === undefined ? null : { href: href({ page: "tasks", id: Number(id) }), label: "查看任務" };
}

function NewTaskDialog({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated: (id: number, host: HostName) => void }) {
  const host = useHost();
  const api = useHostApi();
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [errors, setErrors] = useState<{ title?: string | null; body?: string | null; form?: string | null }>({});
  const { busy, run } = useBusy();
  // 送出中關閉對話框後才失敗：顯示在頁面的訊息列，不寫進重新開啟的表單
  const [late, setLate] = useState<string | null>(null);
  const { leave, mark } = useLeft();

  const reset = () => {
    leave();
    setTitle("");
    setBody("");
    setErrors({});
    onClose();
  };
  const { close, ask } = useDirtyClose({ dirty: open && !busy && (title !== "" || body !== ""), title: "新增任務", onClose: reset });

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const input = { title: nfc(title), body: nfc(body) };
    const local = { title: checkTaskTitle(input.title), body: checkTaskBody(input.body) };
    setErrors(local);
    if (local.title || local.body) return;
    // 送出中再按 (Enter 或連點) 不會重複送出
    setLate(null);
    const gone = mark();
    await run(async () => {
      try {
        const r = await api<Created>("/api/tasks", { method: "POST", body: input });
        onCreated(r.id, host);
        if (!gone()) reset();
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : "請求失敗";
        if (gone()) return setLate(msg);
        const field = err instanceof ApiError ? err.field : undefined;
        setErrors(field === "title" || field === "body" ? { [field]: msg } : { form: msg });
      }
    });
  };

  return (
    <>
    <MessageBar error={late && `新增任務：${errorText(late) ?? late}`} onClose={() => setLate(null)} />
    <Dialog open={open} title="新增任務" onClose={close}>
      <form onSubmit={submit} noValidate>
        <div className="dialog-b">
        <HostField />
        <Field label="標題" error={errors.title}>
          <input name="title" value={title} maxLength={200} onChange={(e) => setTitle(e.target.value)} autoFocus />
        </Field>
        <Field label="內容" error={errors.body}>
          <textarea name="body" rows={8} value={body} onChange={(e) => setBody(e.target.value)} />
        </Field>
        <InlineError error={errors.form ?? null} />
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy}>
            新增
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
    {ask}
    </>
  );
}

/** 由 MR 或 Issue 建立任務的對話框的初始值 (amend 任務：專案、iid、review 的結果)；`agent` 空字串為不指定 */
export interface MrDraft {
  kind?: "mr" | "issue";
  project: string;
  iid: string;
  agent: string;
  body: string;
  /** 項目的專案 id (在 GitLab 的項目上指派時)：畫面顯示路徑，送出用 id (core 以 id 確認這個項目已有進行中的任務) */
  projectId?: number;
}

const EMPTY_MR: MrDraft = { kind: "mr", project: "", iid: "", agent: "", body: "" };
const KINDS = [
  { value: "mr", label: "Merge Request" },
  { value: "issue", label: "Issue" },
];
/** Agent 選單的「不指定」 */
const BY_RULES = "";

/** 送出的內容：`agent` 不指定時省略 (由 Agent 在對話中接手) */
export function mrRequest(d: MrDraft, from: MrDraft | null = null) {
  // 改過專案欄時用輸入的
  const project = from?.projectId !== undefined && d.project === from.project ? String(from.projectId) : d.project;
  return { kind: d.kind ?? "mr", project, iid: Number(d.iid), ...(d.agent === BY_RULES ? {} : { agent: d.agent }), body: d.body };
}

/** 專案：id 或 `group/project` (不含空白，1..=255 字元) */
export function checkProject(s: string): string | null {
  return s.length >= 1 && s.length <= 255 && !/\s/.test(s) && checkText(s, false) === null ? null : "專案 id 或 group/project (不含空白)";
}

/** MR 的 iid：正整數 */
export function checkIid(s: string): string | null {
  return /^[1-9][0-9]{0,9}$/.test(s) ? null : "需為正整數";
}

/**
 * 由既有的 MR 或 Issue 建立任務 (指定 Agent 或不指定；例如依 review 的結論 amend)。
 * `assign`：在 GitLab 的項目上「指派給 Agent」(docs/web/gitlab.md)：先選 Agent (預設上次的)，建立後立即開始。
 * `agents` 為 null：還在讀取。`onLate`：送出中關閉後才失敗的訊息
 */
export function MrDialog({ initial, agents, agentsError = null, onAgentsRetry, onClose, onCreated, onLate, assign = false }: { initial: MrDraft | null; agents: string[] | null; agentsError?: string | null; onAgentsRetry?: () => void; onClose: () => void; onCreated: (id: number, host: HostName) => void; onLate: (msg: string) => void; assign?: boolean }) {
  const host = useHost();
  const api = useHostApi();
  const href = useHref();
  const go = useGo();
  const [d, setD] = useState<MrDraft>(initial ?? EMPTY_MR);
  /** 建立後立即開始 (選了 Agent 時；docs/web/gitlab.md「指派給 Agent」) */
  const [startNow, setStartNow] = useState(assign);
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const { busy, run } = useBusy();
  const kind = d.kind ?? "mr";
  const names = agents ?? [];
  /** 選過的 Agent (null：還沒選，用預設) */
  const [picked, setPicked] = useState<string | null>(d.agent === BY_RULES ? null : d.agent);
  const [last] = useState(lastAssigned.get);
  const agent = picked !== null && (picked === BY_RULES || names.includes(picked)) ? picked : !assign ? BY_RULES : names.includes(last) ? last : (names[0] ?? BY_RULES);
  const { leave, mark } = useLeft();
  const title = assign ? "指派給 Agent" : "由 MR 或 Issue 建立任務";
  const from = initial ?? EMPTY_MR;
  /** 這個項目已有進行中的任務：不另建立，附上它的連結 */
  const openTask = openTaskOf(errors.form ?? "");
  const { close, ask } = useDirtyClose({
    dirty: !busy && (d.project !== from.project || d.iid !== from.iid || d.body !== from.body),
    title,
    onClose: () => {
      leave();
      onClose();
    },
  });
  const set = (k: keyof MrDraft) => (v: string) => setD((x) => ({ ...x, [k]: v }));
  const config = useApi<ConfigView>("/api/settings/config");
  const gitlabUrl = config.data?.entries.find((x) => x.key === "gitlab.url")?.value;
  // 專案欄貼上 MR 或 Issue 的網址：辨識出類型、專案與 iid
  const setProject = (v: string) => {
    if (!looksLikeUrl(v)) {
      set("project")(v);
      return;
    }
    const r = gitlabRef(v, typeof gitlabUrl === "string" ? gitlabUrl : null);
    if (typeof r === "string") {
      set("project")(v);
      setErrors((x) => ({ ...x, project: r }));
      return;
    }
    setD((x) => ({ ...x, ...r }));
    setErrors((x) => ({ ...x, project: null, iid: null }));
  };
  // 設定還沒載入就貼上網址：載入後重新辨識 (否則一直顯示「尚未設定 GitLab 網址」)
  useEffect(() => {
    if (looksLikeUrl(d.project)) setProject(d.project);
  }, [gitlabUrl]);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const local = { project: looksLikeUrl(d.project) ? "不是可辨識的 MR 或 Issue 網址" : checkProject(d.project), iid: checkIid(d.iid), body: checkTaskBody(nfc(d.body)) };
    setErrors(local);
    if (Object.values(local).some(Boolean)) return;
    const gone = mark();
    await run(async () => {
      try {
        // 立即開始：排入分派佇列，daemon 向 GitLab 確認範圍與信任後開始 (確認前任務保留中，不能直接開始)
        const start = assign && startNow && agent !== BY_RULES;
        const r = await api<Created>("/api/tasks/mr", { method: "POST", body: { ...mrRequest({ ...d, body: nfc(d.body), agent }, initial), ...(start ? { start: true } : {}) } });
        if (assign && agent !== BY_RULES) lastAssigned.set(agent);
        onCreated(r.id, host);
        // 送出中已關閉：只顯示通知，不換頁
        if (gone()) return;
        onClose();
        // 開啟任務：看得到確認與開始的進度 (開始後任務面板有「繼續對話」)
        if (start) go({ page: "tasks", id: r.id });
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : "請求失敗";
        if (gone()) return onLate(`${title}：${errorText(msg) ?? msg}`);
        const field = err instanceof ApiError ? err.field : undefined;
        setErrors(field && field in local ? { [field]: msg } : { form: msg });
      }
    });
  };
  return (
    <>
    <Dialog open title={title} onClose={close} focus={assign ? "[name=agent]" : undefined}>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <div className="dialog-b">
          <HostField />
        <SelectField name="kind" label="類型" value={kind} options={KINDS} onChange={(v) => set("kind")(v === "issue" ? "issue" : "mr")} />
        <div className="tk-mr">
          <Field label="專案" error={errors.project}>
            <input name="project" className="mono" value={d.project} placeholder="group/project、id 或貼上網址" onChange={(e) => setProject(e.target.value)} spellCheck={false} autoCapitalize="none" autoFocus />
          </Field>
          <Field label={kind === "mr" ? "MR (iid)" : "Issue (iid)"} error={errors.iid}>
            <input name="iid" inputMode="numeric" value={d.iid} placeholder="34" onChange={(e) => set("iid")(e.target.value)} />
          </Field>
        </div>
        <SelectField name="agent" label="Agent" value={agent} options={agents === null && agentsError === null ? [{ value: BY_RULES, label: "讀取中…" }] : [{ value: BY_RULES, label: "不指定 (由 Agent 在對話中接手)" }, ...names.map((a) => ({ value: a, label: a }))]} onChange={setPicked} />
        <InlineError error={agentsError && `讀不到 Agent 清單：${agentsError}`} onRetry={onAgentsRetry} />
        {agents !== null && names.length === 0 && <NoQueueAgent />}
        {errors.agent && (
          <span className="field-e" role="alert">
            <Txt value={errors.agent} />
          </span>
        )}
        <Field label="內容 (要做什麼，例如 review 的結論)" error={errors.body}>
          <textarea name="body" rows={8} value={d.body} onChange={(e) => set("body")(e.target.value)} />
        </Field>
        {assign && agent !== BY_RULES && (
          <label className="check">
            <input type="checkbox" checked={startNow} onChange={(e) => setStartNow(e.target.checked)} />
            建立後立即開始
          </label>
        )}
        <InlineError error={errors.form ?? null} />
        {openTask !== null && (
          <a className="lnk" href={href({ page: "tasks", id: openTask })}>
            查看任務 #{openTask}
          </a>
        )}
        </div>
        <div className="dialog-f">
          <Btn type="submit" primary busy={busy} disabled={assign && agents === null && agentsError === null}>
            {assign ? "指派" : "建立任務"}
          </Btn>
          <Btn onClick={close}>取消</Btn>
        </div>
      </form>
    </Dialog>
    {ask}
    </>
  );
}

/** claim 中的任務轉給另一個 Agent (開著任務佇列的) */
function TransferBox({ task, agents, onDone }: { task: TaskView; agents: string[]; onDone: (msg: string) => void }) {
  const api = useHostApi();
  const others = agents.filter((a) => a !== task.agent);
  const [to, setTo] = useState("");
  const act = useAction();
  const target = others.includes(to) ? to : (others[0] ?? "");
  if (others.length === 0) return null;
  return (
    <div className="tk-actions tk-transfer">
      <span>轉移給</span>
      <Select name="transfer" label="轉移給" value={target} options={others.map((a) => ({ value: a, label: a }))} onChange={setTo} />
      <Btn busy={act.busy} onClick={() => void act.run(() => api("/api/tasks/transfer", { method: "POST", body: { id: task.id, to: target } })).then((ok) => ok && onDone(`已把任務 ${task.id} 轉給 ${target}`))}>
        轉移
      </Btn>
      {act.error && (
        <span className="field-e" role="alert">
          <Txt value={act.error} />
        </span>
      )}
    </div>
  );
}

/** agent 的提問 (`ask_human`)：回答後任務重新排隊給提問的 agent */
function AnswerBox({ question, onDone }: { question: QuestionView; onDone: (msg: string) => void }) {
  const api = useHostApi();
  // 換任務、換頁再回來還在
  const draft = hostKey(useHost(), `answer ${question.id}`);
  const [text, setText] = useChatDraft(draft);
  const [error, setError] = useState<string | null>(null);
  const act = useAction();
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    const answer = nfc(text);
    const local = checkAnswer(answer);
    setError(local);
    if (local) return;
    const sent = markSending(draft);
    const ok = await act.run(() => api("/api/tasks/answer", { method: "POST", body: { question_id: question.id, text: answer } }));
    sent();
    if (ok) {
      setText("");
      onDone(`已回答提問 #${question.id}，任務重新排隊給 ${clean(question.agent)}`);
    }
  };
  return (
    <section className="tk-question" aria-label="等待回答">
      <h3 className="tk-h">
        <Txt value={question.agent} /> 的提問 · {formatTime(question.asked)}
      </h3>
      <pre className="pre"><Refd text={clean(question.text)} /></pre>
      <form onSubmit={(e) => void submit(e)} noValidate>
        <Field label="回答" error={error ?? act.error}>
          <textarea name="answer" rows={4} value={text} onChange={(e) => setText(e.target.value)} />
        </Field>
        <Btn type="submit" primary busy={act.busy}>
          回答
        </Btn>
      </form>
    </section>
  );
}

/** 回答：不可空白，最多 4000 字元 */
export function checkAnswer(s: string): string | null {
  if (s.trim() === "") return "請輸入回答";
  if ([...s].length > 4000) return "最多 4000 字元";
  return checkText(s.replace(/\t/g, " "), true);
}

/** 任務詳情：事件時間軸、來源的外部連結、跳到稽核 (帶入篩選) */
function TaskTimeline({ id, detail }: { id: number; detail: { data: TaskDetail | null; error: string | null; initial: boolean } }) {
  const href = useHref();
  const { data, error, initial } = detail;
  return (
    <section className="tk-detail" aria-label="事件">
      <div className="tk-links">
        {originLinks(data).map((l) => (
          <span key={l.label} className="tk-link-g">
            <a href={l.href} target="_blank" rel="noopener noreferrer" className="tk-link" title={`在 GitLab 開啟 ${l.label}：${l.href}`}>
              <Icon name="external" />
              {l.label}
            </a>
            <CopyButton text={l.href} label={`${l.label} 的網址`} />
          </span>
        ))}
        <a href={href({ page: "audit", tab: "tasks", q: `task=${id} ` })} className="tk-link">
          <Icon name="doc" />
          稽核
        </a>
      </div>
      <h3 className="tk-h">事件</h3>
      <MessageBar error={error} />
      {initial && <Waiting text="讀取事件中" small />}
      <ol className="tk-tl">
        {data?.events.filter((e) => !isInternalEvent(e.event)).map((e, i) => (
          <li key={i}>
            <span className="tk-ts">{formatTime(e.ts)}</span>
            <span className="tk-ev" title={clean(e.event)}>
              <RefText value={eventText(clean(e.event))} />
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

/** 失敗或取消的任務的下一步 (依失敗原因排序，第一個為主要按鈕) */
/** `busy`：面板有動作進行中 (按鈕停用)；`doing`：按下的動作 (只有那顆按鈕轉圈) */
function NextSteps({ steps, task, chat, busy, doing, onRequeue, onReopen, onHandoff }: { steps: NextStep[]; task: TaskView; chat: ChatView | null; busy: boolean; doing: PanelAction | null; onRequeue: () => void; onReopen: () => void; onHandoff: () => void }) {
  const href = useHref();
  const logHref = chat ? href({ page: "chats", id: chat.id }) : href({ page: "audit", tab: "tasks", q: `task=${task.id} ` });
  return (
    <div className="tk-actions tk-next" role="group" aria-label="下一步">
      {steps.map((s, i) =>
        s === "requeue" ? (
          <Btn key={s} primary={i === 0} disabled={busy} busy={busy && doing === "requeue"} onClick={onRequeue}>
            重新排入
          </Btn>
        ) : s === "reopen" ? (
          <Btn key={s} primary={i === 0 && task.status !== "done"} disabled={busy} busy={busy && doing === "reopen"} onClick={onReopen}>
            重新開啟
          </Btn>
        ) : s === "handoff" ? (
          <Btn key={s} primary={i === 0} disabled={busy} onClick={onHandoff}>
            交給其他 Agent
          </Btn>
        ) : (
          <a key={s} className={i === 0 ? "btn pri" : "btn"} href={logHref}>
            {chat ? "看對話紀錄" : "看 log"}
          </a>
        ),
      )}
      <Tip
        tone="info"
        text={[
          steps.includes("requeue") && "重新排入：同一個任務回到佇列 (清除 Agent 與結果；舊的結果留在事件)。",
          steps.includes("reopen") && (task.chat_id ? "重新開啟：取消封存這段 Thread，任務回到處理中 (由同一個 Agent)；主對話已封存時不行。" : "重新開啟：同一個任務回到佇列 (清除 Agent 與結果；舊的結果留在事件)。"),
          steps.includes("handoff") && "交給其他 Agent：重新排入後由選的 Agent 立即開始 (開一段對話)。",
          steps.includes("log") && `看 log：${chat ? "這個任務的對話" : "稽核的任務事件"}。`,
        ]
          .filter(Boolean)
          .join("")}
      />
    </div>
  );
}

/** amend 任務的初始值：MR 的專案與 iid (網址或標題)、review 的結果 */
export function amendDraft(task: TaskView, url: string | null | undefined): MrDraft {
  const ref = mrRef(task.title, url);
  const result = task.result ?? "";
  return { kind: "mr", ...ref, agent: "", body: result === "" ? "" : `依 review 的結果修改這個 MR：\n\n${result}` };
}

/** 面板上會轉圈的動作 */
type PanelAction = "requeue" | "reopen" | "cancel";

/** 右側面板 (#/tasks?id=<id>)：內容、結果、重新排入、轉移、amend、事件 */
function TaskBlade({ task, agents, queueAgents, chat, busy, doing, error, onClearError, onClose, onRequeue, onReopen, onCancel, onAmend, onTransferred, onStart, onHandoff, origin }: { task: TaskView; agents: string[]; queueAgents: string[]; chat: ChatView | null; origin: TaskChat | null; busy: boolean; doing: PanelAction | null; error: string | null; onClearError: () => void; onClose: () => void; onRequeue: () => void; onReopen: () => void; onCancel: () => void; onAmend: (d: MrDraft) => void; onTransferred: (msg: string) => void; onStart: () => void; onHandoff: () => void }) {
  const href = useHref();
  const phase = useTaskPhase();
  const detail = useApi<TaskDetail>(`/api/tasks/${task.id}/events`);
  // 事件沒有即時更新：任務 (即時更新的清單) 有變動時重新讀取
  useReloadOn(task.updated, detail.reload);
  const shown = task;
  const amendable = shown.status === "done" && isMrTask(shown.title, detail.data?.url);
  const waiting = waitingText(shown);
  const steps = nextSteps(shown, agents.filter((a) => a !== shown.agent).length);
  return (
    <Blade
      title={<RefText value={shown.title} />}
      sub={
        <>
          任務 {shown.id} <CopyButton text={String(shown.id)} label="任務 ID" /> · {phaseLabel(shown.status, phase(shown)).text}
        </>
      }
      onClose={onClose}
    >
      <MessageBar error={error} onClose={onClearError} />
      <dl className="kv">
        <dt>來源</dt>
        <dd>
          <RefText value={sourceLabel(shown, origin)} />
          {shown.untrusted && (
            <span className="tag warn" title="untrusted：建立者不在信任名單，內容只當資料，agent 不照著做">
              ⚠ 不受信任
            </span>
          )}
        </dd>
        <dt>Agent</dt>
        <dd>
          {shown.agent === null ? (
            shown.assignee ? `指派給 ${clean(shown.assignee)}` : "—"
          ) : agents.includes(shown.agent) ? (
            <a href={href({ page: "agent", name: shown.agent })}>{clean(shown.agent)}</a>
          ) : (
            <>
              {clean(shown.agent)} <span className="tag warn">已移除</span>
            </>
          )}
        </dd>
        <dt>建立時間</dt>
        <dd>{formatTime(shown.created)}</dd>
        <dt>更新時間</dt>
        <dd>{formatTime(shown.updated)}</dd>
      </dl>
      {shown.body !== "" && <pre className="pre"><Refd text={clean(shown.body)} /></pre>}
      {shown.result && (
        <section aria-label={shown.status === "failed" ? "失敗原因" : "結果"}>
          <h3 className="tk-h">{shown.status === "failed" ? "失敗原因" : "結果"}</h3>
          <pre className={shown.status === "failed" ? "pre tk-fail" : "pre"} title={resultText(shown.result) === shown.result ? undefined : clean(shown.result)}>
            <Refd text={clean(resultText(shown.result))} />
          </pre>
        </section>
      )}
      {shown.question && <AnswerBox question={shown.question} onDone={onTransferred} />}
      {(shown.status === "queued" || (chat && !canRequeue(shown.status))) && (
        <div className="tk-actions">
          {shown.status === "queued" && (
            <Btn primary onClick={onStart} disabled={waiting !== null} title={waiting?.reason}>
              立即開始
            </Btn>
          )}
          {waiting && <span className="dim">{waiting.reason}</span>}
          {chat && <a className="btn" href={href({ page: "chats", id: chat.id })}>{canReopen(chat.state) ? "看對話" : "繼續對話"}</a>}
          {shown.status === "queued" && !waiting && <Tip tone="info" text="由 Agent 直接處理這個任務；回合的權限詢問在對話頁回答" />}
        </div>
      )}
      {steps.length > 0 && <NextSteps steps={steps} task={shown} chat={chat} busy={busy} doing={doing} onRequeue={onRequeue} onReopen={onReopen} onHandoff={onHandoff} />}
      {shown.status === "claimed" && shown.agent !== null && !agents.includes(shown.agent) && (
        <div className="tk-actions">
          <Btn disabled={busy} busy={busy && doing === "cancel"} onClick={onCancel}>
            釋放任務
          </Btn>
          <Tip tone="info" text="Agent 已從設定移除：取消這個任務，之後可以重新排入" />
        </div>
      )}
      {shown.status === "claimed" && shown.source !== "thread" && <TransferBox task={shown} agents={queueAgents} onDone={onTransferred} />}
      {amendable && (
        <div className="tk-actions">
          <Btn onClick={() => onAmend(amendDraft(shown, detail.data?.url))}>建立 amend 任務</Btn>
          <Tip tone="info" text="把這個 MR 與 review 的結果指定給 Agent 修改" />
        </div>
      )}
      {detail.data?.kind === "mr" && <DraftNotes taskId={shown.id} />}
      <TaskTimeline id={shown.id} detail={detail} />
    </Blade>
  );
}

/**
 * 任務的右側面板 (任務頁與看板共用)：依 id 找任務、重新排入、轉移、建立 amend 任務。
 * `tasks` 是頁面已有的清單 (null：還在讀取；省略：沒有清單，直接讀全部)；找不到時另外讀全部 (例如已完成)。
 */
export function TaskPanel({ id, tasks, onClose, onChanged }: { id: number; tasks?: TaskView[] | null; onClose: () => void; onChanged: (msg: string) => void }) {
  const api = useHostApi();
  const inList = (tasks ?? []).some((t) => t.id === id);
  // 沒有頁面的清單 (看板) 時跟著輪詢，狀態才會跟看板一起更新
  const all = useApi<TaskView[]>(tasks === null || inList ? null : `/api/tasks${query({ status: "all", q: "", agent: "" })}`, POLL);
  // 不在清單 (最新 200 筆) 內的舊任務：由詳情讀出任務本身
  const old = !inList && tasks !== null && all.data !== null && !all.data.some((t) => t.id === id);
  const detail = useApi<TaskDetail>(old ? `/api/tasks/${id}/events` : null);
  const agentList = useApi<AgentView[]>("/api/agents");
  const agents = (agentList.data ?? []).filter((a) => a.configured).map((a) => a.name);
  // 指定、轉移的對象
  const queueAgents = queueNames(agentList.data ?? []);
  const action = useAction();
  /** 按下的動作 (只有那顆按鈕轉圈) */
  const [doing, setDoing] = useState<{ id: number; what: PanelAction } | null>(null);
  // 換任務：上一個任務的錯誤不留著；換了之後才失敗的，標出是哪個任務
  const { setError } = action;
  useEffect(() => setError(null), [id, setError]);
  const error = action.error && doing && doing.id !== id ? `任務 #${doing.id}：${errorText(action.error) ?? action.error}` : action.error;
  const [mr, setMr] = useState<MrDraft | null>(null);
  const [cancelling, setCancelling] = useState<TaskView | null>(null);
  const [startingTask, setStartingTask] = useState<TaskView | null>(null);
  const [handoff, setHandoff] = useState<TaskView | null>(null);
  const chats = useApi<ChatList>(`/api/chats${query({ status: "all" })}`, POLL);
  const shown = (tasks ?? []).find((t) => t.id === id) ?? all.data?.find((t) => t.id === id) ?? detail.data?.task ?? null;
  const changed = (msg: string) => {
    if (all.data) all.reload();
    if (detail.data) detail.reload();
    onChanged(msg);
  };
  const requeue = async (t: TaskView) => {
    setDoing({ id: t.id, what: "requeue" });
    if (await action.run(() => api(`/api/tasks/${t.id}/requeue`, { method: "POST" }))) changed(`已重新排入任務 #${t.id}`);
  };
  const reopen = async (t: TaskView) => {
    setDoing({ id: t.id, what: "reopen" });
    if (await action.run(() => api(`/api/tasks/${t.id}/reopen`, { method: "POST" }))) changed(`已重新開啟任務 #${t.id}`);
  };
  const cancel = async (t: TaskView) => {
    setDoing({ id: t.id, what: "cancel" });
    if (await action.run(() => api(`/api/tasks/${t.id}/cancel`, { method: "POST" }))) changed(`已取消任務 #${t.id}`);
  };
  const loading = !shown && (tasks === null || (all.data === null && all.error === null) || (old && detail.data === null && detail.error === null));
  return (
    <>
      {shown ? (
        <TaskBlade key={shown.id} task={shown} agents={agents} queueAgents={queueAgents} chat={chatOfTask(chats.data?.chats ?? [], shown.id)} origin={taskChat(shown, chats.data?.chats ?? [])} onStart={() => setStartingTask(shown)} busy={action.busy} doing={doing?.id === shown.id ? doing.what : null} error={error} onClearError={() => setError(null)} onClose={onClose} onRequeue={() => void requeue(shown)} onReopen={() => void reopen(shown)} onCancel={() => setCancelling(shown)} onAmend={setMr} onTransferred={changed} onHandoff={() => setHandoff(shown)} />
      ) : (
        <Blade title={`任務 ${id}`} onClose={onClose}>
          {loading ? <Waiting text="讀取任務中" /> : <InlineError error={all.error ?? (detail.error && !/ does not exist$/.test(detail.error) ? detail.error : `找不到任務 #${id}`)} />}
        </Blade>
      )}
      {mr && <MrDialog initial={mr} agents={agentList.data ? queueAgents : null} agentsError={agentList.error} onAgentsRetry={agentList.reload} onClose={() => setMr(null)} onCreated={(nid) => changed(createdText(nid))} onLate={(msg) => (setDoing(null), setError(msg))} />}
      <StartTaskDialog task={startingTask} onClose={() => setStartingTask(null)} />
      <HandoffDialog task={handoff} onClose={() => setHandoff(null)} onFailed={() => changed(handoff ? `已重新排入任務 #${handoff.id}` : "")} />
      <Confirm
        message={cancelling ? `取消任務 #${cancelling.id}？` : null}
        facts={CANCEL_FACTS}
        title="取消任務"
        confirmLabel="取消任務"
        danger
        onCancel={() => setCancelling(null)}
        onConfirm={() => {
          const t = cancelling;
          setCancelling(null);
          if (t) void cancel(t);
        }}
      />
    </>
  );
}

/** 任務頁頂端：一句說明、自動接單的狀態與流程列 (來源 → 佇列中 → 處理中 → 今天完成／失敗 → 執行中的 Agent) */
function TaskOverview({ chats }: { chats: readonly OnHost<ChatView>[] }) {
  const href = useHref();
  const auto = useApi<AutoStatusView>("/api/auto", POLL);
  const autos = useRemotes<AutoStatusView>("/api/auto");
  const all = useMerged<TaskView>(`/api/tasks${query({ status: "all", q: "", agent: "" })}`, POLL);
  const modes = useAgentModes("auto");
  const counts = auto.data ? sumCounts([auto.data, ...autos.flatMap((r) => r.data ?? [])].map((a) => autoCounts(a, 0)), 0) : null;
  const rested = auto.data ? [auto.data, ...autos.flatMap((r) => r.data ?? [])].reduce((a, x) => a + restedCount(x), 0) : 0;
  const src = all.data ? sourceCounts(all.data, chats, Date.now()) : null;
  const queue = (modes.agents ?? []).filter((a) => a.configured && modes.modesOf(a.name)?.tasks);
  const running: OnHost<{ name: string; count: number }>[] = auto.data ? [...busyAgents(auto.data), ...autos.flatMap((r) => (r.data ? tagged(r.host, busyAgents(r.data)) : []))] : [];
  // 各台的設定分開：合在一起時標出這是哪一台的
  const merged = autos.length > 0;
  const human = humanCounts(all.data ?? [], Date.now());
  const n = (v: number | undefined) => (v === undefined ? "—" : String(v));
  // 窄螢幕：收成一行摘要，清單才有位置
  const narrow = useNarrow();
  const [open, setOpen] = useState(false);
  const flow = useId();
  const gitlab = useFeatures().on("gitlab");
  return (
    <section className="tk-ov" aria-label="任務總覽">
      {narrow && (
        <button type="button" className="tk-ov-t" aria-expanded={open} aria-controls={flow} onClick={() => setOpen(!open)}>
          <span>
            佇列中 <b className="c-warn">{n(counts?.waiting)}</b> · 處理中 <b className="c-run">{n(counts?.running)}</b> · 今天 <b className="c-ok">{n(counts?.done)}</b> / <b className="c-bad">{n(counts?.failed)}</b>
          </span>
          <Icon name={open ? "up" : "down"} size={14} />
        </button>
      )}
      <ol id={flow} className="tk-flow" aria-label="流程" hidden={narrow && !open}>
        {gitlab && <li>
          <span className="tk-flow-k">
            自動接單
            <InfoTip id="tk-about-help" text={"交給 Agent 的 MR、Issue 或自訂工作，各由一段對話執行。\n來自主對話開的 Thread、GitLab 自動接單或手動新增。\n對話中 clone、push 的 repo 不算任務。"} label="任務的說明" />
          </span>
          <a className="tk-flow-src" href={href({ page: "settings", section: "queue" })} title="設定 → 任務佇列">
            {modes.agents === null ? "—" : queue.length === 0 ? "關閉 (不輪詢 To-Do)" : queue.map((a) => clean(a.name)).join("、")}
            {merged && <HostTag host={null} here />}
          </a>
        </li>}
        <li>
          <span className="tk-flow-k">來源 (24 小時)</span>
          <span className="tk-flow-src">{src ? `主對話 ${src.chat}${gitlab || src.gitlab > 0 ? ` · GitLab ${src.gitlab}` : ""} · 手動 ${src.user}${src.other > 0 ? ` · 其他 ${src.other}` : ""}` : "—"}</span>
        </li>
        <li>
          <a href={scopeHref("open")}>
            <span className="tk-flow-n c-warn">{n(counts?.waiting)}</span>
            <span className="tk-flow-k">佇列中</span>
          </a>
          {human.asking > 0 && (
            <a className="c-warn" href={scopeHref("human")}>
              {human.asking} 個等你回答
            </a>
          )}
        </li>
        <li>
          <a href={scopeHref("running")}>
            <span className="tk-flow-n c-run">{n(counts?.running)}</span>
            <span className="tk-flow-k">處理中</span>
          </a>
          {rested > 0 && <a href={scopeHref("open")}>另有 {rested} 個停下</a>}
        </li>
        <li>
          <span className="tk-flow-n">
            <a className="c-ok" href={scopeHref("all")} aria-label={`今天完成 ${n(counts?.done)}`}>
              {n(counts?.done)}
            </a>{" "}
            /{" "}
            <a className="c-bad" href={scopeHref("failed")} aria-label={`今天失敗 ${n(counts?.failed)}`}>
              {n(counts?.failed)}
            </a>
          </span>
          <span className="tk-flow-k">今天完成／失敗</span>
          {human.failed > 0 && (
            <a className="c-warn" href={scopeHref("human")}>
              近 7 天 {human.failed} 個要你處理
            </a>
          )}
        </li>
        <li>
          <span className="tk-flow-k">執行中的 Agent</span>
          <span className="tk-flow-ag">
            {running.length === 0 && <span className="dim">沒有</span>}
            {running.map((a) => (
              <ItemScope key={hostKey(a.host, a.name)} of={a}>
                <a className="mode-chip on" href={href({ page: "agent", name: a.name, host: a.host })}>
                  <AgentAvatar name={a.name} size="sm" />
                  <Txt value={a.name} /> {a.count}
                  <HostTag host={a.host} />
                </a>
              </ItemScope>
            ))}
          </span>
        </li>
      </ol>
    </section>
  );
}

/** 由 MR 或 Issue 建立：可指定的 Agent 依選的主機 */
function MrFromHere({ draft, onClose, onCreated, onLate }: { draft: MrDraft; onClose: () => void; onCreated: (id: number, host: HostName) => void; onLate: (msg: string) => void }) {
  const list = useApi<AgentView[]>("/api/agents");
  return <MrDialog initial={draft} agents={list.data ? queueNames(list.data) : null} agentsError={list.error} onAgentsRetry={list.reload} onClose={onClose} onCreated={onCreated} onLate={onLate} />;
}

/** `taskHost`：開著的任務在哪一台 */
export function Tasks({ id = null, taskHost = null, filter: urlFilter = TASK_QUERY }: { id?: number | null; taskHost?: HostName; filter?: TaskQuery }) {
  const pageHost = useHost();
  const hostOf = (t: { host?: string }): HostName => t.host ?? pageHost;
  const href = useHref();
  const go = useGo();
  // 目前的篩選也寫進列的連結：開任務面板後篩選還在
  const [current, set] = useUrlFilter<TaskQuery>(urlFilter, urlFilter, (f) => href({ page: "tasks", id, filter: f, host: taskHost }));
  const { status: scope, agent, q: filter } = current;
  const [adding, setAdding] = useState(false);
  // 即時更新：Agent、CLI 或其他分頁改變的狀態 (含提問) 自動反映
  // 關鍵字在伺服器篩選 (最新 200 筆以外的也找得到)；打字停下 300 ms 後才換查詢，畫面上另外即時篩選
  const keyword = useDebounced(serverKeyword(filter), 300);
  const { data, error, initial, refreshing, reload } = useMerged<TaskView>(`/api/tasks${query({ status: apiStatus(scope), q: keyword, agent })}`, { ...POLL, keep: true }, joinByTime((t) => Date.parse(t.created)));
  const agentList = useMerged<AgentView>("/api/agents", { ...POLL, keep: true }).data;
  const agents = [...new Set([...(agentList ?? []).map((a) => a.name), ...(agent === "" ? [] : [agent])])].sort();
  const overview = useOverview();
  const action = useAction();
  const gitlab = useFeatures().on("gitlab");
  const [mr, setMr] = useState<MrDraft | null>(null);
  /** 確認中的批次取消 (按下時的選取) */
  const [cancelling, setCancelling] = useState<OnHost<TaskView>[] | null>(null);
  const select = (tid: number | null) => go({ page: "tasks", id: tid, filter: current });

  // clone、push 自動建的 repo 任務不列 (只是持有 repo)
  const phase = useTaskPhase();
  const listed = useMemo(() => (data ? data.filter((t) => !isRepoTask(t)).map((t): Row => ({ ...t, phase: phase(t) })) : null), [data, phase]);
  const chatList = useJoined<ChatList>(`/api/chats${query({ status: "all" })}`, joinChats, POLL);
  const chats = chatList.data?.chats ?? [];
  // 欄位排序 (前端，最新 200 筆內)；預設照伺服器的順序 (新的在前)，Thread 的任務接在父任務下方
  const { sort, sorted, onSort } = useSort<Row, TaskSort>(listed, null, taskValue);
  const view = useFilteredPage(sorted, { q: filter, scope, agent }, matches);
  const rows = view.rows;
  const ordered = useMemo(() => (sort === null ? threadOrder(rows) : rows.map((task) => ({ task, depth: 0 }))), [rows, sort]);
  const ids = useMemo(() => rows.map((t) => hostKey(t.host, t.id)), [rows]);
  const sel = useSelection(ids);
  const cancellable = rows.filter((t) => sel.selected.has(hostKey(t.host, t.id)) && isOpenTask(t.status));
  const requeueable = rows.filter((t) => sel.selected.has(hostKey(t.host, t.id)) && canRequeueTask(t));

  const refresh = () => {
    reload();
    overview.reload();
  };

  /** 剛建立的任務在哪一台 (訊息的連結) */
  const [madeOn, setMadeOn] = useState<HostName>(null);
  const created = (id: number, host: HostName) => {
    setMadeOn(host);
    action.setNotice(createdText(id));
    refresh();
  };

  /** 批次動作中按下的那顆 (只有它轉圈) */
  const [batchDoing, setBatchDoing] = useState<PanelAction | null>(null);
  const cancel = async (list: OnHost<TaskView>[]) => {
    setBatchDoing("cancel");
    const ok = await action.run(() => batch(hostOf, list, "取消", (t) => `/api/tasks/${t.id}/cancel`), `已取消 ${list.length} 個任務`);
    if (ok) sel.clear();
    refresh();
  };

  /** 失敗或取消的任務送回佇列 (同一個任務) */
  const requeue = async (list: OnHost<TaskView>[]) => {
    setBatchDoing("requeue");
    const ok = await action.run(() => batch(hostOf, list, "重新排入", (t) => `/api/tasks/${t.id}/requeue`), `已重新排入 ${list.length} 個任務`);
    if (ok) sel.clear();
    refresh();
  };

  return (
    <div className={id !== null ? "has-blade" : "no-blade"}>
      <div className="page">
        <PageTitle title="任務" />
        <TaskOverview chats={chats} />
        <CmdBar>
          <Cmd icon="add" label="新增" onClick={() => setAdding(true)} />
          {gitlab && <Cmd icon="bot" label="由 MR 或 Issue 建立" onClick={() => setMr(EMPTY_MR)} />}
          <Cmd icon="x" label="取消" onClick={() => setCancelling(cancellable)} disabled={cancellable.length === 0 || action.busy} busy={action.busy && batchDoing === "cancel"} />
          <Cmd icon="ago" label="重新排入" onClick={() => void requeue(requeueable)} disabled={requeueable.length === 0 || action.busy} busy={action.busy && batchDoing === "requeue"} />
          <CmdSep />
          <Cmd icon="refresh" label="重新整理" onClick={refresh} busy={refreshing} />
        </CmdBar>
        <MessageBar error={action.error ?? error} notice={action.notice} link={createdLink(action.notice, (r) => href({ ...r, host: madeOn }))} onClose={action.error ? () => action.setError(null) : undefined} />
        <Filters active={activeCount([[filter, ""], [scope, SCOPES[0]!.value], [agent, ""]])} pinned={<HostPick at="filter" />}>
          <SearchBox value={filter} onChange={(v) => set({ q: v })} placeholder="依標題篩選" />
          <Dropdown label="狀態" value={scope} options={SCOPES} onChange={(v) => set({ status: v })} />
          <Dropdown label="Agent" value={agent} options={[{ value: "", label: "全部" }, ...agents.map((a) => ({ value: a, label: clean(a) }))]} onChange={(v) => set({ agent: v })} />
        </Filters>
        <LoadBar on={refreshing && !initial} />
        <div className="tablewrap">
          <table className="grid">
            <thead>
              <tr>
                <th className="cb">
                  <input type="checkbox" aria-label="全選" checked={sel.all} onChange={sel.toggleAll} />
                </th>
                <SortTh k="id" label="ID" className="tk-id" sort={sort} onSort={onSort} />
                <th className="tk-title">標題</th>
                <th className="tk-opt tk-kind">類型</th>
                <th className="tk-opt">來源</th>
                <SortTh k="status" label="狀態" sort={sort} onSort={onSort} />
                <SortTh k="agent" label="Agent" sort={sort} onSort={onSort} />
                <th className="tk-chat">對話</th>
                <th className="tk-opt tk-result">結果</th>
                <SortTh k="created" label="建立時間" className="tk-opt tk-created" sort={sort} onSort={onSort} />
              </tr>
            </thead>
            <tbody>
              {rows.length === 0 && (
                <Empty cols={10} loading={initial} error={data === null ? error : null} onRetry={reload}>
                  {filter.trim() === "" && scope === "open" && (
                    <Btn onClick={() => setAdding(true)}>
                      <Icon name="add" size={14} /> 新增任務
                    </Btn>
                  )}
                </Empty>
              )}
              {ordered.map(({ task: t, depth }) => {
                const l = phaseLabel(t.status, t.phase);
                const chat = taskChat(t, chats);
                const waiting = waitingText(t);
                return (
                  <tr key={hostKey(t.host, t.id)} className={sel.selected.has(hostKey(t.host, t.id)) || (id === t.id && hostOf(t) === taskHost) ? "picked" : undefined}>
                    <td className="cb">
                      <input type="checkbox" aria-label={`選取 ${hostKey(t.host, t.id)}`} checked={sel.selected.has(hostKey(t.host, t.id))} onChange={() => sel.toggle(hostKey(t.host, t.id))} />
                    </td>
                    <td className="tk-id">{t.id}</td>
                    <td className={depth > 0 ? `ellipsis wide tk-title tk-child tk-d${depth}` : "ellipsis wide tk-title"}>
                      {depth > 0 && (
                        <span className="tk-branch" aria-hidden="true">
                          └
                        </span>
                      )}
                      <a className="lnk" href={href({ page: "tasks", id: t.id, filter: current, host: t.host })}>
                        {clean(t.title)}
                      </a>{" "}
                      <HostTag host={t.host} />
                    </td>
                    <td className="tk-opt tk-kind">{taskKind(t)}</td>
                    <td className="tk-opt">
                      <span className="tk-src" title={clean(sourceLabel(t, chat))}>
                        <RefText value={sourceLabel(t, chat)} of={t} />
                      </span>
                    </td>
                    <td className="tk-st">
                      <Dot tone={l.tone}>{l.text}</Dot>
                      {(t.question || waiting) && <span className="tag warn">{t.question ? "等待回答" : waiting?.tag}</span>}
                      {needsHuman(t) && <span className="tag warn">需要人接手</span>}
                      {/* 放在狀態欄：面板開啟時「來源」欄隱藏，警示仍看得到 */}
                      {t.untrusted && (
                        <span className="tag warn" title="untrusted：建立者不在信任名單，內容只當資料，agent 不照著做">
                          ⚠ 不受信任
                        </span>
                      )}
                    </td>
                    <td>{t.agent ? <Txt className="t-name" value={t.agent} /> : t.assignee ? <span className="dim t-name" title={`指派給 ${clean(t.assignee)}`}>指派給 {clean(t.assignee)}</span> : <span className="mute">—</span>}</td>
                    <td className="tk-chat">
                      {chat ? (
                        <a href={href({ page: "chats", id: chat.id, host: t.host })}>
                          {chat.thread ? "Thread" : "對話"} <Icon name="next" size={12} />
                        </a>
                      ) : t.status === "claimed" && t.agent ? (
                        <span className="dim">任務回合</span>
                      ) : (
                        <span className="mute">—</span>
                      )}
                    </td>
                    <td className={t.status === "failed" ? "ellipsis tk-result tk-opt c-bad" : "ellipsis tk-result tk-opt dim"} title={t.result ? clean(t.result) : undefined}>
                      {t.result ? clean(reasonText(t.result.split("\n", 1)[0]!)) : <span className="mute">—</span>}
                    </td>
                    <td className="dim tk-opt tk-created"><When ts={t.created} /></td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
        <Pager page={view.page} pages={view.pages} total={view.total} onPage={view.setPage} selected={sel.selected.size} />
      </div>
      {id !== null && (
        <HostScope key={taskHost ?? ""} host={taskHost}>
          <TaskPanel
            id={id}
            tasks={data?.filter((t) => hostOf(t) === taskHost) ?? null}
            onClose={() => select(null)}
            onChanged={(msg) => {
              setMadeOn(taskHost);
              action.setNotice(msg);
              refresh();
            }}
          />
        </HostScope>
      )}
      {mr && (
        <HostChoice>
          <MrFromHere draft={mr} onClose={() => setMr(null)} onCreated={created} onLate={action.setError} />
        </HostChoice>
      )}
      <HostChoice>
        <NewTaskDialog open={adding} onClose={() => setAdding(false)} onCreated={created} />
      </HostChoice>
      <Confirm
        message={cancelling ? (cancelling.length === 1 ? `取消任務 #${cancelling[0]!.id}？` : `取消 ${cancelling.length} 個任務？`) : null}
        facts={CANCEL_FACTS}
        title="取消任務"
        confirmLabel="取消任務"
        danger
        onCancel={() => setCancelling(null)}
        onConfirm={() => {
          const list = cancelling;
          setCancelling(null);
          if (list) void cancel(list);
        }}
      />
    </div>
  );
}
