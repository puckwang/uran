// 對話頁 (#/chats[/<id>|/new]，docs/web/chats.md)：全部對話 (未封存、已封存兩群) 與單一對話：對話 (即時更新、權限詢問、下一句)；
// 新對話與 Claude 網頁版相同：在右側直接輸入第一句 (選 Agent)，送出後開始。Agent 以頭像的顏色與名稱區分

import { createContext, memo, useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { api } from "../api/client";
import type { FlowBrief, FlowList, AgentDetail, ApprovalView, ChatList, ChatStarted, ChatView, ConfigView, PermitGrant, PermitView, QuotaWaitView, ScheduleView, SlashCommand, SlashCommands, TaskDetail, ThreadList } from "../api/types";
import { AgentAvatar, AgentName } from "../components/AgentAvatar";
import { errText, openStarted, useAgentList, useMounted } from "../components/ChatDialogs";
import { ChatImages, SentFiles } from "../components/ChatImages";
import { BrowserPane } from "../components/BrowserPane";
import { RenameChatDialog } from "../components/ChatMenu";
import { Composer, isTouch, NOW_KEY, sendsOnEnter, type ComposerFiles } from "../components/Composer";
import { FlowCard } from "../components/FlowCard";
import { useSlashMenu } from "../components/SlashMenu";
import { chatRing, threadsWaiting, waitingFirst } from "../components/NavChats";
import { Icon, type IconName } from "../components/Icon";
import { NewWindowItem } from "../components/NewWindowItem";
import { Menu } from "../components/Menu";
import { PlanBar } from "../components/PlanBar";
import { announce } from "../lib/announce";
import { addAttachments, attachments, beginSend, clearAttachments, removeAttachment, sendFailed, uploadAll, useAttachments, useSending } from "../lib/attachments";
import { cacheImage, uploadedImage } from "../lib/chatImages";
import { planFraction, planText } from "../lib/plan";
import { boardVisible, ChatAvatar, ThreadBoard, ThreadBoardToggle, ThreadPlanCard } from "../components/ThreadBoard";
import { MentionText } from "../components/ThreadMention";
import { POLL } from "../components/OverviewContext";
import { Select } from "../components/Select";
import { BadText, Btn, Confirm, CopyButton, Dot, Dropdown, InfoTip, InlineError, MessageBar, SearchBox, Spinner, Tip, Txt, When, type Tone } from "../components/ui";
import { compactCount } from "../lib/board";
import { archivedOpen, CHAT_WIDTHS, chatBrowserAt, chatBrowserWidth, chatImagesAuto, chatSideWidth, chatToolsShown, chatWidth, threadBoardShown, type ChatWidth, type SideWidth } from "../lib/prefs";
import {
  noticeLines,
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
  spawnedThread,
  askQuestions,
  answerText,
  questionCards,
  MAX_OTHER_CHARS,
  withOther,
  type Question,
  foldRows,
  rowKeys,
  foldLabel,
  canSend,
  canType,
  canStop,
  clampSideWidth,
  sideRoom,
  checkChatText,
  countdown,
  SIDE_WIDTH,
  groupEvents,
  permitInput,
  permitSections,
  permitState,
  splitFiles,
  splitPermits,
  preview,
  shown,
  stepSideWidth,
  TRUNCATED_MARK,
  visibleFrom,
  WINDOW,
  nestThreads,
  type ChatGroup,
  type Item,
  type PermitState,
} from "../lib/chat";
import { flowCommand } from "../lib/flows";
import { askedBrowser, takeAsked } from "../lib/browserView";
import { closeConfirmations, openConfirmations, useConfirmPanel } from "../lib/confirmations";
import { chatDraft, markSending, NEW, NEW_AGENT, setChatDraft, takeChatDraft, useChatDraft } from "../lib/chatDrafts";
import { useVolatile } from "../lib/unsaved";
import { formatMs, query, shortTime } from "../lib/format";
import { chatLabel } from "../lib/labels";
import { Markdown } from "../lib/markdown";
import { mentionsOf, NO_MENTIONS, type Mentions } from "../lib/mentions";
import { wakesOf } from "../lib/schedules";
import { APPROVAL_QUERY, go, href, parseRoute, SIDE_APPROVALS } from "../lib/router";
import { Approvals } from "./Approvals";
import { actionIcon, actionLabel, chatApprovals, paneApprovals } from "../lib/approvals";
import { approvalLine } from "../lib/approvalText";
import { setRootVar } from "../lib/rootVars";
import { usePageDetail } from "../lib/pageTitle";
import { clean } from "../lib/text";
import { nfc } from "../lib/validate";
import { TICK_MS, useTick } from "../lib/stamp";
import { useRowGuard } from "../lib/useRowGuard";
import { useSeen } from "../lib/unread";
import { modeTags } from "../lib/modes";
import { useAgentModes } from "../lib/useAgentModes";
import { useAction, useApi } from "../lib/useApi";
import { useChatEvents } from "../lib/useChat";
import { formatDuration } from "../lib/usage";
import { isNarrow, useNarrow, useTight } from "../lib/viewport";


const WIDTH_LABEL: Record<ChatWidth, string> = { narrow: "窄", normal: "標準", wide: "寬", full: "全寬" };
const WIDTH_ICON: Record<ChatWidth, IconName> = { narrow: "shrink", normal: "doc", wide: "expand", full: "expand" };

/** 清單的一列：標題、狀態 · Agent · 來源 · 最後活動 */
function ChatRow({ c, on, now, threads, fold, nested = false }: { c: ChatView; on: boolean; now: number; threads: number; fold?: ReactNode; nested?: boolean }) {
  const l = chatLabel(c.state);
  return (
    <li className={nested ? "ch-nested" : undefined}>
      {fold}
      <a href={href({ page: "chats", id: c.id })} className={on ? "ch-row on" : "ch-row"} aria-current={on ? "page" : undefined}>
        <ChatAvatar agent={c.agent} threads={threads} ring={chatRing(c.state)} progress={planFraction(c.plan)} />
        <span className="ch-row-c">
        <span className="ch-row-t" title={clean(c.title)}>
          <Txt value={c.title} />
        </span>
        <span className="ch-row-m">
          <Dot tone={l.tone}>{l.text}</Dot>
          {planText(c.plan) !== "" && <span className="sr-only">{planText(c.plan)}</span>}
          <span>· {clean(c.agent)}</span>
          {c.origin === "auto" && <span>· Auto</span>}
          {c.origin === "flow" && <span>· 流程</span>}
          {threads > 0 && <span>· {threads} 段 Thread</span>}
          {(c.parent ?? null) !== null && !nested && <span>· Thread</span>}
          {c.task_id !== null && <span>· #{c.task_id}</span>}
          <span>· <When ts={c.updated_ms} now={now} /></span>
        </span>
        </span>
      </a>
    </li>
  );
}

/** 一組：對話與縮排在底下的 Thread。預設收合；開啟的是這組的對話，或有 Thread 等你回答時展開 */
function ChatGroupRows({ group, id, now, threads }: { group: ChatGroup<ChatView>; id: string | null; now: number; threads: number }) {
  const { chat, threads: rows } = group;
  const auto = chat.id === id || rows.some((t) => t.id === id || t.state === "waiting");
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
      <ChatRow c={chat} on={chat.id === id} now={now} threads={threads} fold={fold} />
      {open && rows.map((t) => <ChatRow key={t.id} c={t} on={t.id === id} now={now} threads={0} nested />)}
    </>
  );
}

/** 右分割與主對話之間的分隔線：拖拉或 ←→、Home、End 調整右分割的寬度，連點兩下回到預設 */
function SideSplitter({ store }: { store: SideWidth }) {
  const [width, setWidth] = store.use();
  const ref = useRef<HTMLDivElement>(null);
  const drag = useRef<{ x: number; w: number; now: number } | null>(null);
  // 視窗放不下存下來的寬度時以放得下的為準 (偏好不改，視窗變寬後恢復)
  const [room, setRoom] = useState<number>(SIDE_WIDTH.max);
  useLayoutEffect(() => {
    const wrap = ref.current?.parentElement;
    if (!wrap) return;
    const measure = () => setRoom(sideRoom(wrap.clientWidth));
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(wrap);
    return () => ro.disconnect();
  }, []);
  const shown = Math.min(width, room);
  const show = (w: number) => setRootVar("--ch-side-w", w);
  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { x: e.clientX, w: shown, now: shown };
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    // 分隔線在右分割的左邊：往左拖變寬
    d.now = Math.min(room, clampSideWidth(d.w - (e.clientX - d.x)));
    show(d.now);
  };
  const up = () => {
    const d = drag.current;
    drag.current = null;
    if (d && d.now !== d.w) setWidth(d.now);
  };
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    // ← 讓右分割變寬
    const k = e.key === "ArrowLeft" ? "ArrowRight" : e.key === "ArrowRight" ? "ArrowLeft" : e.key;
    const next = stepSideWidth(shown, k);
    if (next === null) return;
    e.preventDefault();
    setWidth(Math.min(room, next));
  };
  return (
    <div
      ref={ref}
      className="ch-sep"
      role="separator"
      aria-orientation="vertical"
      aria-label="右分割的寬度"
      aria-controls="ch-side"
      aria-valuemin={Math.min(SIDE_WIDTH.min, room)}
      aria-valuemax={room}
      aria-valuenow={shown}
      tabIndex={0}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={up}
      onDoubleClick={() => setWidth(store.initial)}
      onKeyDown={key}
    />
  );
}

export function Chats({ id, side = null, compose }: { id: string | null; side?: string | null; compose?: { agent: string | null } }) {
  if (compose) return <NewChatPage agent={compose.agent} />;
  if (id === null) return <AllChats />;
  return <ChatPage key={id} id={id} side={side} />;
}

/** 新增對話 (#/chats/new)：沒有其他東西，只有第一句 */
function NewChatPage({ agent }: { agent: string | null }) {
  return (
    <div className="page ch-page">
      <div className="ch-wrap">
        <NewChatPane key={`new:${agent ?? ""}`} want={agent} entry="new" />
      </div>
    </div>
  );
}

/** 全部對話 (#/chats)：放大顯示的對話清單。未封存與已封存 (預設收合) 兩群；依 Agent 篩選、搜尋標題；Thread 縮排在主對話底下 */
function AllChats() {
  const list = useApi<ChatList>("/api/chats?status=all", { ...POLL, keep: true });
  const [agent, setAgent] = useState("");
  const [q, setQ] = useState("");
  const [arch, setArch] = archivedOpen.use();
  // 流程的步驟從進度卡或流程頁開啟；等你回答的照樣列出 (鈴鐺的「回答」連到這裡)
  const all = (list.data?.chats ?? []).filter((c) => c.origin !== "flow" || c.state === "waiting");
  const agents = [...new Set(all.map((c) => c.agent))].sort();
  const pick = agents.includes(agent) ? agent : "";
  const needle = q.trim().toLowerCase();
  const rows = all.filter((c) => (pick === "" || c.agent === pick) && (needle === "" || clean(c.title).toLowerCase().includes(needle)));
  // 等你回答的 (含 Thread 在等的主對話) 排在最前：鈴鐺的「回答」連到這裡
  const waits = threadsWaiting(rows);
  const groups = waitingFirst(nestThreads(rows), (g) => g.chat.state === "waiting" || waits.has(g.chat.id));
  const open = groups.filter((g) => g.chat.state !== "closed");
  const archived = groups.filter((g) => g.chat.state === "closed");
  // 相對時間每分鐘前進
  useTick(TICK_MS);
  const now = Date.now();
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
        <SearchBox className="ch-all-q" value={q} onChange={setQ} placeholder="搜尋標題" />
        {(agents.length > 1 || pick !== "") && (
          <Dropdown label="Agent" value={pick} options={[{ value: "", label: "全部" }, ...agents.map((a) => ({ value: a, label: clean(a) }))]} onChange={setAgent} />
        )}
        {list.data?.truncated && <Tip text={`只列出最近有活動的 ${all.length} 段，較舊的對話以網址開啟`} />}
      </div>
      {list.error && (
        <p>
          <BadText>
            <Txt value={list.error} />
          </BadText>
        </p>
      )}
      {list.initial && <span className="skel skel-line" aria-hidden="true" />}
      {list.data && open.length === 0 && <div className="empty">{all.length === 0 ? "沒有對話" : rows.length === 0 ? "沒有符合的對話" : "沒有未封存的對話"}</div>}
      <div className="ch-all-b">
      <ul className="ch-rows ch-all-rows" aria-label="對話">
        {open.map((g) => (
          <ChatGroupRows key={g.chat.id} group={g} id={null} now={now} threads={g.chat.threads ?? 0} />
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
                <ChatGroupRows key={g.chat.id} group={g} id={null} now={now} threads={g.chat.threads ?? 0} />
              ))}
            </ul>
          )}
        </section>
      )}
      </div>
    </div>
  );
}

/** 放不下左右分割 (窄螢幕，或對話區太窄) */
const NoSplit = createContext(false);
/** 主對話的 Thread (Thread 通知以標題與頭像顯示) */
const ThreadsOf = createContext<readonly ChatView[]>([]);
/** 對話文字中提到時標示的 Thread (標題與 id 沒變時為同一個物件，不重新解析文字) */
const MentionsOf = createContext<Mentions>(NO_MENTIONS);
/** 設定的 gitlab.url (對話中的 GitLab 參照換成連結；未設定時為 null) */
const GitlabUrl = createContext<string | null>(null);

/** 進度卡的步驟在哪段對話的右分割開啟；右分割裡的對話為 null (開整頁) */
const CardChat = createContext<string | null>(null);

/** Thread 通知：頭像、Thread 標題與狀態 (點開在右分割)；其他通知照原文 */
function Notice({ text, sideOf }: { text: string; sideOf?: (thread: string) => string }) {
  const threads = useContext(ThreadsOf);
  const main = useContext(CardChat);
  const narrow = useContext(NoSplit);
  const lines = noticeLines(text);
  if (lines[0]?.kind === "run" && lines[0].state === "start") {
    return <FlowCard id={lines[0].id} name={lines[0].title} open={(c) => href(narrow || main === null ? { page: "chats", id: c } : { page: "chats", id: main, side: c })} />;
  }
  if (lines[0]?.kind === "unsent") {
    return (
      <div className="ch-bubble">
        <span className="ch-from">沒有送出</span>
        {lines[0].text}
        <MsgCopy text={lines[0].text} />
      </div>
    );
  }
  return (
    <div className="ch-notice">
      {lines.map((l, i) => {
        if (l.kind === "run") {
          return (
            <p key={i} className="ch-timed">
              <Icon name="flow" size={14} />
              <span>
                {l.state === "done" ? "流程完成" : l.state === "stopped" ? "流程停止" : "流程開始"}：<Txt value={l.title} />
              </span>
            </p>
          );
        }
        if (l.kind === "schedule" || l.kind === "flow" || l.kind === "wake" || l.kind === "watch") {
          return (
            <p key={i} className="ch-timed">
              <Icon name={l.kind === "schedule" ? "clock" : l.kind === "flow" ? "flow" : "bell"} size={14} />
              <span>
                {l.kind === "schedule" ? "排程" : l.kind === "flow" ? "流程的步驟" : l.kind === "watch" ? "盯的 MR 有變動" : "Agent 設定的喚醒"}：<Txt value={l.title} />
              </span>
            </p>
          );
        }
        if (l.kind !== "thread" && l.kind !== "peer") return <p key={i}>{l.text}</p>;
        const t = threads.find((c) => c.id === l.id);
        if (l.kind === "peer") {
          return (
            <div key={i} className="ch-peer">
              <a className="ch-wake" href={sideOf ? sideOf(l.id) : href({ page: "chats", id: l.id })}>
                {t && <AgentAvatar name={t.agent} size="sm" />}
                <span className="ch-wake-t">{t ? <Txt value={t.title} /> : "Thread"}</span>
                <Dot tone="off">傳來訊息</Dot>
              </a>
              <p className="ch-peer-t">{l.text}</p>
            </div>
          );
        }
        const label = WAKE_TEXT[l.state];
        return (
          <a key={i} className="ch-wake" href={sideOf ? sideOf(l.id) : href({ page: "chats", id: l.id })}>
            {t && <AgentAvatar name={t.agent} size="sm" />}
            <span className="ch-wake-t">{t ? <Txt value={t.title} /> : "Thread"}</span>
            <Dot tone={l.state === "failed" ? "bad" : l.state === "waiting" || l.state === "approval" ? "warn" : l.state === "review" ? "ok" : "off"}>{label}</Dot>
          </a>
        );
      })}
    </div>
  );
}

/** 開出的 Thread：在主對話的 Thread 清單裡時為卡片 (狀態與計畫的勾選清單)，否則 (還沒讀到、清單截斷) 為連結 */
function SpawnedThread({ id, agent, link }: { id: string; agent: string; link: string }) {
  const t = useContext(ThreadsOf).find((c) => c.id === id);
  if (t) return <ThreadPlanCard c={t} link={link} />;
  return (
    <a className="co-chip" href={link}>
      <Icon name="org" size={14} />
      開了 Thread{agent !== "" && <> · <AgentName name={agent} /></>}
      <Icon name="next" size={12} />
    </a>
  );
}

/** 左右分割需要的寬度 (主對話與右分割各至少 320px) */
const SPLIT_MIN = 2 * SIDE_WIDTH.min;

/** 單一對話 (#/chats/<id>[?side=<Thread id>])：主對話開過 Thread 時，右邊為 Thread 面板或點選的 Thread (左右分割) */
function ChatPage({ id, side }: { id: string; side: string | null }) {
  const [current, setCurrent] = useState<ChatView | null>(null);
  usePageDetail(current ? clean(current.title) : "");
  // 開過 Thread 的對話 (含自己也開了 Thread 的 Thread) 才有面板；沒開過的只有回上一層的連結
  const boardMain = current && (current.threads ?? 0) > 0 ? current.id : null;
  const parent = current?.parent ?? null;
  const flow = current?.flow ?? null;
  const [boardPref, setBoardPref] = threadBoardShown.use();
  const board = useApi<ThreadList>(boardMain === null ? null : `/api/chats/threads${query({ id: boardMain })}`, { ...POLL, keep: true, keepKey: boardMain ?? "" });
  const threads = board.data?.threads ?? [];
  const wrap = useRef<HTMLDivElement>(null);
  // 視窗或這一區放不下左右分割 (平板開著導覽)
  const tight = useTight(wrap, SPLIT_MIN);
  const narrow = useNarrow() || tight;
  // 待確認的側欄與右分割一次只開一個：後開的為準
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
    // 待確認的側欄剛關閉時，`tight` 還是側欄佔著寬度時量的：以現在的寬度為準
    if (narrow && !isNarrow() && (wrap.current?.clientWidth ?? 0) >= SPLIT_MIN) return;
    if (narrow && !confirming && side !== null) go(side === SIDE_APPROVALS ? { page: "approvals", filter: APPROVAL_QUERY } : { page: "chats", id: side }, true);
  }, [narrow, side, confirming]);
  // 瀏覽器畫面：預設在右邊。右邊開著 Thread、核准或待確認時移到上方，兩個都看得到；窄螢幕一律在上方
  const [browser, setBrowser] = useState(false);
  const [browserAt, setBrowserAt] = chatBrowserAt.use();
  const browserRight = browser && browserAt === "right" && !narrow && !confirming && side === null;
  const boardShown = !narrow && !confirming && boardMain === id && side === null && !browserRight && boardVisible(boardPref, threads);
  const split = !narrow && (side !== null || boardShown || browserRight);
  const sideWidth = browserRight ? chatBrowserWidth : chatSideWidth;
  const [width] = sideWidth.use();
  useLayoutEffect(() => setRootVar("--ch-side-w", width), [width]);
  const moveBrowser = () => {
    if (browserRight) return setBrowserAt("top");
    setBrowserAt("right");
    if (confirming) closeConfirmations();
    if (side !== null) go({ page: "chats", id });
  };
  const browserPane = (
    <BrowserPane
      chat={id}
      side={browserRight}
      onMove={narrow ? undefined : moveBrowser}
      onClose={() => {
        setBrowser(false);
        // 關閉鈕跟著消失：焦點回到打開它的選單
        wrap.current?.querySelector<HTMLElement>(".ch-menu")?.focus();
      }}
    />
  );
  // 右分割開關時，按下的連結跟著面板消失：開啟時焦點移到右分割的標題，關閉時回到對應的 Thread 卡片 (同 Blade)
  const lastSide = useRef(side);
  useEffect(() => {
    const from = lastSide.current;
    lastSide.current = side;
    if (from === side || narrow) return;
    const lost = document.activeElement === null || document.activeElement === document.body;
    if (side !== null) {
      // 頂列的核准按鈕留著焦點 (再按一次關閉)
      if (lost || !document.activeElement?.closest(".hdr")) document.querySelector<HTMLElement>("#ch-side h2")?.focus({ preventScroll: true });
      return;
    }
    if (!lost) return;
    const link = CSS.escape(href({ page: "chats", id, side: from }));
    for (const el of [`a.co-card[href="${link}"]`, `.ch-wrap a[href="${link}"]`, ".co-toggle", ".ch-body"]) {
      const to = document.querySelector<HTMLElement>(el);
      if (to) return to.focus();
    }
  }, [side, narrow, id]);
  const openSide = useCallback((t: string) => href({ page: "chats", id, side: t }), [id]);
  const sideOf = boardMain === id ? openSide : undefined;
  return (
    <NoSplit.Provider value={narrow}>
    <ThreadsOf.Provider value={threads}>
      <div className="page ch-page">
        <div ref={wrap} className={split ? "ch-wrap split" : "ch-wrap"}>
          <ChatPane
            id={id}
            onChat={setCurrent}
            browser={{ on: browser, set: setBrowser, pane: browserRight ? null : browserPane }}
            beside={split && side !== null ? threads.find((t) => t.id === side) : undefined}
            sideOf={sideOf}
            lead={
              parent !== null ? (
                <a className="btn sm co-back" href={href({ page: "chats", id: parent })} title="回到主對話">
                  <Icon name="prev" />
                  主對話
                </a>
              ) : flow !== null ? (
                <a className="btn sm co-back" href={href((flow.chat ?? null) !== null ? { page: "chats", id: flow.chat! } : { page: "flows", open: { kind: "run", id: flow.run } })} title={(flow.chat ?? null) !== null ? "回到開始流程的對話" : "回到這次執行"}>
                  <Icon name="prev" />
                  {(flow.chat ?? null) !== null ? "對話" : "流程"}
                </a>
              ) : null
            }
            tail={boardMain === id && !boardShown && side === null && !narrow ? <ThreadBoardToggle threads={threads} onShow={() => (closeConfirmations(), browserRight && setBrowserAt("top"), setBoardPref("shown"))} /> : null}
          />
          {split && <SideSplitter store={sideWidth} />}
          {browserRight && browserPane}
          {split && side === SIDE_APPROVALS && (
            <section id="ch-side" className="ch-main ch-side" aria-label="核准">
              <div className="ch-head">
                <a className="icon-btn" href={href({ page: "chats", id })} aria-label="關閉右分割" title="關閉">
                  <Icon name="x" />
                </a>
                <h2 className="ch-title" tabIndex={-1}>
                  核准
                </h2>
              </div>
              <Approvals side />
            </section>
          )}
          {split && side !== null && side !== SIDE_APPROVALS && (
            <ChatPane
              key={side}
              id={side}
              side
              beside={current ?? undefined}
              lead={
                <a className="icon-btn" href={href({ page: "chats", id })} aria-label="關閉右分割" title="關閉">
                  <Icon name="x" />
                </a>
              }
            />
          )}
          {boardShown && <ThreadBoard threads={threads} open={null} main={id} onHide={() => setBoardPref("hidden")} onChanged={board.reload} />}
        </div>
      </div>
    </ThreadsOf.Provider>
    </NoSplit.Provider>
  );
}

// ---------------------------------------------------------------- 新對話

/** 模型：最近一個回合實際使用的 (`used`)；還沒有回合時為 Agent 設定的，沒有設定時為「預設模型」 */
function ModelTag({ agent, used }: { agent: string; used?: string | null }) {
  const d = useApi<AgentDetail>(agent === "" || used ? null : `/api/agents/detail${query({ name: agent })}`);
  if (used) {
    return (
      <span className="tag mono" title="模型 (最近一個回合實際使用)">
        {clean(used)}
      </span>
    );
  }
  if (!d.data || d.data.name !== agent) return null;
  return (
    <span className="tag mono" title="Agent 設定的模型">
      {d.data.model === null ? "預設模型" : clean(d.data.model)}
    </span>
  );
}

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

/** 新對話：選 Agent、輸入第一句，送出後開始並開啟那段對話 */
function NewChatPane({ want: asked, entry }: { want: string | null; entry: string }) {
  // 以目前的網址為準：改選時只改網址 (pick)，重新登入後掛載時 `asked` 還是改選前的
  const [want] = useState(() => {
    const now = parseRoute(window.location.hash);
    return now.page === "newChat" ? now.agent : asked;
  });
  const list = useAgentList();
  const loaded = list.names;
  const names = loaded ?? [];
  const [text, setText] = useChatDraft(NEW);
  const [kept] = useChatDraft(NEW_AGENT);
  const [chosen, setChosen] = useState<string | null>(want ?? (text !== "" && kept !== "" ? kept : null));
  // 指定的 Agent 不存在時不改選別的 (避免把第一句送給另一個 Agent)
  const agent = chosen !== null ? (names.includes(chosen) ? chosen : "") : (names[0] ?? "");
  const missing = loaded !== null && chosen !== null && !names.includes(chosen);
  // 帶著先前的草稿改由網址指定 Agent：記下來，之後不會回到先前的 Agent
  useEffect(() => {
    if (want !== null && chatDraft(NEW) !== "") setChatDraft(NEW_AGENT, want);
  }, [want]);
  /** 第一句與要給的 Agent 一起記：換頁、重新載入後不會送給另一個 Agent */
  const write = (t: string, to = agent) => {
    setText(t);
    setChatDraft(NEW_AGENT, t === "" ? "" : to);
  };
  const pick = (to: string) => {
    write(text, to);
    setChosen(to);
    // 只改網址，不換頁：重新載入後還是同一個 Agent
    window.history.replaceState(window.history.state, "", href({ page: "newChat", agent: to }));
  };
  const [err, setErr] = useState<string | null>(null);
  const busy = useSending(NEW);
  const mounted = useMounted();
  const attach = useComposerFiles(NEW, setErr);
  const commands = useCommands(agent, text);
  const menu = useSlashMenu(text, NO_FLOWS, commands, (t) => write(t));
  const submit = async () => {
    const first = nfc(text);
    const local = agent === "" ? "請選擇 Agent" : checkMessage(first, attach.files.list.length);
    setErr(local);
    const run = local ? null : beginSend(NEW);
    if (!run) return;
    const sent = [markSending(NEW), markSending(NEW_AGENT)];
    try {
      const r = await api<ChatStarted>("/api/chats/start", { method: "POST", body: { agent, ...(await attach.message(first, agent, run.signal)) } });
      write("");
      attach.done();
      openStarted(r.id, mounted());
    } catch (x) {
      if (isAbort(x)) return;
      sendFailed(NEW, x);
      if (mounted()) setErr(errText(x));
      else announce({ error: errText(x) });
    } finally {
      for (const done of sent) done();
      run.end();
    }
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
            <span className="skel skel-line" aria-hidden="true" />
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
              <AgentAvatar name={agent} />
              <span>要 {clean(agent)} 做什麼？</span>
            </>
          )}
        </div>
        <Composer
          value={text}
          onChange={(t) => write(t)}
          onSubmit={() => void submit()}
          label="第一句"
          placeholder="輸入要做的事"
          disabled={agent === "" || busy}
          busy={busy}
          error={err}
          autoFocus={entry}
          menu={menu}
          files={attach.files}
          tools={
            <>
              {names.length > 0 && (
                <Select name="agent" label="Agent" className="cmp-agent" value={agent} options={[...(agent === "" ? [{ value: "", label: "選擇 Agent" }] : []), ...names.map((n) => ({ value: n, label: n }))]} onChange={(v) => v !== "" && !busy && pick(v)} />
              )}
              <AgentModeMarks agent={agent} />
              <ModelTag agent={agent} />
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

/** `/` 選單的 Skill 與指令：開始打 `/` 才讀 */
function useCommands(agent: string, text: string): SlashCommand[] {
  const typing = agent !== "" && /^\/\S*$/.test(text);
  return useApi<SlashCommands>(typing ? `/api/chats/commands${query({ agent })}` : null).data?.commands ?? [];
}

/** 輸入框附加的檔案。`key`：對話 id (新對話為 NEW)；`message`：上傳後回傳要送出的內容，移除上傳中的檔案時中止 (AbortError) */
function useComposerFiles(key: string, onError: (e: string | null) => void) {
  const list = useAttachments(key);
  const files: ComposerFiles = {
    list,
    onAdd: (f) => onError(addAttachments(key, f)),
    onRemove: (a) => removeAttachment(key, a.key),
  };
  return {
    files,
    message: async (text: string, agent: string, signal: AbortSignal): Promise<{ text?: string; files?: string[] }> => {
      if (list.length === 0) return { text };
      const ids = await uploadAll(key, agent, signal);
      return text.trim() === "" ? { files: ids } : { text, files: ids };
    },
    /** 送出了：對話中直接顯示，不必再讀回來 */
    done: () => {
      for (const a of attachments(key)) if (a.sent && a.preview) cacheImage(uploadedImage(a.sent.id), a.preview);
      clearAttachments(key);
    },
  };
}

// ---------------------------------------------------------------- 一段對話

/** 一段對話。lead：標題列最前面的按鈕；tail：標題列右側 (「⋯」之前) 的按鈕；sideOf：Thread 在右分割開啟的網址 (主對話才有)；side：在右分割 (沒有內容寬度) */
/** beside：並排的另一段對話 */
/** browser：瀏覽器畫面由 ChatPage 決定放哪裡；右分割的 Thread 沒有，自己放在上方 */
interface BrowserSlot {
  on: boolean;
  set: (on: boolean) => void;
  /** 放在對話上方的畫面；放在右邊時為 null */
  pane: ReactNode;
}

function ChatPane({ id, lead, tail, onChat, browser, sideOf, beside, side = false }: { id: string; browser?: BrowserSlot; lead: ReactNode; tail?: ReactNode; onChat?: (c: ChatView | null) => void; sideOf?: (thread: string) => string; beside?: ChatView; side?: boolean }) {
  const ev = useChatEvents(id);
  const chat = ev.chat;
  useEffect(() => onChat?.(chat ?? null), [chat, onChat]);
  const [width, setWidth] = chatWidth.use();
  const [tools, setTools] = chatToolsShown.use();
  const [autoImages, setAutoImages] = chatImagesAuto.use();
  const act = useAction();
  const [closing, setClosing] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [ownBrowser, setOwnBrowser] = useState(false);
  const view: BrowserSlot = browser ?? { on: ownBrowser, set: setOwnBrowser, pane: <BrowserPane chat={id} onClose={() => setOwnBrowser(false)} /> };
  const openBrowser = useStable(() => view.set(true));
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
  const answer = useStable((text: string) => {
    setDoing(null);
    setSent((n) => n + 1);
    void post("/api/chats/send", { id, text: nfc(text) });
  });
  // 你要求看畫面時 Agent 呼叫 show_browser：打開一次，關閉後同一次呼叫不再打開
  const asked = askedBrowser(chat?.id === id ? chat : null, ev.events, Date.now());
  useEffect(() => {
    if (asked !== null && takeAsked(id, asked)) openBrowser();
  }, [asked, id, openBrowser]);
  const state = chat?.state ?? "";
  // 讀不到這段對話 (不存在、已刪除)：在內容區說明
  const missing = chat === null && ev.error !== null;
  const taskId = chat?.task_id ?? null;
  // 停止的後果依任務目前的狀態 (確認時才讀)
  const task = useApi<TaskDetail>(stopping && taskId !== null ? `/api/tasks/${taskId}/events` : null);
  // 右分割的 Thread 自己開過 Thread：通知與連結用它的清單，不是主對話的
  const outer = useContext(ThreadsOf);
  const own = useApi<ThreadList>(side && (chat?.threads ?? 0) > 0 ? `/api/chats/threads${query({ id })}` : null, { ...POLL, keep: true });
  const known = own.data?.threads ?? outer;
  // 清單定期更新：只在標題或 id 變了才重算
  const knownKey = JSON.stringify(known.map((t) => [t.id, t.title]));
  const mentions = useMemo(() => mentionsOf(known, sideOf ? id : null, id), [knownKey, sideOf === undefined, id]);
  return (
    <section id={side ? "ch-side" : undefined} className={side ? "ch-main ch-side" : `ch-main cw-${width}`} aria-label={side ? (chat?.origin === "flow" ? "步驟" : "Thread") : "對話"}>
      <div className="ch-head">
        {lead}
        {side ? <h2 className="ch-title" tabIndex={-1}>{chat ? <Txt value={chat.title} /> : missing ? "對話" : "…"}</h2> : <h1 className="ch-title">{chat ? <Txt value={chat.title} /> : missing ? "對話" : "…"}</h1>}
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
        <span className="sp" />
        {canStop(state) && (
          <Btn className="danger sm" busy={act.busy && doing === "stop"} disabled={act.busy} onClick={() => (chat && confirmStop(chat) ? setStopping(true) : stop())}>
            停止
          </Btn>
        )}
        {tail}
        {/* 不常用、不急的操作與檢視設定收在「⋯」選單 (停止要即時，留在外面) */}
        <Menu label="對話操作" title="對話操作" buttonClass="icon-btn ch-menu" disabled={act.busy} button={act.busy && (doing === "close" || doing === "reopen") ? <Spinner size={16} /> : <Icon name="more" />}>
          {({ close }) => (
            <>
              <button type="button" role="menuitemcheckbox" aria-checked={autoImages === "auto"} className="menu-item" onClick={() => setAutoImages(autoImages === "auto" ? "click" : "auto")}>
                <Icon name={autoImages === "auto" ? "check" : "eye"} />
                自動顯示圖片
              </button>
              <button type="button" role="menuitemcheckbox" aria-checked={tools === "shown"} className="menu-item" onClick={() => setTools(tools === "shown" ? "hidden" : "shown")}>
                <Icon name={tools === "shown" ? "check" : "tool"} />
                顯示所有 tool 呼叫
              </button>
              <button type="button" role="menuitemcheckbox" aria-checked={view.on} className="menu-item" onClick={() => (close(true), view.set(!view.on))}>
                <Icon name={view.on ? "check" : "globe"} />
                瀏覽器畫面
              </button>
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
                    改名…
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
                  封存…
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
      </div>
      {chat && <PlanBar plan={chat.plan} id={id} />}
      {chat && view.on && view.pane}
      <MessageBar error={act.error ?? (missing ? null : ev.error)} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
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
      <CardChat.Provider value={side ? null : id}>
        <Conversation key={id} ev={ev} sent={sent} agent={chat?.agent ?? ""} busy={act.busy} hideTools={tools !== "shown"} sideOf={sideOf} onPermit={permit} onPermitAll={permitAll} onAnswer={answer} />
      </CardChat.Provider>
      </MentionsOf.Provider>
      </ThreadsOf.Provider>
      )}
      {chat && (
        <SendBox
          key={id}
          chat={chat}
          side={side}
          beside={beside}
          busy={act.busy}
          reopening={doing === "reopen"}
          onReopen={reopen}
          onSend={(message, now) => {
            setDoing(null);
            setSent((n) => n + 1);
            // 送出的 (或排入的) 訊息直接出現在對話裡，不另外跳訊息
            return post("/api/chats/send", { id, ...message, ...(now ? { now } : {}) });
          }}
          onSendNow={(queue_id) => void post("/api/chats/send-now", { id, queue_id })}
          onFlow={(flow, text) => {
            setDoing(null);
            setSent((n) => n + 1);
            return post("/api/flows/start", { id: flow, text, chat: id });
          }}
          onUnqueue={(queue_id) => void post("/api/chats/unqueue", { id, queue_id }, "已取消排入的訊息")}
          onResumeNow={() => void post("/api/chats/resume_now", { id }, "已排定現在續跑")}
          onResumeCancel={() => void post("/api/chats/resume_cancel", { id }, "已取消續跑")}
        />
      )}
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

/** 「檢視並核准」：放得下左右分割時開在右分割 (`main`：右分割的 Thread 旁邊的主對話)，否則為這個 Agent 的核准頁 */
export function approvalLink(chat: Pick<ChatView, "id" | "agent">, main: Pick<ChatView, "id"> | undefined, narrow: boolean): string {
  return narrow ? href({ page: "approvals", filter: { ...APPROVAL_QUERY, agent: chat.agent } }) : href({ page: "chats", id: (main ?? chat).id, side: SIDE_APPROVALS });
}

/** 輸入框上方的待核准：這段對話的 Agent 有等你核准的操作時醒目列出，點了開啟核准 (寬螢幕在右分割，不離開對話) */
function ChatApprovalBar({ chat, side, beside }: { chat: ChatView; side: boolean; beside?: ChatView }) {
  const narrow = useContext(NoSplit);
  const { data } = useApi<ApprovalView[]>("/api/approvals?status=pending", { ...POLL, keep: true });
  const list = paneApprovals(chatApprovals(data, chat.agent), chat.agent, side, beside ?? null, chat.task_id);
  if (list.length === 0) return null;
  // 右分割的 Thread：核准取代右分割，左側的主對話不變
  const to = approvalLink(chat, side ? beside : undefined, narrow);
  return (
    <div className="ch-appr" role="status">
      <div className="ch-appr-head">
        <Icon name="shield" size={16} />
        <strong>{list.length} 筆等你核准</strong>
        <a className="btn sm pri" href={to}>
          檢視並核准
        </a>
      </div>
      <ul className="ch-appr-list">
        {list.slice(0, MAX_CHAT_APPROVALS).map((a) => (
          <li key={a.id}>
            <Icon name={actionIcon(a.action, a.summary)} size={14} />
            <span className="ch-appr-act">{clean(actionLabel(a.action))}</span>
            <span className="ch-appr-sum" title={clean(a.summary)}>
              <Txt value={approvalLine(a)} />
            </span>
          </li>
        ))}
        {list.length > MAX_CHAT_APPROVALS && <li className="ch-appr-more">還有 {list.length - MAX_CHAT_APPROVALS} 筆</li>}
      </ul>
    </div>
  );
}

/** 下一句：回合結束時送出；回合進行中送出的排入 (Agent 做完這一步就收到，收到前可取消或立即送出)。
 *  Enter 送出、Shift+Enter 換行 */
/** 這段對話等待中的稍後喚醒 (Agent 設的)：立即喚醒、取消 */
function Wakes({ chat }: { chat: string }) {
  const { data, reload } = useApi<ScheduleView[]>("/api/schedules", { ...POLL, keep: true });
  const act = useAction();
  const wakes = wakesOf(data ?? [], chat);
  if (wakes.length === 0 && act.error === null) return null;
  const send = (id: number, action: "run" | "remove") => void act.run(() => api("/api/schedules/act", { method: "POST", body: { id, action } })).then(reload);
  return (
    <>
      <InlineError error={act.error} />
      <ul className="ch-queue" aria-label="等待中的喚醒">
        {wakes.map((w) => (
          <li key={w.id} className="ch-queued">
            <span className="ch-queued-tag">{w.next_ms !== null && w.next_ms > Date.now() ? `${shortTime(w.next_ms)} 喚醒` : "等著喚醒"}</span>
            <span className="ch-queued-text" title={clean(w.text)}>
              <Txt value={w.title} />
            </span>
            <button type="button" className="icon-btn sm" aria-label={`立即喚醒：${clean(w.title)}`} title="立即喚醒" disabled={act.busy} onClick={() => send(w.id, "run")}>
              <Icon name="play" size={14} />
            </button>
            <button type="button" className="icon-btn sm" aria-label={`取消喚醒：${clean(w.title)}`} title="取消" disabled={act.busy} onClick={() => send(w.id, "remove")}>
              <Icon name="x" size={14} />
            </button>
          </li>
        ))}
      </ul>
    </>
  );
}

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
            交接：<Txt value={wait.note} />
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

function SendBox({ chat, side, beside, busy: acting, reopening, onSend, onSendNow, onFlow, onUnqueue, onReopen, onResumeNow, onResumeCancel }: { chat: ChatView; side: boolean; beside?: ChatView; busy: boolean; reopening: boolean; onSend: (message: { text?: string; files?: string[] }, now: boolean) => Promise<boolean>; onSendNow: (id: number) => void; onFlow: (flow: number, text: string) => Promise<boolean>; onUnqueue: (id: number) => void; onReopen: () => void; onResumeNow: () => void; onResumeCancel: () => void }) {
  const [text, setText] = useChatDraft(chat.id);
  const [err, setErr] = useState<string | null>(null);
  const [failed, setFailed] = useState(0);
  const busy = useSending(chat.id);
  const ok = canType(chat.state);
  const queued = chat.queued ?? [];
  // `/流程`：Thread 與流程的步驟不能開始流程，照一般訊息送出
  const canFlow = (chat.parent ?? null) === null && chat.origin !== "flow";
  const typing = canFlow && text.trimStart().startsWith("/");
  const flows = useApi<FlowList>(typing ? "/api/flows" : null);
  const attach = useComposerFiles(chat.id, setErr);
  const commands = useCommands(chat.agent, text);
  const menu = useSlashMenu(text.trimStart(), typing ? (flows.data?.flows ?? NO_FLOWS) : NO_FLOWS, commands, setText);
  const submit = async (now = false) => {
    if (!ok || busy) return;
    const say = nfc(text);
    const cmd = canFlow ? flowCommand(say, flows.data?.flows ?? []) : null;
    const local = cmd === null ? checkMessage(say, attach.files.list.length) : attach.files.list.length > 0 ? "流程不能附檔案，請先移除" : flows.data === null ? (flows.error ?? "還在讀取流程，請再送一次") : "error" in cmd ? cmd.error : null;
    setErr(local);
    const run = local ? null : beginSend(chat.id);
    if (!run) return;
    let message: { text?: string; files?: string[] };
    try {
      message = await attach.message(say, chat.agent, run.signal);
    } catch (x) {
      if (!isAbort(x)) setErr(errText(x));
      return run.end();
    }
    // 先清空，等待期間可以接著打下一句；失敗時還原 (換到別的對話後才失敗也還原)
    const restore = takeChatDraft(chat.id);
    if (!(await (cmd !== null && "flow" in cmd ? onFlow(cmd.flow.id, cmd.text) : onSend(message, now && canStop(chat.state))))) {
      restore();
      setFailed((n) => n + 1);
    } else {
      attach.done();
    }
    run.end();
  };
  // 剛取消封存：按鈕換成輸入框，焦點跟著移過去
  const [reopened, setReopened] = useState(false);
  if (canReopen(chat.state)) {
    return (
      <div className="ch-send">
        <ChatApprovalBar chat={chat} side={side} beside={beside} />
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
    <div className="ch-send">
      <ChatApprovalBar chat={chat} side={side} beside={beside} />
      <Wakes chat={chat.id} />
      {wait && <QuotaWaitBar wait={wait} busy={acting} onNow={onResumeNow} onCancel={onResumeCancel} />}
      {queued.length > 0 && (
        <ul className="ch-queue" aria-label="排入的訊息">
          {queued.map((q) => {
            const said = q.from ? { text: q.text, files: [] } : splitFiles(q.text);
            return (
              <li key={q.id} className="ch-queued">
                <span className="ch-queued-tag">{q.from ? "主對話" : "還沒收到"}</span>
                <span className="ch-queued-text" title={clean(said.text)}>
                  <Txt value={said.text} />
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
        </ul>
      )}
      <Composer
        value={text}
        onChange={setText}
        onSubmit={(now) => void submit(now)}
        files={attach.files}
        label="下一句"
        placeholder={placeholder}
        disabled={!ok}
        busy={busy}
        error={err}
        failed={failed}
        menu={menu}
        autoFocus={reopened}
        tools={
          <>
            <AgentName name={chat.agent} />
            <ModelTag agent={chat.agent} used={chat.model} />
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

/** 接近底部時才自動捲到最新 (往上看舊的內容時不打擾) */
const STICK_PX = 80;

/** sent：在這裡送出過幾次 (增加時捲到最新) */
const Conversation = memo(function Conversation({ ev, sent, agent, busy, hideTools, sideOf, onPermit, onPermitAll, onAnswer }: { ev: ReturnType<typeof useChatEvents>; sent: number; agent: string; busy: boolean; hideTools: boolean; sideOf?: (thread: string) => string; onPermit: (requestId: string, allow: boolean, grant?: PermitGrant) => void; onPermitAll: (requestIds: string[]) => void; onAnswer: (text: string) => void }) {
  // 完成未讀 (左側清單)：畫面上的對話 (含右分割的 Thread) 記為看過，含之後的更新
  const [, markSeen] = useSeen();
  const seenId = ev.chat?.id;
  const seenMs = ev.chat?.updated_ms;
  useEffect(() => {
    if (seenId !== undefined && seenMs !== undefined) markSeen(seenId, seenMs);
  }, [seenId, seenMs]);
  // gitlab.url：回覆中的 `group/project!12` 換成連結 (docs/web/chats.md)
  const gitlabUrl = useApi<ConfigView>("/api/settings/config").data?.entries.find((x) => x.key === "gitlab.url")?.value;
  const grouped = useMemo(() => groupEvents(ev.events), [ev.events]);
  // 等回答的選擇題：回合結束、可以送出時才能點。分成好幾次呼叫的合併在最後一張一起回答
  const asked = useMemo(() => questionCards(grouped), [grouped]);
  const question = ev.chat && canSend(ev.chat.state) ? asked.open : null;
  // 還沒回答的權限詢問集中在最後
  const { items, permits } = useMemo(() => splitPermits(asked.merged.size === 0 ? grouped : grouped.filter((it) => !asked.merged.has(it.seq)), ev.chat), [grouped, asked, ev.chat]);
  // 開過 Thread 的對話：Thread 操作的 tool 折疊，留下 Thread 的通知與回覆
  const coordinator = (ev.chat?.threads ?? 0) > 0;
  const ask = permits.map((p) => p.request_id).join();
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
  // 往前讀到的加入之前：項目數，與是否全部都在畫面上
  const before = useRef<{ count: number; all: boolean } | null>(null);
  const firstSeq = ev.events[0]?.seq;
  // 正在加入較早的內容 (不讓螢幕閱讀器整串讀出)
  const [earlier, setEarlier] = useState(false);
  const rows = foldRows(items.slice(from), coordinator, from, hideTools);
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
      else if (atBottom(el)) setStick(true);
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
        if (atBottom(el)) setStick(true);
        else if (up) setStick(false);
      }}
      onClickCapture={(e) => {
        // 展開內容時停在原處，不捲到底
        if (e.target instanceof Element && e.target.closest("summary, [aria-expanded]")) setStick(false);
      }}
    >
      <div ref={content}>
      {ev.loading && items.length === 0 && <span className="skel skel-line" aria-hidden="true" />}
      {!ev.loading && items.length === 0 && <div className="empty">沒有內容</div>}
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
          {reading ? "讀取中…" : "讀取更早的內容"}
        </button>
      )}
      {from === 0 && !ev.older && !ev.loading && firstSeq !== undefined && firstSeq > 1 && <p className="ch-earlier dim">更早的內容已刪除 (每段對話保留最近約 256 MiB)</p>}
      <GitlabUrl.Provider value={typeof gitlabUrl === "string" ? gitlabUrl : null}>
      <div role="log" aria-label="訊息" aria-live={ev.loading || earlier ? "off" : "polite"} aria-relevant="additions">
      <ol className="ch-items">
        {rows.map((row, n) => {
          const i = row.index;
          const first = row.kind === "item" ? row.item : row.items[0];
          return (
          <li key={keyed.keys[n]} className={row.kind === "item" ? `ch-i ch-i-${row.item.kind}` : "ch-i ch-i-fold"}>
            {/* 每段回覆的開頭標出是哪個 Agent (同 Claude 網頁版的回覆開頭) */}
            {first?.kind !== "user" && agent !== "" && (i === 0 || items[i - 1]?.kind === "user") && (
              <div className="ch-who">
                <AgentName name={agent} />
              </div>
            )}
            {row.kind === "item" ? (
              <ItemView chat={ev.chat?.id ?? ""} it={row.item} busy={busy && row.item.seq === question} sideOf={sideOf} chipOnly={hideTools} questions={asked.cards.get(row.item.seq)} answerable={row.item.seq === question} onAnswer={onAnswer} />
            ) : (
              <details className="ch-quiet">
                <summary>
                  <Icon name="next" size={12} />
                  {foldLabel(row.items)}
                </summary>
                {row.items.map((it) => (
                  <div key={it.seq} className={`ch-i-${it.kind}`}>
                    <ItemView chat={ev.chat?.id ?? ""} it={it} busy={false} />
                  </div>
                ))}
              </details>
            )}
          </li>
          );
        })}
      </ol>
      </div>
      </GitlabUrl.Provider>
      {permits.length > 0 && <PermitGroup permits={permits} busy={busy} onPermit={onPermit} onPermitAll={onPermitAll} />}
      {ev.chat?.state === "running" && <RunningLine tool={runningTool(items)} />}
      {ev.chat && (ev.chat.state === "idle" || ev.chat.state === "review") && items.length > 0 && items[items.length - 1]!.kind !== "user" && (
        <p className="ch-run ch-ended" role="status">
          {stoppedItem(items[items.length - 1]) ? "等你的下一句" : <><Icon name="check" size={14} /> 回合結束，等你的下一句</>} · {formatMs(ev.chat.updated_ms)}
        </p>
      )}
      </div>
      {away !== null && (
        <div className="ch-latest">
          <Btn
            className={permits.length > 0 || items.length > away.count ? "sm new" : "sm"}
            onClick={() => {
              toLatest();
              // 按鈕隨即消失：焦點留在對話區
              box.current?.focus({ preventScroll: true });
            }}
          >
            <Icon name="down" size={14} />
            {permits.length > 0 ? "等你回答" : items.length > away.count ? "有新內容" : "回到最新"}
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
      <Spinner /> {tool === null ? "執行中" : <>執行 <span className="mono">{tool.tool}</span> · {formatDuration(Math.max(0, (now - tool.startedMs) / 1000))}</>}
    </p>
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

/**
 * Agent 的選擇題：等回答時可點選 (單選點了就送出；複選勾選後按「送出」)，每題另可選「其他」自行輸入；
 * 也可以直接在下方輸入；之後只顯示題目
 */
function QuestionCard({ questions, active, busy, onAnswer }: { questions: Question[]; active: boolean; busy: boolean; onAnswer: (text: string) => void }) {
  const [picks, setPicks] = useState<string[][]>(() => questions.map(() => []));
  // 每題「其他」的輸入；null 表示沒選「其他」
  const [others, setOthers] = useState<(string | null)[]>(() => questions.map(() => null));
  // 同一段對話可以有好幾張卡片：radio 的群組名稱不能相同
  const group = useId();
  const single = questions.length === 1 && !questions[0]!.multiSelect;
  const final = questions.map((q, i) => withOther(picks[i]!, q.multiSelect, others[i]!));
  const text = answerText(questions, final);
  // 選到一半的回答不留草稿：重新載入前先問
  useVolatile(active && !busy && (picks.some((p) => p.length > 0) || others.some((o) => o !== null && o !== "")));
  const pick = (qi: number, label: string, on: boolean) => {
    const q = questions[qi]!;
    const next = picks.map((p, i) => (i !== qi ? p : q.multiSelect ? (on ? [...p, label] : p.filter((x) => x !== label)) : [label]));
    if (single) {
      const t = answerText(questions, next);
      if (t !== null) onAnswer(t);
      return;
    }
    setPicks(next);
    // 單選題 (radio) 選了選項就取消「其他」
    if (!q.multiSelect) setOthers(others.map((o, i) => (i === qi ? null : o)));
  };
  const setOther = (qi: number, v: string | null) => {
    setOthers(others.map((o, i) => (i === qi ? v : o)));
    if (v !== null && !questions[qi]!.multiSelect) setPicks(picks.map((p, i) => (i === qi ? [] : p)));
  };
  return (
    <div className="ch-question" role="group" aria-label="Agent 的問題">
      {questions.map((q, qi) => (
        <fieldset key={qi} className="ch-q" disabled={!active || busy}>
          <legend>
            {q.header !== "" && <span className="ch-q-h">{q.header}</span>}
            {q.question}
          </legend>
          <div className="ch-q-opts">
            {q.options.map((o) =>
              single ? (
                <Btn key={o.label} onClick={() => pick(qi, o.label, true)} title={o.description || undefined}>
                  {o.label}
                </Btn>
              ) : (
                <label key={o.label} className="check" title={o.description || undefined}>
                  <input type={q.multiSelect ? "checkbox" : "radio"} name={`${group}-${qi}`} checked={picks[qi]!.includes(o.label)} onChange={(e) => pick(qi, o.label, e.target.checked)} />
                  {o.label}
                </label>
              ),
            )}
            {single ? (
              <Btn aria-pressed={others[qi] !== null} onClick={() => setOther(qi, others[qi] === null ? "" : null)}>
                其他…
              </Btn>
            ) : (
              <label className="check">
                <input type={q.multiSelect ? "checkbox" : "radio"} name={`${group}-${qi}`} checked={others[qi] !== null} onChange={(e) => setOther(qi, e.target.checked ? (others[qi] ?? "") : null)} />
                其他
              </label>
            )}
          </div>
          {active && others[qi] !== null && (
            <input
              className="ch-q-other"
              aria-label={`${q.question} 的其他回答`}
              placeholder="輸入其他回答"
              maxLength={MAX_OTHER_CHARS}
              autoFocus
              value={others[qi]!}
              onChange={(e) => setOthers(others.map((o, i) => (i === qi ? e.target.value : o)))}
              onKeyDown={(e) => {
                if (sendsOnEnter(e) && single && text !== null) {
                  e.preventDefault();
                  onAnswer(text);
                }
              }}
            />
          )}
          {q.options.some((o) => o.description !== "") && (
            <ul className="ch-q-desc dim">
              {q.options.filter((o) => o.description !== "").map((o) => (
                <li key={o.label}>
                  <strong>{o.label}</strong>：{o.description}
                </li>
              ))}
            </ul>
          )}
        </fieldset>
      ))}
      {active && (!single || others[0] !== null) && (
        <div className="ch-q-send">
          <Btn primary busy={busy} disabled={text === null} onClick={() => text !== null && onAnswer(text)}>
            送出回答
          </Btn>
        </div>
      )}
      {active && <p className="dim ch-q-note">也可以直接在下方輸入其他回答。</p>}
    </div>
  );
}

/** Agent 的回覆：https 網址、完整的 GitLab 參照 (`group/project!12`) 與提到的 Thread 成為連結 */
function ReplyMarkdown({ text }: { text: string }) {
  return <Markdown source={text} linkify gitlabUrl={useContext(GitlabUrl)} mentions={useContext(MentionsOf)} />;
}

/** 你或主對話說的：原文，提到的 Thread 成為標籤 */
function SaidText({ text }: { text: string }) {
  return <MentionText text={text} mentions={useContext(MentionsOf)} />;
}

/** 你送出的訊息：附加的檔案另外列出 */
function UserBubble({ text, reaction }: { text: string; reaction?: string }) {
  const said = useMemo(() => splitFiles(text), [text]);
  return (
    <div className="ch-bubble">
      {said.files.length > 0 && <SentFiles files={said.files} />}
      {said.text !== "" && <SaidText text={said.text} />}
      {reaction !== undefined && <Reacted r={reaction} />}
      {said.text !== "" && <MsgCopy text={said.text} />}
    </div>
  );
}

/** 複製訊息 (原文；滑過或聚焦訊息時出現) */
function MsgCopy({ text }: { text: string }) {
  return (
    <span className="ch-copy">
      <CopyButton text={text} label="訊息" />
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
/** questions：這張選擇題的題目 (含合併進來的)；answerable：可以回答 */
const ItemView = memo(function ItemView({ chat, it, busy, sideOf, chipOnly = false, questions: merged, answerable = false, onAnswer }: { chat: string; it: Item; busy: boolean; sideOf?: (thread: string) => string; chipOnly?: boolean; questions?: Question[]; answerable?: boolean; onAnswer?: (text: string) => void }) {
  switch (it.kind) {
    case "user":
      return it.from === null ? (
        <UserBubble text={it.text} reaction={it.reaction} />
      ) : (
        <div className="ch-bubble from-main">
          <span className="ch-from">
            <Icon name="org" />
            主對話 <Txt value={it.from} />
          </span>
          <SaidText text={it.text} />
          {it.reaction !== undefined && <Reacted r={it.reaction} />}
          <MsgCopy text={it.text} />
        </div>
      );
    case "notice":
      return <Notice text={it.text} sideOf={sideOf} />;
    case "text":
      return (
        <div className="ch-text">
          <MsgCopy text={it.text} />
          <ReplyMarkdown text={it.text} />
          {it.truncated && <p className="dim">{TRUNCATED_MARK}</p>}
        </div>
      );
    case "tool": {
      const questions = askQuestions(it);
      // key：題數變了 (載入更早的內容) 就重新開始，選擇不會對到別題
      if (questions !== null) return <QuestionCard key={(merged ?? questions).length} questions={merged ?? questions} active={answerable && onAnswer !== undefined} busy={busy} onAnswer={(t) => onAnswer?.(t)} />;
      const spawned = spawnedThread(it);
      const noted = notedConfirmation(it);
      return (
        <>
        {!(chipOnly && (spawned || noted)) && (
        <details className="ch-tool">
          <summary>
            <Icon name="next" size={12} />
            <strong>{it.tool === "" ? "tool 結果" : it.tool}</strong>
            <span className="mono ch-tool-s">{it.summary}</span>
            <span className="sp" />
            {it.result === null ? <Spinner size={14} /> : it.result.error ? <span className="c-bad" role="img" aria-label="失敗"><Icon name="alert" size={14} /></span> : <span className="c-ok" role="img" aria-label="完成"><Icon name="check" size={14} /></span>}
          </summary>
          {it.input !== "" && <LongPre text={shown(it.input, it.inputTruncated)} />}
          {it.result && <LongPre text={shown(it.result.text, it.result.truncated)} className={it.result.error ? "ch-err" : undefined} />}
        </details>
        )}
        {spawned && <SpawnedThread id={spawned.id} agent={spawned.agent} link={sideOf ? sideOf(spawned.id) : href({ page: "chats", id: spawned.id })} />}
        {noted && (
          <button type="button" className="cf-noted" onClick={() => openConfirmations(noted.id)}>
            <Icon name="diamond" size={12} />
            <span>
              {noted.answered ? "沿用你回答過的" : "記下待確認"}：{noted.question}
            </span>
          </button>
        )}
        </>
      );
    }
    case "permit":
      return <PermitCard it={it} permit={null} busy={false} />;
    case "end":
      if (stoppedItem(it)) {
        return (
          <div className="ch-end">
            <span>已由你停止</span>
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
export const permitHelp = (grantable: boolean, queued = false) =>
  queued
    ? "Agent 還在做前一個。先允許後，輪到時內容完全相同才套用，不同就重新問你。\n要拒絕時，等輪到再回答，或停止回合。"
    : grantable
    ? "允許、拒絕：只有這一次。\n允許 1 小時：這個 Agent 的所有對話。\n這段對話都允許：最多 24 小時。\n永久允許：所有 Agent，之後改為通知。\n10 分鐘沒有回答視為拒絕。"
    : "只有這一次。要一律允許時，改 Agent 的「Tool 權限」。\n10 分鐘沒有回答視為拒絕。";
const GRANT_DONE: Record<PermitGrant, string> = { hour: "已允許 1 小時", chat: "這段對話都允許", always: "已永久允許，之後改為通知" };

/** 剛在這裡回答的詢問：卡片移回對話中的位置時，焦點跟著它 (讀出結果) */
let answeredHere: string | null = null;

/** 還沒回答的權限詢問，集中在對話最後；兩個以上時可以全部允許 */
function PermitGroup({ permits, busy: acting, onPermit, onPermitAll }: { permits: PermitView[]; busy: boolean; onPermit: (requestId: string, allow: boolean, grant?: PermitGrant) => void; onPermitAll: (requestIds: string[]) => void }) {
  const [all, setAll] = useState(false);
  // 有詢問加入或離開 (下一個移上來、「全部允許」多了一個)：按鈕暫停一下，不會允許還沒看過的
  const rids = permits.map((p) => p.request_id);
  const { paused } = useRowGuard(rids, [rids.join()]);
  const busy = acting || paused;
  const ids = allowable(permits).map((p) => p.request_id);
  const early = permits.filter((p) => p.queued).length;
  const cut = permits.length - ids.length;
  return (
    <div className="ch-permits" role="group" aria-label="等你回答的權限詢問">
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
            <strong>{permits.length} 個等你回答</strong>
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
    <section ref={card} tabIndex={-1} className={st === "ask" ? "ch-permit ask" : "ch-permit"} aria-label={st === "ask" ? "權限詢問" : `權限詢問：${PERMIT_TEXT[st].text}`}>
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
        {st === "ask" && permit && !permit.queued && (
          <span className="ch-left num" title={formatMs(permit.expires_ms)}>
            剩 {countdown(permit.expires_ms, now)}
          </span>
        )}
      </div>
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
            GRANTS.map((g) => (
              <Btn key={g.value} busy={busy && answer === g.value} disabled={busy} onClick={() => answerWith(true, g.value)}>
                {g.label}
              </Btn>
            ))}
          <span className="sp" />
          <InfoTip id={`permit-${permit.request_id}`} text={permitHelp(Boolean(permit.grantable), permit.queued)} />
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
