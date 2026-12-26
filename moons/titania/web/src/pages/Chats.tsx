// 對話頁 (#/chats[/<id>|/new]，docs/web/chats.md)：全部對話 (未封存、已封存兩群) 與單一對話：對話 (即時更新、權限詢問、下一句)；
// 新對話與 Claude 網頁版相同：在右側直接輸入第一句 (選 Agent)，送出後開始。Agent 以頭像的顏色與名稱區分

import { HostPick } from "../components/HostBar";
import { useGo, useHostApi, useHref, type Href, useHost, HostScope, HostTag, ItemScope, joinChats, type OnHost, useJoined, hostKey, hostOf, rehost, useCanConfigure, useHosts, useThreads, useReach, type HostName } from "../lib/hosts";
import { createContext, memo, useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";

import type { FlowBrief, FlowList, ApprovalView,
  NoticeView, ChatList, ChatStarted, ChatView, ConfigView, PermitGrant, PermitView, QuotaWaitView, SlashCommand, TaskDetail, ThreadList } from "../api/types";
import { ApprovalLine } from "../components/ApprovalSummary";
import { AgentAvatar, AgentName } from "../components/AgentAvatar";
import { errText, useAgentList, useMounted, useOpenStarted } from "../components/ChatDialogs";
import { ChatImages, SentFiles } from "../components/ChatImages";
import { OutgoingActions, OutgoingBubble, OutgoingFiles, SendMark, whyText, type OutgoingDo } from "../components/Outgoing";
import { arrived, filesOf, outgoing, retry, send, settle, takeBack, useOutgoing, type Deliver, type Outgoing } from "../lib/outbox";
import { BrowserLive, BrowserOpener } from "../components/BrowserLive";
import { BrowserPane } from "../components/BrowserPane";
import { useAnnotate } from "../components/useAnnotate";
import { RenameChatDialog } from "../components/ChatMenu";
import { ModelMenu } from "../components/ModelMenu";
import type { TurnChoice } from "../lib/agentModel";
import { ChatWakes } from "../components/ChatWakes";
import { ChatSide, SideToggle, type SideKey, type SideTab } from "../components/ChatSide";
import { JobsMenu, JobsPanel, useJobs } from "../components/JobsMenu";
import { ChatUsageDialog } from "../components/SessionUsage";
import { RepliesOf, Replying, ReplyButton, ReplyQuote } from "../components/Reply";
import { replying, setReplying, useReplying } from "../lib/replying";
import { Composer, isTouch, NOW_KEY, type ComposerFiles } from "../components/Composer";
import { FlowCard } from "../components/FlowCard";
import { useCommands, useSlashMenu } from "../components/SlashMenu";
import { chatRing, hiddenRuns, RunsMark, threadsRunning, threadsWaiting, waitingFirst } from "../components/NavChats";
import { Icon, type IconName } from "../components/Icon";
import { NewWindowItem } from "../components/NewWindowItem";
import { Menu } from "../components/Menu";
import { Orbit, Waiting } from "../components/Orbit";
import { PlanBar } from "../components/PlanBar";
import { announce } from "../lib/announce";
import { addAttachments, attachments, beginSend, removeAttachment, sendFailed, uploadAll, useAttachments, useSending } from "../lib/attachments";
import { cacheImage, imageOn, uploadedImage } from "../lib/chatImages";
import { planFraction, planLive, planText } from "../lib/plan";
import { Splitter } from "../components/Splitter";
import { boardVisible, ChatAvatar, needsYou, ThreadBoard, ThreadPlanCard } from "../components/ThreadBoard";
import { QuestionCard, type KeptAnswers } from "../components/QuestionCard";
import { MentionText } from "../components/ThreadMention";
import { POLL } from "../components/OverviewContext";
import { Select } from "../components/Select";
import { BadText, Btn, Confirm, CopyButton, Dot, Dropdown, InfoTip, InlineError, MessageBar, SearchBox, Spinner, Tip, Txt, When, type Tone } from "../components/ui";
import { compactCount } from "../lib/board";
import { archivedOpen, CHAT_WIDTHS, chatBrowserAt, chatBrowserWidth, chatFileWidth, chatImagesAuto, chatSideWidth, chatToolsShown, chatWidth, threadBoardShown, type ChatWidth } from "../lib/prefs";
import {
  lastSeq,
  noticeLines,
  splitQuote,
  WAKE_TEXT,
  runningTool,
  sameItem,
  allowable,
  archiveTaskFacts,
  confirmStop,
  stopFacts,
  stoppedItem,
  canClose,
  canReopen,
  notedConfirmation,
  savedReview,
  shownItem,
  askedApproval,
  decidedAt,
  spawnedThread,
  askQuestions,
  questionCards,
  type Question,
  foldRows,
  rowKeys,
  foldLabel,
  suggestedReplies,
  tookMs,
  tookTotal,
  canSend,
  canType,
  canStop,
  sideRoom,
  checkChatText,
  countdown,
  SIDE_WIDTH,
  groupEvents,
  permitInput,
  permitSections,
  permitState,
  replyTarget,
  splitFiles,
  splitReplies,
  type ReplyTo,
  splitPermits,
  preview,
  shown,
  TRUNCATED_MARK,
  visibleFrom,
  WINDOW,
  groupOpen,
  levelClass,
  nestThreads,
  type ChatGroup,
  type Item,
  type PermitState,
  type ThreadBy,
  type WakeState,
} from "../lib/chat";
import { heldText } from "../lib/scan";
import { useFeatures } from "../lib/features";
import { flowCommand } from "../lib/flows";
import { recheckFiles } from "../lib/filesThere";
import { coverSide } from "../lib/notify";
import { askedBrowser, browserLive, browserRuns, takeAsked } from "../lib/browserView";
import { ShownCard } from "../components/ArtifactLink";
import { ReviewCard, ReviewDone } from "../components/ReviewModal";
import { doneAt, openGroups, useReviews, type Review } from "../lib/reviews";
import { closeConfirmations, useConfirmPanel } from "../lib/confirmations";
import { chatDraft, NEW, NEW_AGENT, setChatDraft, takeChatDraft, useChatDraft } from "../lib/chatDrafts";
import { formatMs, query, shortTime } from "../lib/format";
import { reasonText } from "../lib/coreText";
import { scanWhy } from "../lib/scan";
import { useStartAgent } from "../lib/startAgent";
import { chatLabel } from "../lib/labels";
import { FilesOf, FileViewer } from "../components/FilePath";
import { useFileTabs } from "../components/FilePanel";
import { Markdown } from "../lib/markdown";
import { mentionsOf, NO_MENTIONS, type Mentions } from "../lib/mentions";
import { useUrlFilter } from "../lib/urlFilter";
import { APPROVAL_QUERY, CHATS_QUERY, type ChatsQuery, chatRoute, href as localLink, parseRoute, SIDE_APPROVALS, sideAt } from "../lib/router";
import { mayName } from "../lib/slash";
import { useApprovalFlow } from "../components/ApprovalFlow";
import { NotedConfirmation } from "../components/NotedConfirmation";
import { useOverview } from "../components/OverviewContext";
import { approvalLabel } from "../lib/labels";
import { decidingOf } from "../lib/useDecide";
import { Approvals, PendingCard, scheduledApprovals } from "./Approvals";
import { actionIcon, actionLabel, chatApprovals, paneApprovals, WITH_PARENT, withParent } from "../lib/approvals";
import { usePageDetail } from "../lib/pageTitle";
import { clean } from "../lib/text";
import { nfc } from "../lib/validate";
import { TICK_MS, useTick } from "../lib/stamp";
import { useRowGuard } from "../lib/useRowGuard";
import { useSeen } from "../lib/unread";
import { modeTags } from "../lib/modes";
import { useAgentModes } from "../lib/useAgentModes";
import { useAction, useApi, type ApiState } from "../lib/useApi";
import { useChatEvents } from "../lib/useChat";
import { formatDuration, formatTook } from "../lib/usage";
import { composerOf } from "../lib/composer";
import { InChat } from "../lib/openArtifact";
import { isNarrow, useNarrow, useTight } from "../lib/viewport";
import { Refd, RefText } from "../components/RefText";

const WIDTH_LABEL: Record<ChatWidth, string> = { narrow: "窄", normal: "標準", wide: "寬", full: "全寬" };
const WIDTH_ICON: Record<ChatWidth, IconName> = { narrow: "shrink", normal: "doc", wide: "expand", full: "expand" };

/** 清單的一列：標題、狀態 · Agent · 來源 · 最後活動。level：縮排在主對話底下的第幾層 Thread (0 為不縮排) */
function ChatRow({ c, on, now, threads, runs = 0, fold, level = 0, top }: { top?: string; c: OnHost<ChatView>; on: boolean; now: number; threads: number; runs?: number; fold?: ReactNode; level?: number }) {
  const href = useHref();
  const l = chatLabel(c.state);
  return (
    <li className={level > 0 ? levelClass("ch-nested", level) : undefined}>
      {fold}
      <a href={href({ page: "chats", id: c.id })} className={on ? "ch-row on" : "ch-row"} aria-current={on ? "page" : undefined}>
        <ChatAvatar agent={c.agent} threads={threads} ring={chatRing(c.state)} progress={planFraction(c.plan)} />
        <span className="ch-row-c">
        <span className="ch-row-t" title={clean(c.title)}>
          <Txt value={c.title} />
        </span>
        <span className="ch-row-m">
          {level === 0 ? <HostTag host={c.host} /> : c.host !== top && <HostTag host={c.host} here />}
          <Dot tone={l.tone}>{l.text}</Dot>
          {planText(c.plan) !== "" && <span className="sr-only">{planText(c.plan)}</span>}
          <span>· {clean(c.agent)}</span>
          {c.origin === "auto" && <span>· Auto</span>}
          {c.origin === "flow" && <span>· 流程</span>}
          {c.origin === "lobby" && <span>· 大廳</span>}
          {threads > 0 && <span>· {threads} 段 Thread</span>}
          {runs > 0 && <RunsMark n={runs} />}
          {(c.parent ?? null) !== null && (level > 0 ? <span className="sr-only">第 {level} 層 Thread</span> : <span>· Thread</span>)}
          {c.task_id !== null && <span>· #{c.task_id}</span>}
          <span>· <When ts={c.updated_ms} now={now} /></span>
        </span>
        </span>
      </a>
    </li>
  );
}

/** 一組：對話與縮排在底下的 Thread。預設收合；開啟的是這組的對話，或有 Thread 等你回答時展開 */
function ChatGroupRows({ group, id, now, threads, running }: { group: ChatGroup<OnHost<ChatView>>; id: string | null; now: number; threads: number; running: ReadonlyMap<string, number> }) {
  const { chat, threads: rows } = group;
  const auto = chat.id === id || rows.some((t) => t.chat.id === id || t.chat.state === "waiting");
  const [pref, setPref] = useState<boolean | null>(null);
  const open = pref ?? auto;
  const fold =
    rows.length > 0 ? (
      <button type="button" className="ch-tfold" aria-expanded={open} aria-label={open ? "收合 Thread" : "展開 Thread"} title={open ? "收合 Thread" : `展開 ${rows.length} 段 Thread`} onClick={() => setPref(!open)}>
        <Icon name={open ? "up" : "down"} />
      </button>
    ) : undefined;
  return (
    <>
      <ChatRow c={chat} on={chat.id === id} now={now} threads={threads} runs={hiddenRuns(chat.id, open ? rows : [], running)} fold={fold} />
      {open && rows.map((t) => <ChatRow key={t.chat.id} c={t.chat} on={t.chat.id === id} now={now} threads={0} level={t.level} top={chat.host} />)}
    </>
  );
}

export const chatRoom = (wrap: HTMLElement) => sideRoom(wrap.clientWidth);

export function Chats({ id, side = null, at = null, compose, filter, from }: { id: string | null; side?: string | null; at?: number | null; compose?: { agent: string | null }; filter?: ChatsQuery; from?: object }) {
  if (compose) return <NewChatPage agent={compose.agent} />;
  if (id === null) return <AllChats filter={filter} from={from} />;
  return <ChatPage key={id} id={id} side={side} at={at} />;
}

/** 新增對話 (#/chats/new)：沒有其他東西，只有第一句 */
function NewChatPage({ agent }: { agent: string | null }) {
  const start = useStartAgent(agent);
  return (
    <div className="page ch-page">
      <div className="ch-wrap">
        {start !== undefined && <NewChatPane key={`new:${agent ?? ""}`} want={agent} start={start} entry="new" />}
      </div>
    </div>
  );
}

/** 流程的步驟從進度卡或流程頁開啟；等你回答的照樣列出 (待辦的「回答」連到這裡) */
const listedChats = (list: ChatList | null): OnHost<ChatView>[] => (list?.chats ?? []).filter((c) => c.origin !== "flow" || c.state === "waiting");

/** 符合的對話：未封存與已封存 (預設收合) 兩群，Thread 依層級縮排在開它的對話底下。`agent` 為空字串時是全部的 */
function ChatGroups({ list, all, agent, q }: { list: Pick<ApiState<ChatList>, "data" | "error" | "initial">; all: readonly OnHost<ChatView>[]; agent: string; q: string }) {
  const [arch, setArch] = archivedOpen.use();
  const needle = q.trim().toLowerCase();
  const rows = all.filter((c) => (agent === "" || c.agent === agent) && (needle === "" || clean(c.title).toLowerCase().includes(needle)));
  // 等你回答的 (含 Thread 在等的主對話) 排在最前：待辦的「回答」連到這裡
  const waits = threadsWaiting(rows);
  // 被篩掉的 Thread 在執行時也標在主對話
  const running = threadsRunning(listedChats(list.data));
  const groups = waitingFirst(nestThreads(rows), (g) => g.chat.state === "waiting" || waits.has(g.chat.id));
  const open = groups.filter(groupOpen);
  const archived = groups.filter((g) => !groupOpen(g));
  // 相對時間每分鐘前進
  useTick(TICK_MS);
  const now = Date.now();
  return (
    <>
      {list.error && (
        <p>
          <BadText>
            <Txt value={list.error} />
          </BadText>
        </p>
      )}
      {list.initial && <Waiting text="讀取對話中" />}
      {list.data && open.length === 0 && <div className="empty">{all.length === 0 ? "沒有對話" : rows.length === 0 ? "沒有符合的對話" : "沒有未封存的對話"}</div>}
      <div className="ch-all-b">
      <ul className="ch-rows ch-all-rows" aria-label="對話">
        {open.map((g) => (
          <ItemScope key={g.chat.id} of={g.chat}>
            <ChatGroupRows group={g} id={null} now={now} threads={g.chat.threads ?? 0} running={running} />
          </ItemScope>
        ))}
      </ul>
      {archived.length > 0 && (
        <section className="ch-arch" aria-label="已封存">
          <button type="button" className="ch-arch-h" aria-expanded={arch === "open"} onClick={() => setArch(arch === "open" ? "closed" : "open")}>
            <Icon name={arch === "open" ? "down" : "next"} size={14} />
            已封存 <span className="num">{archived.length}</span>
          </button>
          {arch === "open" && (
            <ul className="ch-rows ch-all-rows" aria-label="已封存的對話">
              {archived.map((g) => (
                <ItemScope key={g.chat.id} of={g.chat}>
                  <ChatGroupRows group={g} id={null} now={now} threads={g.chat.threads ?? 0} running={running} />
                </ItemScope>
              ))}
            </ul>
          )}
        </section>
      )}
      </div>
    </>
  );
}

/** Agent 頁的「對話」：這個 Agent 的，篩選寫進網址 */
export function AgentChats({ agent, init, from, count }: { agent: string; init: string; from?: object; count: ReactNode }) {
  const href = useHref();
  const list = useApi<ChatList>("/api/chats?status=all", { ...POLL, keep: true });
  const [{ q }, set] = useUrlFilter(from, { q: init }, (f) => href({ page: "agent", name: agent, section: "chats", q: f.q }));
  const all = listedChats(list.data).filter((c) => c.agent === agent);
  return (
    <section id="ag-sec-chats" tabIndex={-1} className="dsec ag-chats" aria-label="對話">
      <h2 className="ag-h">
        對話 {count}
      </h2>
      <SearchBox className="ch-all-q" value={q} onChange={(v) => set({ q: v })} placeholder="搜尋標題" />
      {list.data?.truncated && <Tip text="只列出最近有活動的對話，較舊的以網址開啟" />}
      <ChatGroups list={list} all={all} agent="" q={q} />
    </section>
  );
}

/** 全部對話 (#/chats)：放大顯示的對話清單。未封存與已封存 (預設收合) 兩群；依 Agent 篩選、搜尋標題；Thread 依層級縮排在開它的對話底下 */
function AllChats({ filter = CHATS_QUERY, from }: { filter?: ChatsQuery; from?: object }) {
  const go = useGo();
  const href = useHref();
  const list = useJoined<ChatList>("/api/chats?status=all", joinChats, { ...POLL, keep: true });
  const [{ agent, q }, set] = useUrlFilter(from, filter, (f) => href({ page: "chats", id: null, filter: f }));
  const all = listedChats(list.data);
  const agents = [...new Set(all.map((c) => c.agent))].sort();
  const pick = agents.includes(agent) ? agent : "";
  return (
    <div className="page ch-all">
      <div className="title">
        <h1>全部對話</h1>
        <span className="sp" />
        <Btn primary onClick={() => go({ page: "newChat", agent: null })}>
          <Icon name="add" />
          新增對話
        </Btn>
      </div>
      <div className="ch-all-f">
        <SearchBox className="ch-all-q" value={q} onChange={(v) => set({ q: v })} placeholder="搜尋標題" />
        {(agents.length > 1 || pick !== "") && (
          <Dropdown label="Agent" value={pick} options={[{ value: "", label: "全部" }, ...agents.map((a) => ({ value: a, label: clean(a) }))]} onChange={(v) => set({ agent: v })} />
        )}
        <HostPick at="filter" />
        {list.data?.truncated && <Tip text={`只列出最近有活動的 ${all.length} 段，較舊的對話以網址開啟`} />}
      </div>
      <ChatGroups list={list} all={all} agent={pick} q={q} />
    </div>
  );
}

/** 放不下左右分割 (窄螢幕，或對話區太窄) */
const NoSplit = createContext(false);
/** 主對話的 Thread (Thread 通知以標題與頭像顯示) */
const ThreadsOf = createContext<readonly OnHost<ChatView>[]>([]);

/** 文字中的 Thread：清單裡的那一段，與打開它的網址 (在連不過去的主機時為 null) */
function useThreadLink(sideOf?: (thread: string) => string): (id: string, host?: string) => { t: OnHost<ChatView> | undefined; to: string | null } {
  const href = useHref();
  const scope = useHost();
  const threads = useContext(ThreadsOf);
  return (id, host) => {
    const t = threads.find((c) => c.id === id);
    // 主機的名稱是主對話那一台取的：清單沒有這段時，只有這台電腦的畫面認得。那台連不上或已移除時照樣能點，由打開的對話說明原因
    const known = host === undefined || scope === null;
    const at = t ?? (known ? { id, ...(host === undefined ? {} : { host }) } : null);
    return { t, to: at === null ? null : sideOf ? sideOf(hostKey(at.host, at.id)) : href(chatRoute(at)) };
  };
}
/** 對話文字中提到時標示的 Thread (標題與 id 沒變時為同一個物件，不重新解析文字) */
const MentionsOf = createContext<Mentions>(NO_MENTIONS);

/** 別的 Agent 傳來的話是誰的：大廳的對話是 @ 它的 Agent，其他的是主對話 */
const InLobby = createContext(false);
/** 這段對話可以用的 Skill：你的訊息中提到的成為標籤 */
const SkillsOf = createContext<readonly SlashCommand[]>([]);
/** 進度卡的步驟在哪段對話的右分割開啟；右分割裡的對話為 null (開整頁) */
const CardChat = createContext<string | null>(null);

/** Thread 的回報與訊息：一張卡片 (標題點開在側欄)；其他通知照原文 */
function Notice({ text, reaction, sideOf }: { text: string; reaction?: string; sideOf?: (thread: string) => string }) {
  const href = useHref();
  const find = useThreadLink(sideOf);
  const main = useContext(CardChat);
  const narrow = useContext(NoSplit);
  const lines = noticeLines(text);
  if (lines[0]?.kind === "run" && lines[0].state === "start") {
    return <FlowCard id={lines[0].id} name={lines[0].title} open={(c) => href(narrow || main === null ? chatRoute(c) : { page: "chats", id: main, side: hostKey(c.host, c.id) })} />;
  }
  if (lines[0]?.kind === "unsent") {
    return (
      <div className="ch-bubble">
        <span className="ch-from">沒有送出</span>
        <Refd text={lines[0].text} />
        <MsgCopy text={lines[0].text} />
      </div>
    );
  }
  return (
    <div className="ch-notice">
      {lines.map((l, i) => {
        const mark = reaction !== undefined && i === lines.length - 1 && <Reacted r={reaction} />;
        if (l.kind === "run") {
          return (
            <p key={i} className="ch-timed">
              <Icon name="flow" size={14} />
              <span>
                {l.state === "done" ? "流程完成" : l.state === "stopped" ? "流程停止" : "流程開始"}：<RefText value={l.title} />
              </span>
              {mark}
            </p>
          );
        }
        if (l.kind === "schedule" || l.kind === "flow" || l.kind === "wake" || l.kind === "watch") {
          return (
            <p key={i} className="ch-timed">
              <Icon name={l.kind === "schedule" ? "clock" : l.kind === "flow" ? "flow" : "bell"} size={14} />
              <span>
                {l.kind === "schedule" ? "排程" : l.kind === "flow" ? "流程的步驟" : l.kind === "watch" ? "盯的 MR 有變動" : "Agent 設定的喚醒"}：<RefText value={l.title} />
              </span>
              {mark}
            </p>
          );
        }
        if (l.kind !== "thread" && l.kind !== "peer") return <p key={i}><Refd text={l.text} /> {mark}</p>;
        const { t, to } = find(l.id, l.host);
        return <ReportCard key={i} t={t} by={l.by} host={l.host} to={to} state={l.kind === "peer" ? "peer" : l.state} text={l.text} mark={mark} />;
      })}
    </div>
  );
}

/** 顏色同狀態的標籤；`peer` 為其他 Thread 傳來的訊息 */
const REPORT_TONE: Record<WakeState | "peer", Tone> = { failed: "bad", waiting: "warn", approval: "warn", review: "ok", idle: "off", peer: "off" };

/** Thread 的回報、其他 Thread 傳來的訊息：誰、狀態、說了什麼。長的先收合，只列第一句 */
function ReportCard({ t, by, host, to, state, text, mark }: { t: OnHost<ChatView> | undefined; by?: ThreadBy; host?: string; to: string | null; state: WakeState | "peer"; text?: string; mark: ReactNode }) {
  const long = text !== undefined && (text.length > 600 || text.split("\n").length > 12);
  const [open, setOpen] = useState(!long);
  const box = useId();
  // 清單上的標題是最新的；讀不到時用通知存下的，以前的通知沒有存
  const agent = t?.agent ?? by?.agent;
  const title = t?.title || by?.title || (agent === undefined ? "Thread" : `${agent} 的 Thread`);
  const said = state === "peer" ? "傳來訊息" : WAKE_TEXT[state];
  return (
    <section className={`rp rp-${REPORT_TONE[state]}`} aria-label={`${clean(title)}，${said}`}>
      <div className="rp-h">
        {agent !== undefined && (
          <ItemScope of={t}>
            <AgentAvatar name={agent} size="sm" />
          </ItemScope>
        )}
        {to === null ? (
          <span className="rp-t" title={clean(title)}>
            <Txt value={title} />
          </span>
        ) : (
          <a className="rp-t" href={to} title={clean(title)}>
            <Txt value={title} />
          </a>
        )}
        {agent !== undefined && <span className="rp-m">{clean(agent)}</span>}
        <HostTag host={t ? t.host : host} />
        <span className="sp" />
        <Dot tone={REPORT_TONE[state]}>{said}</Dot>
        {mark}
        {long && (
          <button type="button" className="icon-btn sm" aria-expanded={open} aria-controls={box} aria-label={open ? "收合回報" : "展開回報"} title={open ? "收合" : "展開"} onClick={() => setOpen(!open)}>
            <Icon name={open ? "up" : "down"} size={14} />
          </button>
        )}
      </div>
      {text !== undefined && (
        <div id={box} className={open ? "rp-b" : "rp-b rp-first"}>
          {/* 相對路徑由那段 Thread 的 Agent 找起，在它的主機上 */}
          <ItemScope of={t}>
            <FilesOf.Provider value={t ? t.id : null}>{open ? <ReplyMarkdown text={text} /> : <p><Refd text={firstLine(text)} /></p>}</FilesOf.Provider>
          </ItemScope>
        </div>
      )}
    </section>
  );
}

/** 第一句，去掉 markdown 的符號 */
const firstLine = (text: string): string => (text.split("\n").find((x) => /[^\s#>*`|-]/.test(x)) ?? "").replace(/^[\s#>*-]+|[*`]/g, "");

/** 開出的 Thread：在主對話的 Thread 清單裡時為卡片 (狀態與計畫的勾選清單)，否則 (還沒讀到、清單截斷) 為連結 */
function SpawnedThread({ id, host, agent, sideOf }: { id: string; host?: string; agent: string; sideOf?: (thread: string) => string }) {
  const { t, to } = useThreadLink(sideOf)(id, host);
  if (t && to !== null) return <ThreadPlanCard c={t} link={to} />;
  const what = (
    <>
      <Icon name="org" size={14} />
      開了 Thread{agent !== "" && <> · <AgentName name={agent} /></>}
    </>
  );
  if (to === null)
    return (
      <span className="co-chip off" title={`在 ${host} 上，從這裡打不開`}>
        {what}
      </span>
    );
  return (
    <a className="co-chip" href={to}>
      {what}
      <Icon name="next" size={12} />
    </a>
  );
}

/** 開過 Thread，含在其他主機的 */
const hasThreads = (c: ChatView | null | undefined): boolean => (c?.threads ?? 0) > 0 || (c?.thread_hosts ?? []).length > 0;

/** 主對話在另一台主機：連得過去時為連結，否則只寫出是誰 */
function FarMain({ id, main }: { id: string; main: NonNullable<ChatView["main"]> }) {
  const scope = useHost();
  const hosts = useHosts();
  const href = useHref();
  const joined = main.host != null && hosts.some((h) => h.name === main.host) ? main.host : null;
  const back = (to: string) => (
    <a className="btn sm co-back" href={to} title={`回到主對話 (${clean(main.agent)})`}>
      <Icon name="prev" />
      主對話
    </a>
  );
  const name = (
    <span className="tag" title="主對話在另一台主機">
      主對話：
      <Txt value={main.agent} />
    </span>
  );
  if (joined !== null) return back(href({ page: "chats", id, host: joined }));
  if (scope === null || main.host != null) return name;
  // 從其他主機的畫面看：主對話可能就在這台電腦
  return (
    <HostScope host={null}>
      <HereMain id={id} link={back} other={name} />
    </HostScope>
  );
}

/** 主對話在這台電腦時為連結 (也可能在另一台連到同一個主機的電腦) */
function HereMain({ id, link, other }: { id: string; link: (to: string) => ReactNode; other: ReactNode }) {
  const href = useHref();
  const { data } = useApi<ThreadList>(`/api/chats/threads${query({ id })}`, { keep: true });
  return data === null ? other : link(href({ page: "chats", id }));
}

/** 左右分割需要的寬度 (主對話與右分割各至少 320px) */
export const SPLIT_MIN = 2 * SIDE_WIDTH.min;

/** 單一對話 (#/chats/<id>[?side=<Thread id>])：右邊的側欄以分頁列出 Thread、背景工作、瀏覽器、檔案與待辦 */
function ChatPage({ id, side, at }: { id: string; side: string | null; at: number | null }) {
  const href = useHref();
  const go = useGo();
  const [current, setCurrent] = useState<ChatView | null>(null);
  const annotate = useAnnotate(id);
  usePageDetail(current ? clean(current.title) : "");
  // 開過 Thread 的對話 (含自己也開了 Thread 的 Thread) 才有面板；沒開過的只有回上一層的連結
  const boardMain = hasThreads(current) ? current!.id : null;
  const parent = current?.parent ?? null;
  const flow = current?.flow ?? null;
  const reach = useReach();
  const flowsOn = useFeatures().on("flows");
  const [boardPref, setBoardPref] = threadBoardShown.use();
  const board = useThreads(boardMain === null ? null : current);
  const threads = board.threads;
  const scope = useHost();
  // 右分割的對話在哪一台
  const beside = side === null || side === SIDE_APPROVALS ? null : sideAt(side);
  const besideHost = hostOf(scope, beside);
  const besideThreads = useMemo(() => threads.map((t) => rehost(t, scope, besideHost)), [threads, scope, besideHost]);
  const wrap = useRef<HTMLDivElement>(null);
  // 視窗或這一區放不下左右分割 (平板開著導覽)
  const tight = useTight(wrap, SPLIT_MIN);
  const narrow = useNarrow() || tight;
  // 待追認的側欄與右分割一次只開一個：後開的為準
  const confirming = useConfirmPanel().open;
  const shown = useRef({ side: null as string | null, confirming: false });
  useEffect(() => {
    const was = shown.current;
    shown.current = { side, confirming };
    if (!confirming || side === null || (was.side === side && was.confirming)) return;
    if (was.side !== side) closeConfirmations();
    else go({ page: "chats", id }, true);
  }, [side, confirming, id]);
  // 窄螢幕不分割：Thread 以整頁開啟
  useEffect(() => {
    // 待追認的側欄剛關閉時，`tight` 還是側欄佔著寬度時量的：以現在的寬度為準
    if (narrow && !isNarrow() && (wrap.current?.clientWidth ?? 0) >= SPLIT_MIN) return;
    if (narrow && !confirming && side !== null) go(side === SIDE_APPROVALS ? { page: "approvals", filter: APPROVAL_QUERY } : chatRoute(sideAt(side)!), true);
  }, [narrow, side, confirming]);
  // ---------------- 側欄：一塊、以分頁切換 (components/ChatSide)
  const [tab, setTab] = useState<Exclude<SideKey, "inbox">>("thread");
  /** 你打開或收起過側欄；null 時依 Thread 的狀態 */
  const [forced, setForced] = useState<boolean | null>(null);
  /** 窄螢幕：側欄蓋滿對話 */
  const [over, setOver] = useState(false);
  /** 側欄是為了檔案、瀏覽器或待辦打開的：看完關閉後回到原本的樣子 */
  const [back, setBack] = useState<{ forced: boolean | null } | null>(null);
  /** 看過待辦後切到別的分頁：待辦留在分頁上 */
  const [inbox, setInbox] = useState(false);
  /** Agent 打開了瀏覽器畫面，你還沒切過去 */
  const [fresh, setFresh] = useState(false);
  const closed = current !== null && canReopen(current.state);
  const jobs = useJobs(current === null || closed ? null : id);
  const jobCount = jobs.data?.jobs.length ?? 0;
  const auto = side !== null || (boardMain === id && boardVisible(boardPref, threads));
  const wanted = !confirming && (narrow ? over : (forced ?? auto));
  // 網址換成別的 Thread 或待辦：打開側欄並切過去
  const [seenSide, setSeenSide] = useState(side);
  if (seenSide !== side) {
    setSeenSide(side);
    if (beside !== null) {
      setTab("thread");
      setForced(true);
      setBack(null);
    } else if (side === SIDE_APPROVALS) {
      if (!wanted) setBack({ forced });
      setForced(true);
      setInbox(false);
    } else if (seenSide === SIDE_APPROVALS && !inbox && back !== null) {
      setForced(back.forced);
      setBack(null);
    }
  }
  /** 為了內容打開側欄 */
  const reveal = (key: Exclude<SideKey, "inbox">) => {
    closeConfirmations();
    if (side === SIDE_APPROVALS) {
      setInbox(true);
      go({ page: "chats", id }, true);
    } else if (!wanted) setBack({ forced });
    setTab(key);
    setFresh(false);
    setForced(true);
    if (narrow) setOver(true);
  };
  const files = useFileTabs(() => reveal("file"));
  // 瀏覽器畫面：預設是側欄的分頁，可以移到對話上方；窄螢幕與待追認開著時一律在上方
  const [browser, setBrowser] = useState(false);
  const [browserAt, setBrowserAt] = chatBrowserAt.use();
  const browserSide = browser && browserAt === "right" && !narrow && !confirming;
  /** 內容關閉後：側欄是為它打開的就收回去 */
  const undo = () => {
    if (back === null) return;
    setForced(back.forced);
    setBack(null);
  };
  const showBrowser = (on: boolean, byAgent = false) => {
    setBrowser(on);
    if (!on) {
      setFresh(false);
      if (tab !== "browser") return;
      // 分頁沒有了：之後 Agent 再打開時不會自己切過去
      setTab("thread");
      undo();
    } else if (browserAt === "right" && !narrow) {
      // Agent 打開的：不搶走正在看的分頁，也不收起追認
      if (byAgent && (confirming || (wanted && active !== "browser"))) setFresh(true);
      else reveal("browser");
    }
  };
  // 檔案都關閉了
  const fileCount = files.count;
  const hadFiles = useRef(0);
  useEffect(() => {
    const had = hadFiles.current;
    hadFiles.current = fileCount;
    if (had === 0 || fileCount > 0 || tab !== "file") return;
    setOver(false);
    undo();
  }, [fileCount]);
  const live = threads.filter((t) => t.state !== "closed").length;
  const tabs: SideTab[] = [
    ...(boardMain === id || beside !== null ? [{ key: "thread" as const, n: live > 0 ? String(live) : "", dot: needsYou(threads) }] : []),
    ...(!closed && (jobCount > 0 || jobs.error !== null || (wanted && tab === "jobs")) ? [{ key: "jobs" as const, n: jobs.error !== null ? "?" : String(jobCount), dot: false }] : []),
    ...(browserSide ? [{ key: "browser" as const, n: "", dot: fresh }] : []),
    ...(fileCount > 0 ? [{ key: "file" as const, n: fileCount > 1 ? String(fileCount) : "", dot: false }] : []),
    ...(side === SIDE_APPROVALS || inbox ? [{ key: "inbox" as const, n: "", dot: false }] : []),
  ];
  const active: SideKey | undefined = side === SIDE_APPROVALS ? "inbox" : (tabs.find((t) => t.key === tab) ?? tabs[0])?.key;
  const open = wanted && active !== undefined;
  const split = open && !narrow;
  // 網址上的 Thread 被別的分頁換掉時，它的通知照發
  const covered = beside !== null && !(open && active === "thread");
  useEffect(() => {
    coverSide(covered);
    return () => coverSide(false);
  }, [covered]);
  const pick = (key: SideKey) => {
    setBack(null);
    if (key === "inbox") return go({ page: "chats", id, side: SIDE_APPROVALS }, true);
    if (side === SIDE_APPROVALS) {
      setInbox(true);
      go({ page: "chats", id }, true);
    }
    if (key === "browser") setFresh(false);
    setTab(key);
  };
  const show = () => {
    closeConfirmations();
    setBack(null);
    toFocus.current = "#ch-side [role=tab][aria-selected=true]";
    if (narrow) return setOver(true);
    setForced(true);
    if (boardMain === id) setBoardPref("shown");
  };
  const hide = () => {
    toFocus.current = ".cs-toggle";
    if (narrow) return setOver(false);
    setForced(false);
    setBack(null);
    setInbox(false);
    if (boardMain === id) setBoardPref("hidden");
    if (side !== null) go({ page: "chats", id });
  };
  // 按鈕跟著側欄出現、消失：焦點移到另一邊
  const toFocus = useRef<string | null>(null);
  useEffect(() => {
    if (toFocus.current !== null) document.querySelector<HTMLElement>(toFocus.current)?.focus({ preventScroll: true });
    toFocus.current = null;
  }, [open]);
  const cover = open && (narrow || (files.full && active === "file"));
  // 蓋住的內容不能用鍵盤走到
  useEffect(() => {
    if (!cover || !wrap.current) return;
    const under = [...wrap.current.children].filter((el): el is HTMLElement => el instanceof HTMLElement && el.id !== "ch-side" && el.tagName !== "DIALOG");
    under.forEach((el) => (el.inert = true));
    return () => under.forEach((el) => (el.inert = false));
  }, [cover]);
  const browserPane = (
    <BrowserPane
      chat={id}
      side={browserSide}
      hidden={browserSide && !(open && active === "browser")}
      onMark={current !== null && canType(current.state) ? annotate.mark : undefined}
      onMove={
        narrow
          ? undefined
          : () => {
              if (browserSide) {
                setBrowserAt("top");
                undo();
              } else {
                setBrowserAt("right");
                reveal("browser");
              }
            }
      }
      onClose={() => {
        showBrowser(false);
        // 關閉鈕跟著消失：焦點回到打開它的選單
        wrap.current?.querySelector<HTMLElement>(".ch-menu")?.focus();
      }}
    />
  );
  // 按下的連結跟著換掉的內容消失：打開 Thread 時焦點移到它的標題 (待辦是分頁)，回到清單時移到它的卡片
  const lastSide = useRef(side);
  useEffect(() => {
    const from = lastSide.current;
    lastSide.current = side;
    if (from === side || narrow) return;
    const lost = document.activeElement === null || document.activeElement === document.body;
    if (side !== null) {
      // 頂列的核准按鈕留著焦點 (再按一次關閉)
      if (lost || !document.activeElement?.closest(".hdr")) document.querySelector<HTMLElement>(side === SIDE_APPROVALS ? "#cs-tab-inbox" : "#ch-side h2")?.focus({ preventScroll: true });
      return;
    }
    if (!lost) return;
    const link = CSS.escape(href({ page: "chats", id, side: from }));
    for (const el of [`a.co-card[href="${link}"]`, `.ch-wrap a[href="${link}"]`, ".cs-toggle", ".ch-body"]) {
      const to = document.querySelector<HTMLElement>(el);
      if (to) return to.focus();
    }
  }, [side, narrow, id]);
  // 捲到之後網址去掉 `at`：再點同一個連結時可以再捲一次
  const landed = useCallback(() => go({ page: "chats", id }, true), [id]);
  const openSide = useCallback((t: string) => href({ page: "chats", id, side: t }), [id]);
  const sideOf = boardMain === id ? openSide : undefined;
  return (
    <NoSplit.Provider value={narrow}>
    <ThreadsOf.Provider value={threads}>
    <FileViewer.Provider value={files.viewer}>
      <div className="page ch-page">
        <div
          ref={wrap}
          className={split ? "ch-wrap split" : "ch-wrap"}
          onClickCapture={(e) => {
            // 這段 Thread 還開著，只是在看別的分頁：網址不變，直接切回去
            const link = e.target instanceof Element ? e.target.closest("a") : null;
            if (beside !== null && link?.getAttribute("href") === href({ page: "chats", id, side })) pick("thread");
          }}
        >
          <ChatPane
            id={id}
            onChat={setCurrent}
            at={at}
            onAt={landed}
            browser={{ on: browser, seen: browser && (!browserSide || (open && active === "browser")), set: showBrowser, pane: browserSide ? null : browserPane }}
            beside={split && active === "thread" && beside !== null && besideHost === scope ? threads.find((t) => t.id === beside.id) : undefined}
            sideOf={sideOf}
            lead={
              parent !== null && current?.main ? (
                <FarMain id={parent} main={current.main} />
              ) : parent !== null ? (
                <a className="btn sm co-back" href={href({ page: "chats", id: parent })} title="回到主對話">
                  <Icon name="prev" />
                  主對話
                </a>
              ) : flow !== null && !reach(flow.host) ? (
                <span className="tag">流程在另一台主機</span>
              ) : flow !== null && ((flow.chat ?? null) !== null || flowsOn) ? (
                <a className="btn sm co-back" href={href({ ...((flow.chat ?? null) !== null ? { page: "chats", id: flow.chat! } : { page: "flows", open: { kind: "run", id: flow.run } }), ...(flow.host === undefined ? {} : { host: hostOf(scope, flow) }) })} title={(flow.chat ?? null) !== null ? "回到開始流程的對話" : "回到這次執行"}>
                  <Icon name="prev" />
                  {(flow.chat ?? null) !== null ? "對話" : "流程"}
                </a>
              ) : current?.lobby_host ? (
                <span className="tag">來自 {clean(current.lobby_host)} 的大廳</span>
              ) : current?.origin === "lobby" ? (
                <a className="btn sm co-back" href={href({ page: "lobby" })} title="回到大廳">
                  <Icon name="prev" />
                  大廳
                </a>
              ) : null
            }
            tail={!open && tabs.length > 0 ? <SideToggle tabs={tabs} onOpen={show} /> : null}
          />
          {split && <Splitter key={active} store={active === "file" ? chatFileWidth : active === "browser" ? chatBrowserWidth : chatSideWidth} name="--ch-side-w" grow={-1} room={chatRoom} label="側欄的寬度" controls="ch-side" />}
          {annotate.dialog}
          {active !== undefined && (open || browserSide) && (
            <ChatSide tabs={tabs} active={active} cover={cover} narrow={narrow} hidden={!open} onPick={pick} onClose={hide}>
              {browserSide && browserPane}
              {active === "file" && files.panel(narrow)}
              {active === "jobs" && <JobsPanel chat={id} list={jobs} />}
              {active === "inbox" && (
                <HostScope host={null}>
                  <Approvals side />
                </HostScope>
              )}
              {active === "thread" &&
                (beside === null ? (
                  <ThreadBoard threads={threads} unread={board.unread} open={null} main={narrow ? null : id} onChanged={board.reload} />
                ) : (
                  <ThreadsOf.Provider value={besideThreads}>
                    <ItemScope of={beside}>
                      <ChatPane
                        key={beside.id}
                        id={beside.id}
                        side
                        nested
                        beside={besideHost === scope ? (current ?? undefined) : undefined}
                        lead={
                          <a className="icon-btn" href={href({ page: "chats", id, host: scope })} aria-label="全部 Thread" title="全部 Thread">
                            <Icon name="prev" />
                          </a>
                        }
                      />
                    </ItemScope>
                  </ThreadsOf.Provider>
                ))}
            </ChatSide>
          )}
        </div>
      </div>
    </FileViewer.Provider>
    </ThreadsOf.Provider>
    </NoSplit.Provider>
  );
}

// ---------------------------------------------------------------- 新對話

/** 新對話：Agent 開著的工作模式 (對話以外的；例「指揮」) */
function AgentModeMarks({ agent }: { agent: string }) {
  const m = useAgentModes("auto");
  const on = agent === "" ? null : m.modesOf(agent);
  const tags = on ? modeTags(on) : [];
  if (tags.length === 0) return null;
  return (
    <span className="cmp-modes" aria-label={`${clean(agent)} 開著的模式`}>
      {tags.map((t) => (
        <span key={t} className="cmp-mode">
          {t}
        </span>
      ))}
    </span>
  );
}

const AGENT_TURN: TurnChoice = { model: null, effort: null };

/** 新對話：選 Agent、輸入第一句，送出後開始並開啟那段對話 */
function NewChatPane({ want: asked, start, entry }: { want: string | null; /** 沒有指定時先選的 (不存在時選第一個) */ start: string | null; entry: string }) {
  const openStarted = useOpenStarted();
  // 各台的草稿分開：同名的 Agent 不是同一個
  const host = useHost();
  const [newKey, newAgent] = [hostKey(host, NEW), hostKey(host, NEW_AGENT)];
  const api = useHostApi();
  const href = useHref();
  // 以目前的網址為準：改選時只改網址 (pick)，重新登入後掛載時 `asked` 還是改選前的
  const [want] = useState(() => {
    const now = parseRoute(window.location.hash);
    return now.page === "newChat" ? now.agent : asked;
  });
  const list = useAgentList();
  const loaded = list.names;
  const names = loaded ?? [];
  const [text, setText] = useChatDraft(newKey);
  const [kept] = useChatDraft(newAgent);
  const [chosen, setChosen] = useState<string | null>(want ?? (text !== "" && kept !== "" ? kept : null));
  // 指定的 Agent 不存在時不改選別的 (避免把第一句送給另一個 Agent)
  const agent = chosen !== null ? (names.includes(chosen) ? chosen : "") : start !== null && names.includes(start) ? start : (names[0] ?? "");
  const missing = loaded !== null && chosen !== null && !names.includes(chosen);
  // 帶著先前的草稿改由網址指定 Agent：記下來，之後不會回到先前的 Agent
  useEffect(() => {
    if (want !== null && chatDraft(newKey) !== "") setChatDraft(newAgent, want);
  }, [want]);
  /** 第一句與要給的 Agent 一起記：換頁、重新載入後不會送給另一個 Agent */
  const write = (t: string, to = agent) => {
    setText(t);
    setChatDraft(newAgent, t === "" ? "" : to);
  };
  /** 這段對話的模型與思考深度；換 Agent 時回到那個 Agent 的設定 */
  const [turn, setTurn] = useState<TurnChoice>(AGENT_TURN);
  const pick = (to: string) => {
    write(text, to);
    setChosen(to);
    setTurn(AGENT_TURN);
    // 只改網址，不換頁：重新載入後還是同一個 Agent
    window.history.replaceState(window.history.state, "", href({ page: "newChat", agent: to }));
  };
  const [err, setErr] = useState<string | null>(null);
  const mounted = useMounted();
  const attach = useComposerFiles(newKey, setErr);
  const slash = useSlashMenu(agent, text, NO_FLOWS, (t) => write(t));
  // 一次開一段：送出中或還沒處理失敗的那則時不能再送
  const first = useOutgoing(newKey)[0] ?? null;
  const submit = () => {
    const say = nfc(text);
    const local = agent === "" ? "請選擇 Agent" : checkMessage(say, attach.list.length);
    setErr(local);
    if (local !== null || first !== null) return;
    const model = { ...(turn.model === null ? {} : { model: turn.model }), ...(turn.effort === null ? {} : { effort: turn.effort }) };
    send(newKey, { text: say, note: agent }, newKey, async (x, tools) => {
      let id = "";
      await deliverMessage(x, agent, host, tools, async (m) => {
        id = (await api<ChatStarted>("/api/chats/start", { method: "POST", body: { agent, ...model, ...m } })).id;
      }).catch(tellFailed(mounted));
      if (chatDraft(newKey) === "") setChatDraft(newAgent, "");
      openStarted(id, mounted());
    });
    // Agent 留著：重新整理時第一句放回草稿，仍給同一個 Agent
    setText("");
    setChatDraft(newAgent, agent);
    setTurn(AGENT_TURN);
  };
  const take = (id: string) => {
    const item = takeBack(newKey, id, newKey);
    if (item === null) return;
    pick(item.note);
    write([item.text, text].filter((t) => t !== "").join("\n"), item.note);
  };
  return (
    <section className="ch-main ch-new" aria-label="新對話">
      <div className="ch-head">
        <h1 className="ch-title">新增對話</h1>
      </div>
      <div className="ch-new-b">
        <div className="ch-hello">
          {loaded === null && list.error ? (
            <InlineError error={list.error} onRetry={list.reload} />
          ) : loaded === null ? (
            <Waiting text="讀取 Agent 中" />
          ) : missing ? (
            <BadText>
              <Txt value={`找不到 Agent ${chosen}`} />
            </BadText>
          ) : agent === "" ? (
            <>
              <span>沒有設定好的 Agent</span>
              <a className="btn pri" href={href({ page: "agents" })}>
                <Icon name="add" />
                新增 Agent
              </a>
            </>
          ) : (
            <>
              <AgentAvatar name={first?.note ?? agent} />
              {first === null ? <span>要 {clean(agent)} 做什麼？</span> : <span>{clean(first.note)}</span>}
            </>
          )}
        </div>
        {first !== null && (
          <div className="ch-new-out">
            <OutgoingBubble x={first} onRetry={(id) => retry(newKey, id)} onTake={take} />
          </div>
        )}
        <Composer
          value={text}
          onChange={(t) => write(t)}
          onSubmit={submit}
          label="第一句"
          placeholder="輸入要做的事"
          disabled={agent === "" || first !== null}
          error={err}
          autoFocus={entry}
          {...slash}
          files={attach}
          tools={
            <>
              <HostPick at="composer" />
              {names.length > 0 && (
                <Select name="agent" label="Agent" className="cmp-agent" value={agent} options={[...(agent === "" ? [{ value: "", label: "選擇 Agent" }] : []), ...names.map((n) => ({ value: n, label: n }))]} onChange={(v) => v !== "" && first === null && pick(v)} />
              )}
              <AgentModeMarks agent={agent} />
              <ModelMenu id="new-model" agent={agent} value={turn} disabled={first !== null} onPick={(c) => setTurn((t) => ({ ...t, ...c }))} />
            </>
          }
        />
      </div>
    </section>
  );
}

const NO_FLOWS: FlowBrief[] = [];
const isAbort = (x: unknown): boolean => x instanceof DOMException && x.name === "AbortError";

/** 送出前的檢查：有附檔案時可以沒有文字 */
const checkMessage = (text: string, files: number) => (files > 0 && text.trim() === "" ? null : checkChatText(text));

/** 輸入框附加的檔案。`key`：對話 id (新對話為 NEW) */
function useComposerFiles(key: string, onError: (e: string | null) => void): ComposerFiles {
  const mounted = useMounted();
  return {
    list: useAttachments(key),
    // 讀得慢 (例如網路磁碟) 而已離開這段對話時，仍要說明檔案為什麼不見
    onAdd: (f) => onError(addAttachments(key, f, (why) => (mounted() ? onError(why) : announce({ error: why })))),
    onRemove: (a) => removeAttachment(key, a.key),
  };
}

/** 上傳這一則的檔案，交給 `post` 送出要的內容 (`request`：重試時相同)；失敗時檔案留著 */
async function deliverMessage(item: Outgoing, agent: string, host: HostName, { signal, stage }: Parameters<Deliver>[1], post: (message: { text?: string; files?: string[]; request: string; reply?: number; artifact?: Compose["artifact"] }) => Promise<unknown>): Promise<void> {
  const key = filesOf(item.id);
  const files = await uploadAll(key, agent, signal, host);
  signal.throwIfAborted();
  stage("sending");
  try {
    await post({ ...(item.text.trim() === "" ? {} : { text: item.text }), ...(files.length === 0 ? {} : { files }), request: item.id, ...(item.reply === undefined ? {} : { reply: item.reply.seq }), ...(item.artifact === undefined ? {} : { artifact: item.artifact }) });
  } catch (x) {
    sendFailed(key, x);
    throw x;
  }
  // 對話中直接顯示，不必再讀回來
  for (const a of attachments(key)) if (a.sent && a.preview) cacheImage(imageOn(host, uploadedImage(a.sent.id)), a.preview);
  stage("sent");
}

/** 沒送出而人已不在那一頁：說明 */
const tellFailed = (mounted: () => boolean) => (x: unknown) => {
  if (!mounted() && !isAbort(x)) announce({ error: `訊息沒有送出：${errText(x)}` });
  throw x;
};

/** 讀不到新的事件時多久再讀 */
const REREAD_MS = 3000;

// ---------------------------------------------------------------- 一段對話

/** 看著 Artifact 寫的訊息 (components/ArtifactModal)：輸入框上方的選項與留言，和輸入的文字一次送出 */
export interface Compose {
  above: ReactNode;
  /** 送出按鈕寫的；有內容時不打字也能送。null 為照原本的 */
  send: string | null;
  /** 加上選項與留言的訊息 */
  wrap: (typed: string) => string;
  artifact: { id: string; choice?: string };
  onSent: () => void;
}

/** 一段對話。lead：標題列最前面的按鈕；tail：標題列右側的按鈕；sideOf：Thread 在側欄開啟的網址 (主對話才有)；side：在右邊 (沒有內容寬度)；nested：在側欄的分頁裡；title：取代對話的標題 */
/** beside：並排的另一段對話 */
/** browser：瀏覽器畫面由 ChatPage 決定放哪裡；右分割的 Thread 沒有，自己放在上方 */
interface BrowserSlot {
  on: boolean;
  /** 正看得到 (側欄沒有收起，也沒有在看別的分頁) */
  seen: boolean;
  /** byAgent：你要求看畫面時 Agent 打開的 */
  set: (on: boolean, byAgent?: boolean) => void;
  /** 放在對話上方的畫面；在側欄時為 null */
  pane: ReactNode;
}

export function ChatPane({ id, lead, tail, title, onChat, browser, sideOf, beside, side = false, nested = false, at: seekTo = null, onAt, compose }: { compose?: Compose; id: string; /** 捲到這個序號的事件，捲到後呼叫 onAt */ at?: number | null; onAt?: () => void; browser?: BrowserSlot; lead: ReactNode; tail?: ReactNode; title?: string; onChat?: (c: ChatView | null) => void; sideOf?: (thread: string) => string; beside?: ChatView; side?: boolean; nested?: boolean }) {
  const api = useHostApi();
  const href = useHref();
  const ev = useChatEvents(id);
  const chat = ev.chat;
  useEffect(() => onChat?.(chat ?? null), [chat, onChat]);
  const [width, setWidth] = chatWidth.use();
  const [tools, setTools] = chatToolsShown.use();
  const [autoImages, setAutoImages] = chatImagesAuto.use();
  const act = useAction();
  // 改模型與思考深度：另外算 (不擋住送出)；進行中的那一次，送出要等它先存好
  const turnAct = useAction();
  const turning = useRef<Promise<boolean>>(Promise.resolve(true));
  const [closing, setClosing] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [usage, setUsage] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [ownBrowser, setOwnBrowser] = useState(false);
  const annotate = useAnnotate(id);
  const view: BrowserSlot = browser ?? { on: ownBrowser, seen: ownBrowser, set: setOwnBrowser, pane: <BrowserPane chat={id} onMark={chat != null && canType(chat.state) ? annotate.mark : undefined} onClose={() => setOwnBrowser(false)} /> };
  const openBrowser = useStable(() => view.set(true, true));
  // 開關是這台的：其他主機的由那台的 core 決定
  const browserOff = useFeatures().off("agent.browser_view") && useHost() === null;
  const watch = useStable(() => {
    view.set(true);
    // 按下的卡片跟著消失：焦點移到打開的畫面
    window.setTimeout(() => document.querySelector<HTMLElement>(".ch-browser button")?.focus({ preventScroll: true }));
  });
  const opener = useMemo(() => (browserOff ? null : { on: view.seen, open: watch }), [browserOff, view.seen, watch]);
  const [sent, setSent] = useState(0);
  /** 送出中的是停止或結束 (只在按下的那顆轉圈) */
  const [doing, setDoing] = useState<"stop" | "close" | "reopen" | null>(null);
  const post = (path: string, body: unknown, done?: string) =>
    act
      .run(
        () =>
          api(path, { method: "POST", body }).catch((x: unknown) => {
            sendFailed(id, x);
            throw x;
          }),
        done,
      )
      .then((ok) => (ev.refresh(), ok));
  const stop = () => {
    setDoing("stop");
    void post("/api/chats/stop", { id }, "已停止這個回合");
  };
  const askStop = () => (chat && confirmStop(chat) ? setStopping(true) : stop());
  const reopen = () => {
    setDoing("reopen");
    void post("/api/chats/reopen", { id }, "已取消封存");
  };
  // 固定的函式：內容沒變時 Conversation 不重畫
  const permit = useStable((request_id: string, allow: boolean, grant?: PermitGrant) => {
    setDoing(null);
    void post("/api/chats/permit", grant ? { id, request_id, allow, grant } : { id, request_id, allow }, allow ? (grant ? GRANT_DONE[grant] : "已允許") : "已拒絕");
  });
  // 逐個送出 (各自綁定內容、各記一筆稽核)：其中一個已回答或已結束時，其他的照常送出
  const permitAll = useStable((ids: string[]) => {
    setDoing(null);
    let failed = 0;
    void act
      .run(async () => {
        let first: unknown = null;
        for (const request_id of ids) {
          try {
            await api("/api/chats/permit", { method: "POST", body: { id, request_id, allow: true } });
          } catch (e) {
            failed++;
            first ??= e;
          }
        }
        if (failed === ids.length) throw first;
      })
      .then((ok) => {
        if (ok) act.setNotice(failed === 0 ? `已允許 ${ids.length} 個` : `已允許 ${ids.length - failed} 個，${failed} 個已回答或已結束`);
        ev.refresh();
      });
  });
  const pendings = useMemo(() => (chat ? <ChatApprovals chat={chat} side={side} beside={beside} /> : null), [chat, side, beside]);
  const at = useHost();
  // 和草稿、附加的檔案同一個 key：重新整理前沒送出的文字併進草稿
  const box = id;
  const mounted = useMounted();
  const mine = useOutgoing(box);
  const [sentAfter, setSentAfter] = useState<number | null>(null);
  // 伺服器的內容裡已經有的不再顯示
  const got = useMemo(() => arrived(mine, ev.events, chat?.queued ?? []), [mine, ev.events, chat?.queued]);
  useEffect(() => settle(box, got), [box, got]);
  const inLine = (x: Outgoing) => x.queue && canType(chat?.state ?? "");
  const waiting = mine.filter((x) => !got.has(x.id));
  const out = useMemo(() => waiting.filter((x) => !inLine(x)), [mine, got, chat?.state]);
  /** 送出一句：先顯示，再交給 core。`files`：輸入框附加的檔案跟著它 */
  const say = (text: string, now: boolean, files: boolean, reply: ReplyTo | null = null, artifact?: Compose["artifact"]) => {
    if (!chat) return;
    setDoing(null);
    setSent((n) => n + 1);
    setSentAfter(canSend(chat.state) ? chat.turn : null);
    // 剛選的模型沒存成：不以舊的模型送出；重試時照目前的
    let model: Promise<boolean> | null = turnAct.busy ? turning.current : null;
    const item = { text, queue: canStop(chat.state) && !now, after: lastSeq(ev.events), known: (chat.queued ?? []).map((q) => q.id), ...(reply === null ? {} : { reply }), ...(artifact === undefined ? {} : { artifact }) };
    send(box, item, files ? id : null, async (x, tools) => {
      const saved = await model;
      model = null;
      if (saved === false) throw new Error("模型沒有換成，再送一次會用原本的模型");
      await deliverMessage(x, chat.agent, at, tools, (m) => api("/api/chats/send", { method: "POST", body: { id, ...m, ...(now ? { now } : {}) } })).catch(tellFailed(mounted));
      while (mounted() && !(await ev.refresh())) await new Promise((r) => window.setTimeout(r, REREAD_MS));
    });
  };
  // 連點只送一次
  const answer = useStable((text: string) => outgoing(box).some((x) => x.state !== "failed" && x.text === nfc(text)) || say(nfc(text), false, false));
  const outDo = useStableDo(box, id, () => setSentAfter(null));
  // 回覆某一則：關閉、已封存與大廳的對話沒有
  const canReply = useApi<ConfigView>("/api/settings/config").data?.entries.find((x) => x.key === "web.reply")?.value === true && chat != null && canType(chat.state) && chat.origin !== "lobby";
  const startReply = useStable((to: ReplyTo) => {
    setReplying(box, to);
    composerOf(box)?.focus();
  });
  // 你要求看畫面時 Agent 呼叫 show_browser：打開一次，關閉後同一次呼叫不再打開
  const asked = askedBrowser(chat?.id === id ? chat : null, ev.events, Date.now());
  useEffect(() => {
    if (asked !== null && takeAsked(id, asked)) openBrowser();
  }, [asked, id, openBrowser]);
  const state = chat?.state ?? "";
  const replies = useMemo(() => suggestedReplies(ev.events), [ev.events]);
  // 讀不到這段對話 (不存在、已刪除)：在內容區說明
  const missing = chat === null && ev.error !== null;
  const taskId = chat?.task_id ?? null;
  // 停止的後果依任務目前的狀態 (確認時才讀)
  const task = useApi<TaskDetail>(stopping && taskId !== null ? `/api/tasks/${taskId}/events` : null);
  // 右分割的 Thread 自己開過 Thread：通知與連結用它的清單，不是主對話的
  const outer = useContext(ThreadsOf);
  const own = useThreads(side && hasThreads(chat) ? chat : null);
  const known = own.threads.length > 0 ? own.threads : outer;
  // 清單定期更新：只在標題或 id 變了才重算
  const knownKey = JSON.stringify(known.map((t) => [hostKey(t.host, t.id), t.title]));
  const skills = useCommands(chat?.agent ?? "", useMemo(() => ev.events.some((e) => e.kind === "user" && mayName(e.text ?? "")), [ev.events]));
  const mentions = useMemo(() => mentionsOf(known, sideOf ? id : null, id, href), [knownKey, sideOf === undefined, id, href]);
  // 那一台斷線中：看頂列的燈號，讀不到新內容不另外提示
  const cutOff = useHosts().some((h) => h.name === at && h.state !== "connected");
  return (
    <section id={side && !nested ? "ch-side" : undefined} className={side ? "ch-main ch-side" : `ch-main cw-${width}`} aria-label={side ? (chat?.origin === "flow" ? "步驟" : chat?.origin === "lobby" ? "過程" : compose !== undefined && chat?.parent == null ? "對話" : "Thread") : "對話"}>
      <div className="ch-head">
        {lead}
        {side ? <h2 className="ch-title" tabIndex={-1}>{title ?? (chat ? <RefText value={chat.title} /> : missing ? "對話" : "…")}</h2> : <h1 className="ch-title">{chat ? <RefText value={chat.title} /> : missing ? "對話" : "…"}</h1>}
        {/* 對話的操作與檢視設定；執行中而輸入框有字時，停止也從這裡 */}
        <Menu label="對話操作" title="對話操作" buttonClass="icon-btn ch-menu" disabled={act.busy} button={act.busy && (doing === "close" || doing === "reopen") ? <Spinner size={16} /> : <Icon name="more" />}>
          {({ close }) => (
            <>
              {canStop(state) && (
                <>
                  <button type="button" role="menuitem" className="menu-item danger" disabled={act.busy} onClick={() => (close(true), askStop())}>
                    <Icon name="stop" />
                    停止
                  </button>
                  <div className="menu-sep" role="separator" />
                </>
              )}
              <button type="button" role="menuitemcheckbox" aria-checked={autoImages === "auto"} className="menu-item" onClick={() => setAutoImages(autoImages === "auto" ? "click" : "auto")}>
                <Icon name={autoImages === "auto" ? "check" : "eye"} />
                自動顯示圖片
              </button>
              <button type="button" role="menuitemcheckbox" aria-checked={tools === "shown"} className="menu-item" onClick={() => setTools(tools === "shown" ? "hidden" : "shown")}>
                <Icon name={tools === "shown" ? "check" : "tool"} />
                顯示所有 tool 呼叫
              </button>
              {(!browserOff || view.on) && (
                <button type="button" role="menuitemcheckbox" aria-checked={view.on} className="menu-item" onClick={() => (close(true), view.set(!view.on))}>
                  <Icon name={view.on ? "check" : "globe"} />
                  瀏覽器畫面
                </button>
              )}
              {!side && (
                <>
                  <div className="menu-sep" role="separator" />
                  <div className="menu-label" id={`cw-${id}`}>
                    內容寬度
                  </div>
                  <div role="group" aria-labelledby={`cw-${id}`}>
                    {CHAT_WIDTHS.map((w) => (
                      <button key={w} type="button" role="menuitemradio" aria-checked={w === width} className="menu-item" onClick={() => setWidth(w)}>
                        <Icon name={w === width ? "check" : WIDTH_ICON[w]} />
                        {WIDTH_LABEL[w]}
                      </button>
                    ))}
                  </div>
                </>
              )}
              {chat && (
                <>
                  <div className="menu-sep" role="separator" />
                  {side && (
                    <a role="menuitem" className="menu-item" href={href({ page: "chats", id })} onClick={() => close()}>
                      <Icon name="expand" />
                      開成整頁
                    </a>
                  )}
                  <NewWindowItem url={href({ page: "chats", id })} close={close} />
                  <a role="menuitem" className="menu-item" href={href({ page: "agent", name: chat.agent })} onClick={() => close()}>
                    <Icon name="bot" />
                    Agent：{clean(chat.agent)}
                  </a>
                  <a role="menuitem" className="menu-item" href={href({ page: "environment", name: chat.environment })} onClick={() => close()}>
                    <Icon name="box" />
                    環境：{clean(chat.environment)}
                  </a>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      close();
                      setUsage(true);
                    }}
                  >
                    <Icon name="chart" />
                    對話用量
                  </button>
                </>
              )}
              {chat && (
                <>
                  <div className="menu-sep" role="separator" />
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      close();
                      setRenaming(true);
                    }}
                  >
                    <Icon name="edit" />
                    改名
                  </button>
                </>
              )}
              {(canClose(state) || canReopen(state)) && <div className="menu-sep" role="separator" />}
              {canClose(state) && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    close();
                    setClosing(true);
                  }}
                >
                  封存
                </button>
              )}
              {canReopen(state) && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    close(true);
                    reopen();
                  }}
                >
                  取消封存
                </button>
              )}
            </>
          )}
        </Menu>
        <HostTag host={at} always={!side} />
        {chat && (
          <span className="ch-tags">
            <Dot tone={chatLabel(state).tone}>{chatLabel(state).text}</Dot>
            {chat.task_id !== null && (
              <a className="tag" href={href({ page: "tasks", id: chat.task_id })}>
                任務 #{chat.task_id}
              </a>
            )}
          </span>
        )}
        <span className="ch-tools">
          {chat && !canReopen(state) && <ChatWakes chat={id} />}
          {chat && side && !canReopen(state) && <JobsMenu key={id} chat={id} />}
          {tail}
        </span>
      </div>
      {chat && <PlanBar plan={chat.plan} id={id} live={planLive(state)} />}
      {chat && view.on && view.pane}
      <MessageBar error={act.error ?? turnAct.error ?? (missing || cutOff ? null : ev.error)} notice={act.notice} onClose={act.error || turnAct.error ? () => (act.setError(null), turnAct.setError(null)) : undefined} />
      {missing ? (
        <div className="ch-body">
          <InlineError error={ev.error} onRetry={ev.refresh} />
          <div className="empty-act">
            <a className="btn" href={href({ page: "chats", id: null })}>
              全部對話
            </a>
          </div>
        </div>
      ) : (
      <ThreadsOf.Provider value={known}>
      <MentionsOf.Provider value={mentions}>
      <SkillsOf.Provider value={skills}>
      <InLobby.Provider value={chat?.origin === "lobby"}>
      <CardChat.Provider value={side ? null : id}>
      <InChat.Provider value={id}>
      <BrowserOpener.Provider value={opener}>
        <Conversation key={id} onReply={canReply ? startReply : undefined} ev={ev} at={seekTo} onAt={onAt} sent={sent} agent={chat?.agent ?? ""} busy={act.busy} hideTools={tools !== "shown"} sideOf={sideOf} onPermit={permit} onPermitAll={permitAll} onAnswer={answer} tail={pendings} sending={waiting.some((x) => x.state !== "failed")} out={out} outDo={outDo} />
      </BrowserOpener.Provider>
      </InChat.Provider>
      </CardChat.Provider>
      </InLobby.Provider>
      </SkillsOf.Provider>
      </MentionsOf.Provider>
      </ThreadsOf.Provider>
      )}
      {chat && (
        <SendBox
          key={id}
          chat={chat}
          replies={replies}
          stop={canStop(state) ? { onStop: askStop, busy: act.busy && doing === "stop", disabled: act.busy } : undefined}
          busy={act.busy}
          turning={turnAct.busy}
          reopening={doing === "reopen"}
          onReopen={reopen}
          sentAfter={sentAfter}
          setSentAfter={setSentAfter}
          out={waiting.filter(inLine)}
          outDo={outDo}
          canReply={canReply}
          compose={compose}
          onSend={(text, now, reply) => say(text, now, true, reply, compose?.artifact)}
          onSendNow={(queue_id) => void post("/api/chats/send-now", { id, queue_id })}
          onFlow={(flow, text) => {
            setDoing(null);
            setSent((n) => n + 1);
            return post("/api/flows/start", { id: flow, text, chat: id });
          }}
          onTurn={(change) => {
            turning.current = turnAct.run(() => api("/api/chats/model", { method: "POST", body: { id, ...change } })).then((ok) => (ev.refresh(), ok));
          }}
          onUnqueue={(queue_id) => void post("/api/chats/unqueue", { id, queue_id }, "已取消排入的訊息")}
          onResumeNow={() => void post("/api/chats/resume_now", { id }, "已排定現在續跑")}
          onResumeCancel={() => void post("/api/chats/resume_cancel", { id }, "已取消續跑")}
          onRelease={() => void post("/api/settings/tool-scan/release", { chat: id }, "已解除")}
          onUnsend={(work) => void post("/api/chats/unsend", { id, work }, "已取消")}
        />
      )}
      <ChatUsageDialog open={usage && chat !== null && chat !== undefined} agent={chat?.agent ?? ""} id={id} threads={hasThreads(chat)} onClose={() => setUsage(false)} />
      <RenameChatDialog chat={renaming && chat ? chat : null} onClose={() => setRenaming(false)} onDone={() => ev.refresh()} />
      <Confirm
        message={closing ? "封存這段對話？" : null}
        title="封存對話"
        confirmLabel="封存"
        facts={[
          ["之後", "只能看；取消封存後可以再送出"],
          ...archiveTaskFacts(chat),
          ...(chat?.threads
            ? ([["Thread", "回合已結束的 Thread 一併封存，它們還沒結束的任務也一併結束"]] as [string, string][])
            : []),
          ["保留", "封存後 30 天刪除"],
        ]}
        onCancel={() => setClosing(false)}
        onConfirm={() => {
          setClosing(false);
          setDoing("close");
          void post("/api/chats/close", { id }, "已封存");
        }}
      />
      <Confirm
        message={stopping ? "停止這個回合？" : null}
        title="停止回合"
        confirmLabel="停止"
        danger
        facts={chat ? stopFacts(chat, task.data?.task?.status ?? null) : []}
        onCancel={() => setStopping(false)}
        onConfirm={() => {
          setStopping(false);
          stop();
        }}
      />
    </section>
  );
}

/** 對話中最多列出的待核准 (其餘以「還有 N 筆」帶過) */
const MAX_CHAT_APPROVALS = 3;

/** 其餘的核准：放得下左右分割時開在右分割 (`main`：右分割的 Thread 旁邊的主對話)，否則為這個 Agent 的待辦頁 */
export function approvalLink(chat: Pick<ChatView, "id" | "agent">, main: Pick<ChatView, "id"> | undefined, narrow: boolean, href: Href = localLink): string {
  return narrow ? href({ page: "approvals", filter: { ...APPROVAL_QUERY, agent: chat.agent } }) : href({ page: "chats", id: (main ?? chat).id, side: SIDE_APPROVALS });
}

/** 對話最後的待核准：這段對話的 Agent 等你核准的操作，直接在這裡處理 */
function ChatApprovals({ chat, side, beside }: { chat: ChatView; side: boolean; beside?: ChatView }) {
  const href = useHref();
  const narrow = useContext(NoSplit);
  const { data, reload } = useApi<ApprovalView[]>("/api/approvals?status=pending", { ...POLL, keep: true });
  const list = paneApprovals(chatApprovals(data, chat.agent), chat.agent, side, beside ?? null, chat.task_id);
  const held = withParent(data, chat.id);
  const act = useAction();
  const overview = useOverview();
  const flow = useApprovalFlow(act, () => {
    reload();
    overview.reload();
  });
  // 主對話剛核准、還沒生效的：倒數，可以取消
  const notices = useApi<NoticeView[]>(list.length > 0 ? "/api/notices" : null, { ...POLL, keep: true }).data;
  const [counting, setCounting] = useState(false);
  const now = useTick(counting ? 1000 : 15_000);
  const scheduled = scheduledApprovals(notices ?? [], Math.max(now, Date.now()));
  if (counting !== scheduled.size > 0) setCounting(scheduled.size > 0);
  const shown = list.slice(0, MAX_CHAT_APPROVALS);
  const { paused, box } = useRowGuard(shown.map((a) => String(a.id)));
  return (
    <>
      <MessageBar error={act.error} notice={act.notice} link={flow.link} onClose={act.error ? () => act.setError(null) : undefined} />
      {held.length > 0 && <HeldApprovals list={held} />}
      {list.length > 0 && (
        <div className="ch-permits ch-appr" role="group" aria-label="等你核准" tabIndex={-1} {...box}>
          <span className="sr-only" role="status">
            {list.length} 筆等你核准
          </span>
          {shown.map((a) => (
            <PendingCard key={a.id} a={a} now={now} scheduled={scheduled.get(a.id)} busy={act.busy} paused={paused} deciding={decidingOf(flow.deciding, a)} onDecide={(v) => flow.onDecide(a, v)} />
          ))}
          {list.length > shown.length && (
            // 右分割的 Thread：核准取代右分割，左側的主對話不變
            <a href={approvalLink(chat, side ? beside : undefined, narrow, href)}>還有 {list.length - shown.length} 筆</a>
          )}
        </div>
      )}
      {flow.dialogs}
    </>
  );
}

/** 主對話正在決定的核准：不提醒，只說明 Thread 在等什麼，也可以自己決定 */
function HeldApprovals({ list }: { list: readonly ApprovalView[] }) {
  const href = useHref();
  return (
    <div className="ch-appr held" role="group" aria-label="主對話決定中的核准">
      <div className="ch-appr-head">
        <Icon name="clock" size={16} />
        <span>{WITH_PARENT}</span>
      </div>
      <ul className="ch-appr-list">
        {list.map((a) => (
          <li key={a.id}>
            <Icon name={actionIcon(a.action, a.summary)} size={14} />
            <span className="ch-appr-act">{clean(actionLabel(a.action))}</span>
            <span className="ch-appr-sum" title={clean(a.summary)}>
              <ApprovalLine a={a} />
            </span>
            <a href={href({ page: "approvals", filter: { ...APPROVAL_QUERY, q: `#${a.id}` } })}>自己決定</a>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** 下一句：回合結束時送出；回合進行中送出的排入 (Agent 做完這一步就收到，收到前可取消或立即送出)。
 *  Enter 送出、Shift+Enter 換行 */
/** 等配額重置的對話：什麼時候續跑、Agent 的交接、立即續跑與取消 */
function QuotaWaitBar({ wait, busy, onNow, onCancel }: { wait: QuotaWaitView; busy: boolean; onNow: () => void; onCancel: () => void }) {
  const window = wait.window === "7d" ? "每週" : "5 小時";
  const why = wait.source === "agent" ? `${window}配額快用完，Agent 預約重置後續跑` : `${window}配額用完`;
  return (
    <div className="ch-quota" role="status">
      <Icon name="clock" size={14} />
      <span className="ch-quota-text">
        {why}，{formatMs(wait.resume_ms)} 自動續跑 ({wait.attempts}/3)
        {wait.note ? (
          <span className="ch-quota-note" title={clean(wait.note)}>
            交接：<RefText value={wait.note} />
          </span>
        ) : null}
      </span>
      <Btn disabled={busy} onClick={onNow}>
        立即續跑
      </Btn>
      <Btn disabled={busy} onClick={onCancel}>
        取消
      </Btn>
    </div>
  );
}

function ScanHoldBar({ why, busy, onRelease }: { why: string; busy: boolean; onRelease: () => void }) {
  return (
    <div className="ch-quota" role="status">
      <Icon name="shield" size={14} />
      <span className="ch-quota-text">
        push、留言等對外的動作都要你核准
        <span className="ch-quota-note" title={clean(heldText(why))}>
          {clean(heldText(why))}
        </span>
      </span>
      <Btn disabled={busy} onClick={onRelease}>
        解除
      </Btn>
    </div>
  );
}

function SendBox({ chat, compose, stop, canReply, replies, busy: acting, turning, reopening, sentAfter, setSentAfter, out, outDo, onSend, onSendNow, onFlow, onTurn, onUnqueue, onReopen, onResumeNow, onResumeCancel, onRelease, onUnsend }: { chat: ChatView; compose?: Compose; stop?: { onStop: () => void; busy: boolean; disabled: boolean }; /** 上次送出時是第幾回合 (null：還沒送、已取回) */ sentAfter: number | null; setSentAfter: (turn: number | null) => void; /** 送出中、會排入的 */ out: readonly Outgoing[]; outDo: OutgoingDo; replies: readonly string[]; busy: boolean; turning: boolean; reopening: boolean; onSend: (text: string, now: boolean, reply: ReplyTo | null) => void; /** 可以回覆某一則 */ canReply: boolean; onSendNow: (id: number) => void; onFlow: (flow: number, text: string) => Promise<boolean>; onTurn: (change: Partial<TurnChoice>) => void; onUnqueue: (id: number) => void; onReopen: () => void; onResumeNow: () => void; onResumeCancel: () => void; onRelease: () => void; onUnsend: (work: number) => void }) {
  const [text, setText] = useChatDraft(chat.id);
  const [err, setErr] = useState<string | null>(null);
  const [failed, setFailed] = useState(0);
  const suggested = useRef<HTMLDivElement>(null);
  // 已在哪個回合之後送出下一句：新的回合出現前收起建議的回答，不會連點送出兩句
  const busy = useSending(chat.id);
  const target = useReplying(chat.id);
  const to = canReply ? target : null;
  const ok = canType(chat.state);
  const queued = chat.queued ?? [];
  // `/流程`：Thread、流程的步驟與大廳的對話不能開始流程，照一般訊息送出
  const canFlow = useFeatures().on("flows") && (chat.parent ?? null) === null && chat.origin !== "flow" && chat.origin !== "lobby";
  const typing = canFlow && text.trimStart().startsWith("/");
  const flows = useApi<FlowList>(typing ? "/api/flows" : null);
  const attach = useComposerFiles(chat.id, setErr);
  const slash = useSlashMenu(chat.agent, text, typing ? (flows.data?.flows ?? NO_FLOWS) : NO_FLOWS, setText);
  /** `reply`：點了建議的回答，直接送出它；輸入框的草稿不動 */
  const submit = async (now = false, reply?: string) => {
    if (!ok || busy || (reply !== undefined && outgoing(chat.id).some((x) => x.state !== "failed"))) return;
    const extra = reply === undefined ? compose : undefined;
    const say = nfc(reply ?? extra?.wrap(text) ?? text);
    const cmd = canFlow ? flowCommand(say, flows.data?.flows ?? []) : null;
    const local = cmd === null ? checkMessage(say, attach.list.length) : attach.list.length > 0 ? "流程不能附檔案，請先移除" : to !== null ? "流程不能回覆訊息，請先取消回覆" : flows.data === null ? (flows.error ?? "還在讀取流程，請再送一次") : "error" in cmd ? cmd.error : null;
    setErr(local);
    if (local !== null) return;
    if (cmd === null || !("flow" in cmd)) {
      onSend(say, now && canStop(chat.state), reply === undefined ? to : null);
      if (reply === undefined) {
        setText("");
        setReplying(chat.id, null);
        extra?.onSent();
      }
      return;
    }
    const run = beginSend(chat.id);
    if (!run) return;
    setSentAfter(canSend(chat.state) ? chat.turn : null);
    // 先清空，等待期間可以接著打下一句；失敗時還原 (換到別的對話後才失敗也還原)
    const restore = takeChatDraft(chat.id);
    if (!(await onFlow(cmd.flow.id, cmd.text))) {
      restore();
      setSentAfter(null);
      setFailed((n) => n + 1);
    }
    run.end();
  };
  // 剛取消封存：按鈕換成輸入框，焦點跟著移過去
  const [reopened, setReopened] = useState(false);
  if (canReopen(chat.state)) {
    return (
      <div className="ch-send">
        <div className="ch-closed">
          <span>對話已封存</span>
          <Btn
            busy={acting && reopening}
            disabled={acting}
            onClick={() => {
              setReopened(true);
              onReopen();
            }}
          >
            取消封存
          </Btn>
        </div>
      </div>
    );
  }
  const wait = chat.quota_wait ?? null;
  const placeholder = wait
    ? "等配額重置：送出的訊息會在續跑時一起送出"
    : canSend(chat.state)
      ? `回覆 ${clean(chat.agent)}`
      : ok
        ? isTouch()
          ? "Agent 做完這一步就會收到"
          : `Enter 送出，Agent 做完這一步就會收到；${NOW_KEY} 立即中斷`
        : "這個狀態不能送出";
  return (
    <div className="ch-send" data-composer={chat.id}>
      {chat.scan_hold && <ScanHoldBar why={chat.scan_hold} busy={acting} onRelease={onRelease} />}
      {wait && <QuotaWaitBar wait={wait} busy={acting} onNow={onResumeNow} onCancel={onResumeCancel} />}
      {(chat.unsent ?? []).length > 0 && (
        <ul className="ch-queue" aria-label="等主機連上的工作">
          {chat.unsent!.map((w) => (
            <li key={w.id} className="ch-queued">
              <span className="ch-queued-tag">等 {clean(w.host)} 連上</span>
              <span className="ch-queued-text" title={clean(w.text)}>
                {w.agent !== undefined && <b>{clean(w.agent)} </b>}
                <RefText value={w.text} />
              </span>
              <button type="button" className="icon-btn sm" aria-label={`取消給 ${clean(w.host)} 的工作 ${w.id}`} title="取消" disabled={acting} onClick={() => onUnsend(w.id)}>
                <Icon name="x" size={14} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {queued.length + out.length > 0 && (
        <ul className="ch-queue" aria-label="排入的訊息">
          {queued.map((q) => {
            const asked = q.from ? { text: q.text, replies: [] } : splitReplies(q.text);
            const said = q.from ? { text: q.text, files: [] } : splitFiles(asked.text);
            return (
              <li key={q.id} className="ch-queued">
                <span className="ch-queued-tag">{q.from ? (chat.origin === "lobby" ? clean(q.from) : "主對話") : "還沒收到"}</span>
                <span className="ch-queued-text" title={clean(said.text)}>
                  {asked.replies.length > 0 && <Icon name="quote" size={12} />}
                  <RefText value={said.text} />
                  {said.files.length > 0 && <span className="dim">{` ${said.files.length} 個檔案`}</span>}
                </span>
                {!q.from && canStop(chat.state) && (
                  <Btn className="sm" disabled={acting} title="中斷目前的回合，立即送出" onClick={() => onSendNow(q.id)}>
                    立即送出
                  </Btn>
                )}
                <button type="button" className="icon-btn sm" aria-label={`取消排入的訊息 ${q.id}`} title="取消" onClick={() => onUnqueue(q.id)}>
                  <Icon name="x" size={14} />
                </button>
              </li>
            );
          })}
          {out.map((x) => (
            <li key={x.id} className="ch-queued">
              <SendMark state={x.state === "failed" ? "failed" : "sending"} why={x.error === null ? undefined : whyText(x.error)} />
              <span className="ch-queued-text" title={clean(x.text)}>
                <RefText value={x.text} />
                <OutgoingFiles id={x.id} />
              </span>
              <OutgoingActions x={x} {...outDo} />
            </li>
          ))}
        </ul>
      )}
      {/* 打了字就收起來：正在寫別的，不要誤點送出 */}
      {replies.length > 0 && canSend(chat.state) && text === "" && sentAfter !== chat.turn && (
        <div ref={suggested} className="ch-replies" role="group" aria-label="建議的回答">
          {replies.map((r) => (
            <button
              key={r}
              type="button"
              className="ch-reply"
              title="直接送出"
              disabled={busy || acting}
              onClick={() => {
                // 按鈕送出後消失，焦點移到輸入框 (觸控不移，免得跳出鍵盤)
                if (!isTouch()) suggested.current?.closest("[data-composer]")?.querySelector("textarea")?.focus();
                void submit(false, r);
              }}
            >
              {r}
            </button>
          ))}
        </div>
      )}
      <Composer
        value={text}
        onChange={setText}
        onSubmit={(now) => void submit(now)}
        files={attach}
        label="下一句"
        placeholder={placeholder}
        disabled={!ok}
        busy={busy}
        error={err}
        failed={failed}
        {...slash}
        autoFocus={reopened}
        stop={stop}
        send={compose?.send ?? undefined}
        above={<>{compose?.above}{to !== null && <Replying to={to} agent={chat.agent} onCancel={() => (setReplying(chat.id, null), composerOf(chat.id)?.focus())} />}</>}
        tools={
          <>
            <AgentName name={chat.agent} />
            <ModelMenu id={`m-${chat.id}`} agent={chat.agent} used={chat.model} value={{ model: chat.turn_model ?? null, effort: chat.effort ?? null }} disabled={turning} onPick={onTurn} />
          </>
        }
      />
    </div>
  );
}

// ---------------------------------------------------------------- 內容

/** 固定的函式 (呼叫時用最新的 `fn`)：給 memo 的元件，不因重新 render 而改變 */
function useStable<A extends unknown[]>(fn: (...a: A) => void): (...a: A) => void {
  const latest = useRef(fn);
  useLayoutEffect(() => {
    latest.current = fn;
  });
  return useCallback((...a: A) => latest.current(...a), []);
}

/** 沒送出的那一則：重試，或取回到輸入框 (`draft`；接在已打的文字前面) */
function useStableDo(box: string, draft: string, onTaken: () => void): OutgoingDo {
  const taken = useStable(onTaken);
  return useMemo(
    () => ({
      onRetry: (x) => retry(box, x),
      onTake: (x) => {
        const item = takeBack(box, x, draft);
        if (item === null) return;
        taken();
        if (item.reply && replying(draft) === null) setReplying(draft, item.reply);
        setChatDraft(draft, [item.text, chatDraft(draft)].filter((t) => t !== "").join("\n"));
        composerOf(draft)?.focus();
      },
    }),
    [box, draft, taken],
  );
}

/** 接近底部時才自動捲到最新 (往上看舊的內容時不打擾) */
const STICK_PX = 80;
/** 停止捲動後多久淡出捲軸 */
const SCROLLBAR_MS = 1000;

const NO_OUT: readonly Outgoing[] = [];
const NO_DO: OutgoingDo = { onRetry: () => {}, onTake: () => {} };

/** 為了捲到指定的位置，最多往前讀幾段 (再遠的由使用者自己往前讀) */
const SEEK_READS = 40;
/** 捲到的那一項標示多久 */
const SPOT_MS = 4000;

/** sent：在這裡送出過幾次 (增加時捲到最新) */
export const Conversation = memo(function Conversation({ onReply, ev, at = null, onAt, sent, agent, busy, hideTools, sideOf, onPermit, onPermitAll, onAnswer, tail, sending = false, out = NO_OUT, outDo = NO_DO }: { /** 按了訊息的「回覆」；不能回覆時省略 */ onReply?: (to: ReplyTo) => void; ev: ReturnType<typeof useChatEvents>; at?: number | null; onAt?: () => void; tail?: ReactNode; /** 有你的訊息正在送 (含會排入的)：選擇題算已回答 */ sending?: boolean; /** 送出中與沒送出的，接在最後 */ out?: readonly Outgoing[]; outDo?: OutgoingDo; sent: number; agent: string; busy: boolean; hideTools: boolean; sideOf?: (thread: string) => string; onPermit: (requestId: string, allow: boolean, grant?: PermitGrant) => void; onPermitAll: (requestIds: string[]) => void; onAnswer: (text: string) => void }) {
  // 完成未讀 (左側清單)：畫面上的對話 (含右分割的 Thread) 記為看過，含之後的更新
  const [, markSeen] = useSeen();
  const seenId = ev.chat?.id;
  const seenMs = ev.chat?.updated_ms;
  useEffect(() => {
    if (seenId !== undefined && seenMs !== undefined) markSeen(seenId, seenMs);
  }, [seenId, seenMs]);
  const grouped = useMemo(() => groupEvents(ev.events), [ev.events]);
  // 等回答的選擇題：Agent 還在做時也可以回答 (排入，Agent 做完目前這一步就收到)。分成好幾次呼叫的合併在最後一張一起回答。
  // 有你排入的訊息時視為已回答
  const asked = useMemo(() => questionCards(grouped), [grouped]);
  const answered = (ev.chat?.queued ?? []).some((m) => m.from == null) || sending;
  const working = ev.chat?.state === "running";
  const open = answered ? null : asked.open;
  const question = ev.chat && (canSend(ev.chat.state) || working) ? open : null;
  // 選到一半的回答：Agent 又問了一題、卡片換位置時還在；回答後清掉
  const kept = useMemo<KeptAnswers>(() => new Map(), [ev.chat?.id]);
  useEffect(() => {
    if (open === null) kept.clear();
  }, [open, kept]);
  // 還沒回答的權限詢問集中在最後
  const { items, permits } = useMemo(() => splitPermits(asked.merged.size === 0 ? grouped : grouped.filter((it) => !asked.merged.has(it.seq)), ev.chat), [grouped, asked, ev.chat]);
  // 開過 Thread 的對話：Thread 操作的 tool 折疊，留下 Thread 的通知與回覆
  const coordinator = (ev.chat?.threads ?? 0) > 0;
  // 回合結束：提到的檔案可能剛寫好或刪掉
  const wasWorking = useRef(working);
  useEffect(() => {
    if (wasWorking.current && !working) recheckFiles();
    wasWorking.current = working;
  }, [working]);
  const ask = permits.map((p) => p.request_id).join();
  // 主對話正在決定的不提醒
  const asks = permits.some((p) => p.with_parent !== true);
  const box = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  // 跟著最新內容捲動；離開底部時 away 記下當時的項目數 (顯示「回到最新」，之後多的為新內容)
  // 與畫面上的第一項 (新內容進來也不移走正在看的)
  const stick = useRef(true);
  const top = useRef(0);
  const [away, setAway] = useState<{ count: number; from: number } | null>(null);
  // 長的對話只把最後 shown 項放進 DOM；「顯示較早的」往前加 WINDOW 項，捲動位置維持在原本的內容
  const [shown, setShown] = useState(WINDOW);
  const from = away?.from ?? visibleFrom(items.length, shown);
  const now = useRef({ count: 0, from: 0 });
  now.current = { count: items.length, from };
  const setStick = (on: boolean) => {
    stick.current = on;
    setAway((a) => (on ? null : (a ?? now.current)));
  };
  // 捲動時顯示捲軸 (樣式見 .ch-body)，停下來後淡出
  const idle = useRef<ReturnType<typeof setTimeout>>(undefined);
  const showBar = (el: HTMLElement) => {
    clearTimeout(idle.current);
    el.dataset.scrolling = "";
    idle.current = setTimeout(() => delete el.dataset.scrolling, SCROLLBAR_MS);
  };
  useEffect(() => () => clearTimeout(idle.current), []);
  const atBottom = (el: HTMLElement) => el.scrollHeight - el.scrollTop - el.clientHeight < STICK_PX;
  const follow = () => {
    const el = box.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  };
  const toLatest = () => {
    setStick(true);
    follow();
  };
  const fromBottom = useRef<number | null>(null);
  // 往前加入之後：內容不到一頁高，或加入的都併進折疊列時，高度沒變、人還在底部，繼續跟著最新的 (加入的留在畫面上)
  const keepFollowing = () =>
    requestAnimationFrame(() => {
      if (!box.current || !atBottom(box.current)) return;
      setShown((n) => Math.max(n, now.current.count - now.current.from));
      setStick(true);
    });
  const [reading, setReading] = useState(false);
  // 往前讀一段：正在往上看時全部顯示，捲動位置維持在原本的內容；已回到最新時不移動
  const readOlder = async () => {
    stick.current = false;
    setAway((a) => a ?? now.current);
    setReading(true);
    setEarlier(true);
    const added = await ev.loadOlder(() => {
      const el = box.current;
      if (el && !stick.current) fromBottom.current = el.scrollHeight - el.scrollTop;
      before.current = { count: now.current.count, all: now.current.from === 0 };
    });
    setReading(false);
    if (!added) setEarlier(false);
    keepFollowing();
  };
  // 點了引用：捲到被回覆的那一則 (同 `at`)；再點一次時重新捲
  const [quoted, setQuoted] = useState<number | null>(null);
  const goal = at ?? quoted;
  const jumpTo = useCallback((seq: number) => {
    setSpot(null);
    setQuoted(seq);
  }, []);
  // 捲到 `goal`：還沒讀到時一段一段往前讀，讀到後把那一項放進畫面再捲過去
  const seek = useRef<{ at: number; reads: number } | null>(null);
  const [spot, setSpot] = useState<number | null>(null);
  // 剛捲到指定的位置：下面的卡片晚一點才讀到，這段時間靠近底部也不跟著捲
  const held = useRef(false);
  useEffect(() => {
    if (goal === null || ev.loading || reading || ev.events.length === 0) return;
    // 先顯示的是記住的內容，要找的還沒讀到
    if (!ev.synced && ev.events[ev.events.length - 1]!.seq < goal) return;
    if (seek.current?.at !== goal) seek.current = { at: goal, reads: 0 };
    if (ev.events[0]!.seq > goal && ev.older && seek.current.reads < SEEK_READS) {
      seek.current.reads += 1;
      void readOlder();
      return;
    }
    seek.current = null;
    let i = items.length - 1;
    while (i >= 0 && items[i]!.seq > goal) i--;
    if (i >= 0) {
      stick.current = false;
      held.current = true;
      const first = Math.max(0, Math.min(from, i - 2));
      setAway((a) => ({ count: a?.count ?? items.length, from: first }));
      setShown((n) => Math.max(n, items.length - first));
      setSpot(items[i]!.seq);
    }
    setQuoted(null);
    // 點引用不是網址指定的位置：不動網址 (旁邊開著的側欄留著)
    if (at !== null) onAt?.();
  }, [goal, ev.loading, ev.synced, reading, ev.events, ev.older]);
  useEffect(() => {
    if (spot === null) return;
    const el = box.current?.querySelector<HTMLElement>(`[data-seqs~="${spot}"]`);
    // 折疊的一組：先展開才看得到那一步
    const fold = el?.querySelector("details");
    if (fold) fold.open = true;
    el?.scrollIntoView({ block: "center" });
    el?.focus({ preventScroll: true });
    const id = window.setTimeout(() => setSpot(null), SPOT_MS);
    return () => {
      held.current = false;
      window.clearTimeout(id);
    };
  }, [spot]);
  // 往前讀到的加入之前：項目數，與是否全部都在畫面上
  const before = useRef<{ count: number; all: boolean } | null>(null);
  const firstSeq = ev.events[0]?.seq;
  // 正在加入較早的內容 (不讓螢幕閱讀器整串讀出)
  const [earlier, setEarlier] = useState(false);
  const reviews = useReviews().list;
  const host = useHost();
  const chatId = ev.chat?.id ?? "";
  const reviewed = useMemo(() => doneAt(reviews?.filter((c) => (c.host ?? null) === host) ?? null, chatId), [reviews, chatId, host]);
  // 這裡提出過的核准：處理完在原處留一行
  const requested = items.some((it) => askedApproval(it) !== null);
  const all = useApi<ApprovalView[]>(requested ? "/api/approvals?status=all" : null, { ...POLL, keep: true }).data;
  const decided = useMemo(() => decidedAt(items, all ?? []), [items, all]);
  // 第一次操作瀏覽器的地方放小畫面
  const browsing = useMemo(() => browserRuns(ev.events), [ev.events]);
  const rows = foldRows(items.slice(from), coordinator, from, hideTools, (it) => reviewed.has(savedReview(it) ?? 0) || decided.has(it.seq) || browsing.has(it.seq));
  const known = useRef<ReadonlyMap<string, string>>(new Map());
  const keyed = rowKeys(rows, known.current);
  useLayoutEffect(() => {
    known.current = keyed.known;
  });
  const sig = `${items.length}:${ev.chat?.state ?? ""}:${ask}`;
  useLayoutEffect(follow, [sig]);
  // 清單換成另一段：記下的位置已不對，回到最新
  useLayoutEffect(() => {
    if (ev.replaced === 0) return;
    setShown(WINDOW);
    toLatest();
  }, [ev.replaced]);
  useEffect(() => {
    if (away === null) ev.release();
  }, [away, ev.events, ev.release]);
  // 項目沒變而高度變了 (Thread 卡片、輸入區變高、視窗)：停在底部時維持貼底
  useLayoutEffect(() => {
    const el = box.current;
    if (!el || !content.current) return;
    const ro = new ResizeObserver(() => {
      if (stick.current) follow();
      else if (atBottom(el) && !held.current) setStick(true);
    });
    ro.observe(el);
    ro.observe(content.current);
    return () => ro.disconnect();
  }, []);
  useLayoutEffect(() => {
    if (sent > 0) toLatest();
  }, [sent]);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && fromBottom.current !== null) el.scrollTop = el.scrollHeight - fromBottom.current;
    fromBottom.current = null;
    // 往前加入的不算新內容
    const added = before.current === null ? 0 : items.length - before.current.count;
    // 讀取中回到底部過 (away 已清掉)：剛讀到的仍要在畫面上，不收進「顯示較早的」
    if (added > 0 && before.current?.all) setShown((n) => Math.max(n, items.length));
    before.current = null;
    if (added > 0) setAway((a) => (a ? { ...a, count: a.count + added } : a));
    setEarlier(false);
  }, [shown, firstSeq]);
  const replies = useMemo(() => ({ agent, start: onReply ?? null, jump: jumpTo }), [agent, onReply]);
  return (
    <div
      ref={box}
      className="ch-body"
      tabIndex={-1}
      aria-busy={ev.loading || undefined}
      onScroll={(e) => {
        const el = e.currentTarget;
        // 只有往上捲才算離開底部 (內容剛變長時的 scroll 事件不算)
        const up = el.scrollTop < top.current;
        top.current = el.scrollTop;
        // 在底部跟著新內容時不顯示
        if (up || !atBottom(el)) showBar(el);
        if (atBottom(el) && !held.current) setStick(true);
        else if (up) setStick(false);
      }}
      onClickCapture={(e) => {
        // 展開內容時停在原處，不捲到底
        if (e.target instanceof Element && e.target.closest("summary, [aria-expanded]")) setStick(false);
      }}
    >
      <div ref={content}>
      {ev.loading && items.length === 0 && <Waiting text="讀取對話中" />}
      {!ev.loading && items.length === 0 && out.length === 0 && <div className="empty">沒有內容</div>}
      {from > 0 && (
        <button
          type="button"
          className="linkbtn ch-earlier"
          onClick={() => {
            const el = box.current;
            if (el) fromBottom.current = el.scrollHeight - el.scrollTop;
            stick.current = false;
            setAway((a) => ({ count: a?.count ?? items.length, from: visibleFrom(from, WINDOW) }));
            setEarlier(true);
            setShown((n) => n + WINDOW);
            keepFollowing();
          }}
        >
          顯示較早的 {Math.min(from, WINDOW)} 項 (還有 {from} 項{ev.older ? "以上" : ""})
        </button>
      )}
      {from === 0 && ev.older && (
        <button type="button" className="linkbtn ch-earlier" disabled={reading} onClick={() => void readOlder()}>
          {reading ? "讀取中" : "讀取更早的內容"}
        </button>
      )}
      {from === 0 && !ev.older && !ev.loading && firstSeq !== undefined && firstSeq > 1 && <p className="ch-earlier dim">更早的內容已刪除 (每段對話保留最近約 256 MiB)</p>}
      <RepliesOf.Provider value={replies}>
      <ReviewsDone.Provider value={reviewed}>
      <Decided.Provider value={decided}>
      <FilesOf.Provider value={ev.chat?.id ?? null}>
      <div role="log" aria-label="訊息" aria-live={ev.loading || earlier ? "off" : "polite"} aria-relevant="additions">
      <ol className="ch-items">
        {rows.map((row, n) => {
          const i = row.index;
          const first = row.kind === "item" ? row.item : row.items[0];
          const seqs = row.kind === "item" ? [row.item.seq] : row.items.map((it) => it.seq);
          return (
          <li key={keyed.keys[n]} className={`${row.kind === "item" ? `ch-i ch-i-${row.item.kind}` : "ch-i ch-i-fold"}${seqs.includes(spot ?? 0) ? " ch-spot" : ""}`} data-seqs={spot === null ? undefined : seqs.join(" ")} tabIndex={spot === null ? undefined : -1}>
            {/* 每段回覆的開頭標出是哪個 Agent (同 Claude 網頁版的回覆開頭)；Thread 的回報自己寫了是誰，之後再標一次 */}
            {first?.kind !== "user" && first?.kind !== "notice" && agent !== "" && (i === 0 || items[i - 1]?.kind === "user" || items[i - 1]?.kind === "notice") && (
              <div className="ch-who">
                <AgentName name={agent} />
              </div>
            )}
            {row.kind === "item" ? (
              <ItemView chat={ev.chat?.id ?? ""} it={row.item} busy={busy && row.item.seq === question} sideOf={sideOf} chipOnly={hideTools} questions={asked.cards.get(row.item.seq)} asking={row.item.seq === open} answerable={row.item.seq === question} working={working && row.item.seq === question} kept={kept} onAnswer={onAnswer} bare={hideTools && browsing.has(row.item.seq)} />
            ) : (
              <details className="ch-quiet">
                <summary>
                  <Icon name="next" size={12} />
                  {foldLabel(row.items)}
                  <Took ms={tookTotal(row.items)} />
                </summary>
                {row.items.map((it) => (
                  <div key={it.seq} className={`ch-i-${it.kind}`}>
                    <ItemView chat={ev.chat?.id ?? ""} it={it} busy={false} />
                  </div>
                ))}
              </details>
            )}
            {row.kind === "item" && browsing.has(row.item.seq) && <BrowserLive chat={chatId} run={browsing.get(row.item.seq)!} live={browserLive(browsing.get(row.item.seq)!, ev.chat)} />}
          </li>
          );
        })}
        {out.map((x) => (
          <li key={x.id} className="ch-i ch-i-user">
            <OutgoingBubble x={x} {...outDo} />
          </li>
        ))}
      </ol>
      </div>
      </FilesOf.Provider>
      </Decided.Provider>
      </ReviewsDone.Provider>
      </RepliesOf.Provider>
      <ChatReviews chat={ev.chat?.id ?? ""} />
      {tail}
      {permits.length > 0 && <PermitGroup permits={permits} busy={busy} onPermit={onPermit} onPermitAll={onPermitAll} />}
      {ev.chat?.state === "running" && <RunningLine tool={runningTool(items)} />}
      {ev.chat && (ev.chat.state === "idle" || ev.chat.state === "review") && out.length === 0 && items.length > 0 && items[items.length - 1]!.kind !== "user" && (
        <p className="ch-run ch-ended" role="status">
          {stoppedItem(items[items.length - 1]) ? "等你的下一句" : <><Icon name="check" size={14} /> 回合結束，等你的下一句</>} · {formatMs(ev.chat.updated_ms)}
        </p>
      )}
      </div>
      {away !== null && (
        <div className="ch-latest">
          <Btn
            className={asks || items.length > away.count ? "sm new" : "sm"}
            onClick={() => {
              toLatest();
              // 按鈕隨即消失：焦點留在對話區
              box.current?.focus({ preventScroll: true });
            }}
          >
            <Icon name="down" size={14} />
            {asks ? "等你回答" : items.length > away.count ? "有新內容" : "回到最新"}
          </Btn>
        </div>
      )}
    </div>
  );
});

/** 回合進行中：執行中的 tool 與已執行的時間 (每秒更新) */
function RunningLine({ tool }: { tool: { tool: string; startedMs: number } | null }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (tool === null) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [tool]);
  return (
    <p className="ch-run dim">
      <Orbit /> {tool === null ? "執行中" : <>執行 <span className="mono">{tool.tool}</span> · {formatDuration(Math.max(0, (now - tool.startedMs) / 1000))}</>}
    </p>
  );
}

/** tool 執行了多久 */
function Took({ ms }: { ms: number | null }) {
  if (ms === null) return null;
  return (
    <span className="ch-took num" title="執行時間，含等你允許的時間">
      {formatTook(ms)}
    </span>
  );
}

/** 長內容：先顯示前段，按「顯示全部」展開 */
function LongPre({ text, className }: { text: string; className?: string }) {
  const [all, setAll] = useState(false);
  const p = preview(text);
  return (
    <>
      <pre className={className ? `pre ${className}` : "pre"}>{all || !p.more ? text : `${p.head}\n…`}</pre>
      {p.more && (
        <button type="button" className="linkbtn ch-more" aria-expanded={all} onClick={() => setAll((v) => !v)}>
          {all ? "收合" : "顯示全部"}
        </button>
      )}
    </>
  );
}

/** Agent 的回覆：https 網址、完整的 GitLab 參照 (`group/project!12`) 與提到的 Thread 成為連結 */
function ReplyMarkdown({ text }: { text: string }) {
  return <Markdown source={text} linkify mentions={useContext(MentionsOf)} paths />;
}

/** 主對話 (或大廳的 Agent) 傳來的：同 Agent 的回覆；其中引用你的話維持原文 */
function MainText({ text }: { text: string }) {
  const said = useMemo(() => splitQuote(text), [text]);
  return (
    <>
      {said.quote !== null && (
        <figure className="ch-quote">
          <figcaption>引用你說的話</figcaption>
          <blockquote>
            <SaidText text={said.quote} />
          </blockquote>
        </figure>
      )}
      {said.text !== "" && <ReplyMarkdown text={said.text} />}
    </>
  );
}

/** 你說的：原文，提到的 Thread 與 Skill 成為標籤 */
function SaidText({ text }: { text: string }) {
  return <MentionText text={text} mentions={useContext(MentionsOf)} skills={useContext(SkillsOf)} />;
}

/** 你送出的訊息：附加的檔案另外列出 */
function UserBubble({ it }: { it: Extract<Item, { kind: "user" }> }) {
  const { reaction } = it;
  const { replies, ...said } = useMemo(() => {
    const { text, replies } = splitReplies(it.text);
    return { ...splitFiles(text), replies };
  }, [it.text]);
  return (
    <>
      {replies.map((to, i) => (
        <ReplyQuote key={i} to={to} />
      ))}
      <div className="ch-bubble">
        {said.files.length > 0 && <SentFiles files={said.files} />}
        {said.text !== "" && <SaidText text={said.text} />}
        {reaction !== undefined && <Reacted r={reaction} />}
      </div>
      {(said.text !== "" || said.files.length > 0) && <MsgCopy text={said.text} it={it} />}
    </>
  );
}

/** 回覆與複製訊息 (原文)：在訊息下方 */
function MsgCopy({ text, it }: { text: string; it?: Item }) {
  const to = useMemo(() => (it === undefined ? null : replyTarget(it)), [it]);
  return (
    <span className="ch-copy">
      <ReplyButton to={to} />
      {text !== "" && <CopyButton text={text} label="訊息" />}
    </span>
  );
}

function Reacted({ r }: { r: string }) {
  return (
    <span className="ch-reaction" role="img" aria-label={r === "👀" ? "Agent：處理中" : r.startsWith("👍") ? "Agent：收到" : `Agent 的反應 ${r}`}>
      {r}
    </span>
  );
}

/** chipOnly：隱藏 tool 呼叫時，開了 Thread 的 spawn_thread 只留連結。內容沒變時不重畫 (sameProps) */
const NO_KEPT: KeptAnswers = new Map();

/** questions：這張選擇題的題目 (含合併進來的)；asking：還沒有下一句；answerable：可以回答；working：Agent 還在做 */
const ItemView = memo(function ItemView({ chat, it, busy, sideOf, chipOnly = false, questions: merged, asking = false, answerable = false, working = false, kept = NO_KEPT, onAnswer, bare = false }: { chat: string; it: Item; busy: boolean; /** 隱藏 tool 呼叫，只放瀏覽器的小畫面 */ bare?: boolean; sideOf?: (thread: string) => string; chipOnly?: boolean; questions?: Question[]; asking?: boolean; answerable?: boolean; working?: boolean; kept?: KeptAnswers; onAnswer?: (text: string) => void }) {
  const inLobby = useContext(InLobby);
  switch (it.kind) {
    case "user":
      return it.from === null ? (
        <UserBubble it={it} />
      ) : (
        <>
          <div className="ch-bubble from-main">
            <span className="ch-from">
              <Icon name="org" />
              {!inLobby && "主對話 "}
              <Txt value={it.from} />
              {inLobby && " 在大廳 @ 它"}
            </span>
            <MainText text={it.text} />
            {it.reaction !== undefined && <Reacted r={it.reaction} />}
          </div>
          <MsgCopy text={it.text} it={it} />
        </>
      );
    case "notice":
      return <Notice text={it.text} reaction={it.reaction} sideOf={sideOf} />;
    case "text":
      return (
        <div className="ch-text">
          {it.reply && <ReplyQuote to={it.reply} />}
          <ReplyMarkdown text={it.text} />
          {it.truncated && <p className="dim">{TRUNCATED_MARK}</p>}
          <MsgCopy text={it.text} it={it} />
        </div>
      );
    case "tool": {
      const questions = askQuestions(it);
      // key：題數變了 (載入更早的內容) 就重新開始，選擇不會對到別題
      if (questions !== null) return <QuestionCard key={(merged ?? questions).length} questions={merged ?? questions} open={asking} active={answerable && onAnswer !== undefined} waits={!working} busy={busy} kept={kept} onAnswer={(t) => (kept.clear(), onAnswer?.(t))} />;
      const spawned = spawnedThread(it);
      const noted = notedConfirmation(it);
      const saved = savedReview(it);
      const given = shownItem(it);
      return (
        <>
        {!bare && !(chipOnly && (spawned || noted || given || saved !== null || askedApproval(it) !== null)) && (
        <details className="ch-tool">
          <summary>
            <Icon name="next" size={12} />
            <strong>{it.tool === "" ? "tool 結果" : it.tool}</strong>
            <span className="mono ch-tool-s">{it.summary}</span>
            <span className="sp" />
            <Took ms={tookMs(it)} />
            {it.result === null ? <Spinner size={14} /> : it.result.error ? <span className="c-bad" role="img" aria-label="失敗"><Icon name="alert" size={14} /></span> : <span className="c-ok" role="img" aria-label="完成"><Icon name="check" size={14} /></span>}
          </summary>
          {it.input !== "" && <LongPre text={shown(it.input, it.inputTruncated)} />}
          {it.result && <LongPre text={shown(it.result.text, it.result.truncated)} className={it.result.error ? "ch-err" : undefined} />}
        </details>
        )}
        {spawned && <SpawnedThread {...spawned} sideOf={sideOf} />}
        {given && <ShownCard shown={given} />}
        {saved !== null && <ReviewResult id={saved} />}
        <ApprovalResult seq={it.seq} />
        {noted && <NotedConfirmation {...noted} />}
        </>
      );
    }
    case "permit":
      return <PermitCard it={it} permit={null} busy={false} />;
    case "end":
      if (stoppedItem(it)) {
        return (
          <div className="ch-end">
            <span>{reasonText(it.text)}</span>
          </div>
        );
      }
      return (
        <div className={it.error ? "ch-end bad" : "ch-end"}>
          <span>
            {it.error ? <BadText>回合失敗</BadText> : "回合結束"}
            {it.durationMs !== null && ` · ${formatDuration(it.durationMs / 1000)}`}
            {it.tokens !== null && ` · token ${compactCount(it.tokens.input)} / ${compactCount(it.tokens.output)}`}
          </span>
          {it.text !== "" && (it.error ? <LongPre text={shown(it.text, it.truncated)} className="ch-err" /> : (
            <details>
              <summary>結果</summary>
              <LongPre text={shown(it.text, it.truncated)} />
            </details>
          ))}
        </div>
      );
    case "images":
      return <ChatImages chat={chat} seq={it.seq} images={it.images} />;
    case "other":
      return <span className="dim">{it.name}</span>;
  }
}, sameProps);

/** 每次更新 groupEvents 都產生新的項目：項目比內容，其他比參考 */
function sameProps<P extends { it: Item }>(a: P, b: P): boolean {
  return (Object.keys({ ...a, ...b }) as (keyof P)[]).every((k) => (k === "it" ? sameItem(a.it, b.it) : Object.is(a[k], b[k])));
}

const PERMIT_TEXT: Record<Exclude<PermitState, "ask">, { text: string; tone: Tone }> = {
  allowed: { text: "已允許", tone: "ok" },
  denied: { text: "已拒絕", tone: "bad" },
  expired: { text: "沒有回答，已拒絕", tone: "bad" },
  void: { text: "回合已結束，視為拒絕", tone: "off" },
};

/** 權限詢問：tool 與輸入 (純文字)、允許與拒絕、剩餘時間；回答後顯示結果與時間 */
/** 允許並延長的選項 (只在可允許的詢問顯示) */
const GRANTS: { value: PermitGrant; label: string }[] = [
  { value: "hour", label: "允許 1 小時" },
  { value: "chat", label: "這段對話都允許" },
  { value: "always", label: "永久允許 (改為通知)" },
];
/** 詢問的說明：可延長時列出各選項的範圍 */
export const permitHelp = (grantable: boolean, queued = false, far = false) =>
  queued
    ? "Agent 還在做前一個。先允許後，輪到時內容完全相同才套用，不同就重新問你。\n要拒絕時，等輪到再回答，或停止回合。"
    : grantable
    ? `允許、拒絕：只有這一次。\n允許 1 小時：這個 Agent 的所有對話。\n這段對話都允許：最多 24 小時。\n${far ? "要永久允許時，到對話所在的主機改規則。" : "永久允許：所有 Agent，之後改為通知。"}\n10 分鐘沒有回答視為拒絕。`
    : "只有這一次。要一律允許時，改 Agent 的「Tool 權限」。\n10 分鐘沒有回答視為拒絕。";
export const GRANT_DONE: Record<PermitGrant, string> = { hour: "已允許 1 小時", chat: "這段對話都允許", always: "已永久允許，之後改為通知" };

/** 剛在這裡回答的詢問：卡片移回對話中的位置時，焦點跟著它 (讀出結果) */
let answeredHere: string | null = null;

/** 等你審查的留言，放在對話最後 (處理前一直看得到) */
function ChatReviews({ chat }: { chat: string }) {
  const host = useHost();
  const { list } = useReviews();
  const groups = useMemo(() => openGroups(list, chat).filter((g) => (g.items[0]!.host ?? null) === host), [list, chat, host]);
  if (groups.length === 0) return null;
  return (
    <div className="ch-permits">
      {groups.map((g) => (
        <ReviewCard key={g.key} group={g} />
      ))}
    </div>
  );
}

/** 對話 → 處理完的留言掛在哪一則 (整段對話算一次) */
const ReviewsDone = createContext<ReadonlyMap<number, Review[]>>(new Map());
function ReviewResult({ id }: { id: number }) {
  const items = useContext(ReviewsDone).get(id);
  return items ? <ReviewDone items={items} /> : null;
}

/** 處理完的核准：tool 呼叫的 seq → 那一筆 */
const Decided = createContext<ReadonlyMap<number, ApprovalView>>(new Map());
function ApprovalResult({ seq }: { seq: number }) {
  const a = useContext(Decided).get(seq);
  if (!a) return null;
  const l = approvalLabel(a.status);
  return (
    <p className="rv-line">
      <Icon name={a.status === "denied" || a.status === "expired" ? "x" : "check"} size={14} />
      <span>
        {l.text} <span className="dim">{clean(actionLabel(a.action))}</span> <ApprovalLine a={a} />
      </span>
    </p>
  );
}

/** 還沒回答的權限詢問，集中在對話最後；兩個以上時可以全部允許 */
export function PermitGroup({ permits, busy: acting, onPermit, onPermitAll }: { permits: PermitView[]; busy: boolean; onPermit: (requestId: string, allow: boolean, grant?: PermitGrant) => void; onPermitAll: (requestIds: string[]) => void }) {
  const [all, setAll] = useState(false);
  // 有詢問加入或離開 (下一個移上來、「全部允許」多了一個)：按鈕暫停一下，不會允許還沒看過的
  const rids = permits.map((p) => p.request_id);
  const { paused } = useRowGuard(rids, [rids.join()]);
  const busy = acting || paused;
  const ids = allowable(permits).map((p) => p.request_id);
  const early = permits.filter((p) => p.queued).length;
  const cut = permits.length - ids.length;
  // 等待中的都由主對話決定中
  const held = permits.filter((p) => !p.queued).every((p) => p.with_parent === true) && permits.some((p) => p.with_parent);
  return (
    <div className="ch-permits" role="group" aria-label={held ? "主對話決定中的權限詢問" : "等你回答的權限詢問"}>
      {permits.map((p) => (
        <PermitCard
          key={p.request_id}
          it={{ kind: "permit", seq: 0, rid: p.request_id, tool: clean(p.tool), input: "", truncated: p.truncated, allow: null, answeredMs: null, reason: "" }}
          permit={p}
          busy={busy}
          onPermit={(...a) => {
            setAll(false);
            onPermit(...a);
          }}
        />
      ))}
      {permits.length > 1 && (
        <div className="ch-permits-a">
          <span>
            <strong>{held ? `${permits.length} 個等主對話決定` : `${permits.length} 個等你回答`}</strong>
            <span className="dim">
              {early > 0 && ` · ${early} 個還沒輪到，可以先允許`}
              {cut > 0 && ` · ${cut} 個內容太長沒有完整顯示，要個別回答`}
            </span>
          </span>
          <span className="sp" />
          {ids.length > 1 && (
            <Btn
              primary
              busy={acting && all}
              disabled={busy}
              onClick={() => {
                setAll(true);
                onPermitAll(ids);
              }}
            >
              {cut > 0 ? `允許其他 ${ids.length} 個` : `全部允許 (${ids.length})`}
            </Btn>
          )}
        </div>
      )}
    </div>
  );
}

function PermitCard({ it, permit, busy, onPermit }: { it: Extract<Item, { kind: "permit" }>; permit: PermitView | null; busy: boolean; onPermit?: (requestId: string, allow: boolean, grant?: PermitGrant) => void }) {
  const can = useCanConfigure();
  const [now, setNow] = useState(() => Date.now());
  const live = permit !== null;
  useEffect(() => {
    if (!live) return;
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [live]);
  const st = permitState(it, live, now, permit && !permit.queued ? permit.expires_ms : null);
  // 按下的是哪一顆 (送出中只在那顆轉圈)
  const [answer, setAnswer] = useState<PermitGrant | "allow" | "deny" | null>(null);
  const answerWith = (allow: boolean, grant?: PermitGrant) => {
    if (!permit) return;
    setAnswer(grant ?? (allow ? "allow" : "deny"));
    answeredHere = permit.request_id;
    onPermit?.(permit.request_id, allow, grant);
  };
  // 按鈕隨回答消失：焦點移到對話中的這張卡片 (讀出結果)，其他的詢問就在後面
  const card = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    if (permit !== null || it.rid === undefined || it.rid !== answeredHere) return;
    answeredHere = null;
    if ((document.activeElement === null || document.activeElement === document.body)) card.current?.focus({ preventScroll: true });
  }, []);
  const input = permit ? permitInput(permit) : shown(it.input, it.truncated);
  const truncated = permit ? permit.truncated : it.truncated;
  const tool = permit ? clean(permit.tool) : it.tool;
  // Write、Edit、Bash：檔案內容與指令以原本的換行顯示 (截斷的 JSON 解析不了，照原樣)
  const sections = truncated ? null : permitSections(tool, permit ? permit.input : it.input);
  return (
    <section ref={card} tabIndex={-1} className={st === "ask" && !permit?.with_parent ? "ch-permit ask" : "ch-permit"} aria-label={st === "ask" ? "權限詢問" : `權限詢問：${PERMIT_TEXT[st].text}`}>
      <div className="ch-permit-h">
        {it.auto === undefined ? (
          <span>
            {permit?.queued ? "接著要執行" : "要執行"} <strong>{permit ? clean(permit.tool) : it.tool}</strong>{permit?.queued ? "，可以先允許" : " 嗎？"}
          </span>
        ) : (
          <span>
            <strong>{it.tool}</strong> 依先前的允許執行
          </span>
        )}
        <span className="sp" />
        {st === "ask" && permit?.with_parent && <span className="dim">{WITH_PARENT}</span>}
        {st === "ask" && permit && !permit.queued && (
          <span className="ch-left num" title={formatMs(permit.expires_ms)}>
            剩 {countdown(permit.expires_ms, now)}
          </span>
        )}
      </div>
      {permit?.scan !== undefined && <p className="ch-permit-sec">{clean(scanWhy(permit.scan))}</p>}
      {sections ? (
        <>
          {sections.map((sec, i) =>
            sec.code ? (
              <div key={i} className="ch-permit-sec">
                <span className="dim">{sec.label}</span>
                <LongPre text={sec.text} />
              </div>
            ) : (
              <p key={i} className="ch-permit-sec">
                <span className="dim">{sec.label}</span> <span className="mono">{sec.text}</span>
              </p>
            ),
          )}
          <details className="ch-permit-raw">
            <summary>完整輸入</summary>
            <LongPre text={input} />
          </details>
        </>
      ) : (
        input !== "" && <LongPre text={input} />
      )}
      {permit?.truncated && (
        <p className="dim ch-sha">
          完整輸入的 SHA-256 <span className="mono">{clean(permit.sha256)}</span>
        </p>
      )}
      {st === "ask" && permit ? (
        <div className="ch-permit-a">
          {!permit.queued && (
            <Btn busy={busy && answer === "deny"} disabled={busy} onClick={() => answerWith(false)}>
              拒絕
            </Btn>
          )}
          <Btn primary busy={busy && answer === "allow"} disabled={busy} onClick={() => answerWith(true)}>
            允許
          </Btn>
          {permit.grantable &&
            GRANTS.filter((g) => can || g.value !== "always").map((g) => (
              <Btn key={g.value} busy={busy && answer === g.value} disabled={busy} onClick={() => answerWith(true, g.value)}>
                {g.label}
              </Btn>
            ))}
          <span className="sp" />
          <InfoTip id={`permit-${permit.request_id}`} text={permitHelp(Boolean(permit.grantable), permit.queued, !can)} />
        </div>
      ) : (
        st !== "ask" && (
          <p className="ch-permit-r">
            <Dot tone={PERMIT_TEXT[st].tone}>{it.auto === undefined ? PERMIT_TEXT[st].text : "已自動允許"}</Dot>
            {it.auto !== undefined && (
              <span className="dim">
                {" "}
                · 規則 <span className="mono">{it.auto}</span>
              </span>
            )}
            {it.by !== undefined && (
              <span className="dim">
                {" "}
                · 主對話 <Txt value={it.by} /> 代你決定
              </span>
            )}
            {it.answeredMs !== null && <span className="dim"> · {shortTime(it.answeredMs)}</span>}
          </p>
        )
      )}
    </section>
  );
}
