// 對話頁 (#/chats[/<id>|/new]，docs/web/chats.md)：左側清單 (未結束、全部)，右側為對話 (即時更新、權限詢問、下一句) 與「變更」(diff)；
// 新對話與 Claude 網頁版相同：在右側直接輸入第一句 (選 Agent)，送出後開始。Agent 以頭像的顏色與名稱區分

import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";
import { api } from "../api/client";
import type { AgentDetail, ChatList, ChatStarted, ChatView, DashboardView, DiffView, PermitView, ThreadList } from "../api/types";
import { AgentAvatar, AgentName } from "../components/AgentAvatar";
import { errText, useAgentList } from "../components/ChatDialogs";
import { Composer } from "../components/Composer";
import { Icon } from "../components/Icon";
import { Menu } from "../components/Menu";
import { boardVisible, ChatAvatar, ThreadBoard, ThreadBoardToggle } from "../components/ThreadBoard";
import { POLL } from "../components/OverviewContext";
import { Select } from "../components/Select";
import { BadText, Btn, Confirm, Dot, Dropdown, InfoTip, MessageBar, Spinner, Tip, Txt, When, type Tone } from "../components/ui";
import { compactCount } from "../lib/board";
import { chatListFolded, chatListWidth, threadBoardShown } from "../lib/prefs";
import {
  runningTool,
  activeAsk,
  canClose,
  canReopen,
  spawnedThread,
  foldRows,
  canSend,
  canType,
  canStop,
  clampListWidth,
  checkChatText,
  cleanBlock,
  countdown,
  diffKind,
  LIST_WIDTH,
  diffStat,
  firstWaiting,
  groupEvents,
  permitInput,
  permitState,
  preview,
  shown,
  stepListWidth,
  TRUNCATED_MARK,
  visibleFrom,
  WINDOW,
  nestThreads,
  type ChatGroup,
  type Item,
  type PermitState,
} from "../lib/chat";
import { formatMs, query, shortTime } from "../lib/format";
import { chatLabel } from "../lib/labels";
import { Markdown } from "../lib/markdown";
import { go, href } from "../lib/router";
import { setRootVar } from "../lib/rootVars";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { useChatEvents } from "../lib/useChat";
import { formatDuration } from "../lib/usage";
import { useNarrow } from "../lib/viewport";

type Scope = "open" | "all";

/** 清單的一列：標題、狀態 · Agent · 來源 · 最後活動 */
function ChatRow({ c, on, now, threads, fold, nested = false }: { c: ChatView; on: boolean; now: number; threads: number; fold?: ReactNode; nested?: boolean }) {
  const l = chatLabel(c.state);
  return (
    <li className={nested ? "ch-nested" : undefined}>
      {fold}
      <a href={href({ page: "chats", id: c.id })} className={on ? "ch-row on" : "ch-row"} aria-current={on ? "page" : undefined}>
        <ChatAvatar agent={c.agent} threads={threads} />
        <span className="ch-row-c">
        <span className="ch-row-t" title={clean(c.title)}>
          <Txt value={c.title} />
        </span>
        <span className="ch-row-m">
          <Dot tone={l.tone}>{l.text}</Dot>
          <span>· {clean(c.agent)}</span>
          {c.origin === "auto" && <span>· Auto</span>}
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

/** 收合、展開對話清單的按鈕 (放在對話的標題列，收合後仍看得到) */
function FoldButton({ folded, onToggle }: { folded: boolean; onToggle: () => void }) {
  // 窄螢幕：清單與對話分開顯示，這顆是「回到清單」
  if (useNarrow())
    return (
      <a className="icon-btn ch-fold ch-back" href={href({ page: "chats", id: null })} aria-label="對話清單" title="對話清單">
        <Icon name="prev" />
      </a>
    );
  return (
    <button type="button" className="icon-btn ch-fold" aria-expanded={!folded} aria-controls="ch-list" aria-label={folded ? "展開對話清單" : "收合對話清單"} title={folded ? "展開清單" : "收合清單"} onClick={onToggle}>
      <Icon name="sidebar" />
    </button>
  );
}

/** 清單與對話之間的分隔線：拖拉或 ←→、Home、End 調整寬度，連點兩下回到預設 */
function ListSplitter() {
  const [width, setWidth] = chatListWidth.use();
  const drag = useRef<{ x: number; w: number; now: number } | null>(null);
  const show = (w: number) => setRootVar("--ch-list-w", w);
  const down = (e: PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { x: e.clientX, w: width, now: width };
  };
  const move = (e: PointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    d.now = clampListWidth(d.w + e.clientX - d.x);
    show(d.now);
  };
  const up = () => {
    const d = drag.current;
    drag.current = null;
    if (d) setWidth(d.now);
  };
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const next = stepListWidth(width, e.key);
    if (next === null) return;
    e.preventDefault();
    setWidth(next);
  };
  return (
    <div
      className="ch-sep"
      role="separator"
      aria-orientation="vertical"
      aria-label="對話清單寬度"
      aria-controls="ch-list"
      aria-valuemin={LIST_WIDTH.min}
      aria-valuemax={LIST_WIDTH.max}
      aria-valuenow={width}
      tabIndex={0}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={up}
      onDoubleClick={() => setWidth(LIST_WIDTH.initial)}
      onKeyDown={key}
    />
  );
}

export function Chats({ id, compose }: { id: string | null; compose?: { agent: string | null } }) {
  const [scope, setScope] = useState<Scope>("open");
  const list = useApi<ChatList>(`/api/chats${query({ status: scope })}`, { ...POLL, keep: true, keepKey: scope });
  // 開啟中的對話 (清單上沒有時以對話頁回報的為準，例如已封存的 Thread)
  const [shown, setShown] = useState<ChatView | null>(null);
  // Agent 篩選 (空字串為全部)：選項為清單上出現的 Agent
  const [agent, setAgent] = useState("");
  const all = list.data?.chats ?? [];
  const agents = [...new Set(all.map((c) => c.agent))].sort();
  const pick = agents.includes(agent) ? agent : "";
  const current = id === null ? undefined : (all.find((c) => c.id === id) ?? (shown?.id === id ? shown : undefined));
  // 主對話：開啟的是 Thread 時為其 parent；開啟的對話開過 Thread 時為它自己
  const boardMain = current ? (current.parent ?? ((current.threads ?? 0) > 0 ? current.id : null)) : null;
  const [boardPref, setBoardPref] = threadBoardShown.use();
  const board = useApi<ThreadList>(boardMain === null ? null : `/api/chats/threads${query({ id: boardMain })}`, { ...POLL, keep: true, keepKey: boardMain ?? "" });
  const boardShown = boardVisible(boardPref, board.data?.threads ?? []);
  const rows = pick === "" ? all : all.filter((c) => c.agent === pick);
  const now = Date.now();
  const [width] = chatListWidth.use();
  const [foldPref, setFold] = chatListFolded.use();
  const narrow = useNarrow();
  // 窄螢幕：清單與對話分開顯示 (#/chats 為清單，開啟對話或新對話時只有對話)
  const paneOpen = id !== null || compose !== undefined;
  const folded = narrow ? paneOpen : foldPref === "folded";
  const fold = <FoldButton folded={folded} onToggle={() => setFold(folded ? "open" : "folded")} />;
  // 寬度寫在 :root 的 CSS 變數 (lib/rootVars，不產生 style 屬性)
  useLayoutEffect(() => setRootVar("--ch-list-w", width), [width]);
  // 沒有指定對話：開最早到期的權限詢問，沒有時開最近的一段
  useEffect(() => {
    if (narrow || id !== null || compose || !list.data) return;
    const first = firstWaiting(rows) ?? rows[0];
    if (first) go({ page: "chats", id: first.id }, true);
    // rows 由 list.data 與篩選算出：資料或篩選改變時重新判斷
  }, [narrow, id, compose, list.data, pick]);
  return (
    <div className="page ch-page">
      {narrow && !paneOpen && <h1 className="sr-only">對話</h1>}
      <div className={["ch-wrap", folded ? "folded" : "", boardMain !== null && boardShown ? "with-board" : "", narrow ? (paneOpen ? "ch-only-pane" : "ch-only-list") : ""].filter(Boolean).join(" ")}>
        <aside className="ch-list" id="ch-list" aria-label="對話清單" hidden={folded}>
          <div className="ch-list-h">
            <Btn primary onClick={() => go({ page: "newChat", agent: null })}>
              <Icon name="add" />
              新對話
            </Btn>
            <span className="sp" />
            <div className="seg" role="group" aria-label="範圍">
              {(
                [
                  ["open", "未封存"],
                  ["all", "全部"],
                ] as const
              ).map(([v, label]) => (
                <button key={v} type="button" className={scope === v ? "on" : undefined} aria-pressed={scope === v} onClick={() => setScope(v)}>
                  {label}
                </button>
              ))}
            </div>
            {list.data?.truncated && <Tip text={`只列出最近有活動的 ${all.length} 段，較舊的對話以網址開啟`} />}
          </div>
          {(agents.length > 1 || pick !== "") && (
            <div className="ch-list-f">
              <Dropdown label="Agent" value={pick} options={[{ value: "", label: "全部" }, ...agents.map((a) => ({ value: a, label: clean(a) }))]} onChange={setAgent} />
            </div>
          )}
          {list.error && (
            <p className="ch-list-e">
              <BadText>
                <Txt value={list.error} />
              </BadText>
            </p>
          )}
          {list.initial && <span className="skel skel-line" aria-hidden="true" />}
          {list.data && rows.length === 0 && <div className="empty">{all.length > 0 ? "沒有符合的對話" : "沒有對話"}</div>}
          <ul className="ch-rows">
            {nestThreads(rows).map((g) => (
              <ChatGroupRows key={g.chat.id} group={g} id={id} now={now} threads={g.chat.threads ?? 0} />
            ))}
          </ul>
        </aside>
        {!folded && !narrow && <ListSplitter />}
        {narrow && !paneOpen ? null : id !== null ? (
          <ChatPane
            key={id}
            id={id}
            onChat={setShown}
            fold={
              boardMain !== null && boardMain !== id ? (
                <>
                  {fold}
                  <a className="btn sm co-back" href={href({ page: "chats", id: boardMain })} title="回到主對話">
                    <Icon name="prev" />
                    主對話
                  </a>
                  {!boardShown && !narrow && <ThreadBoardToggle threads={board.data?.threads ?? []} onShow={() => setBoardPref("shown")} />}
                </>
              ) : boardMain === id ? (
                <>
                  {fold}
                  <span className="co-badge">
                    <Icon name="org" />
                    主對話
                  </span>
                  {!boardShown && !narrow && <ThreadBoardToggle threads={board.data?.threads ?? []} onShow={() => setBoardPref("shown")} />}
                </>
              ) : (
                fold
              )
            }
          />
        ) : compose || (list.data && all.length === 0) ? (
          // 沒有對話時的新對話與按「新對話」的是同一個畫面 (key 相同)：已輸入的第一句不因切換而清空
          <NewChatPane key={`new:${compose?.agent ?? ""}`} want={compose?.agent ?? null} entry={compose ? "new" : "empty"} fold={fold} />
        ) : (
          <section className="ch-main" aria-label="對話">
            <div className="ch-head">{fold}</div>
          </section>
        )}
        {boardMain !== null && !narrow && boardShown && (
          <ThreadBoard threads={board.data?.threads ?? []} open={id === boardMain ? null : id} onHide={() => setBoardPref("hidden")} />
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- 新對話

/** Agent 指定的 permission mode */
function ModeTag({ agent }: { agent: string }) {
  const d = useApi<AgentDetail>(agent === "" ? null : `/api/agents/detail${query({ name: agent })}`);
  // 沒有指定時由 Agent 的 settings.json 決定，WebUI 看不到實際的模式：不顯示
  if (!d.data || d.data.name !== agent || d.data.permission_mode === null) return null;
  return (
    <span className="tag" title="Permission mode">
      {clean(d.data.permission_mode)}
    </span>
  );
}

/** 新對話：選 Agent、輸入第一句，送出後開始並開啟那段對話 */
function NewChatPane({ want, entry, fold }: { want: string | null; entry: string; fold: ReactNode }) {
  const loaded = useAgentList();
  const names = loaded ?? [];
  const [picked, setPicked] = useState<string | null>(want);
  // 指定的 Agent 不存在時不改選別的 (避免把第一句送給另一個 Agent)
  const agent = picked !== null ? (names.includes(picked) ? picked : "") : (names[0] ?? "");
  const missing = loaded !== null && picked !== null && !names.includes(picked);
  const [text, setText] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    const local = agent === "" ? "請選擇 Agent" : checkChatText(text);
    setErr(local);
    if (local || busy) return;
    setBusy(true);
    try {
      const r = await api<ChatStarted>("/api/chats/start", { method: "POST", body: { agent, text } });
      go({ page: "chats", id: r.id });
    } catch (x) {
      setErr(errText(x));
      setBusy(false);
    }
  };
  return (
    <section className="ch-main ch-new" aria-label="新對話">
      <div className="ch-head">
        {fold}
        <h1 className="ch-title">新對話</h1>
      </div>
      <div className="ch-new-b">
        <p className="ch-hello">
          {loaded === null ? (
            <span className="skel skel-line" aria-hidden="true" />
          ) : missing ? (
            <BadText>
              <Txt value={`找不到 Agent ${picked}`} />
            </BadText>
          ) : agent === "" ? (
            "沒有設定好的 Agent"
          ) : (
            <>
              <AgentAvatar name={agent} />
              <span>要 {clean(agent)} 做什麼？</span>
            </>
          )}
        </p>
        <Composer
          value={text}
          onChange={setText}
          onSubmit={() => void submit()}
          label="第一句"
          placeholder="輸入要做的事"
          disabled={agent === ""}
          busy={busy}
          error={err}
          autoFocus={entry}
          tools={
            <>
              {names.length > 0 && (
                <Select name="agent" label="Agent" className="cmp-agent" value={agent} options={[...(agent === "" ? [{ value: "", label: "選擇 Agent" }] : []), ...names.map((n) => ({ value: n, label: n }))]} onChange={(v) => v !== "" && setPicked(v)} />
              )}
              <ModeTag agent={agent} />
            </>
          }
        />
      </div>
    </section>
  );
}

// ---------------------------------------------------------------- 一段對話

type Tab = "chat" | "diff";

function ChatPane({ id, fold, onChat }: { id: string; fold: ReactNode; onChat: (c: ChatView | null) => void }) {
  const ev = useChatEvents(id);
  const chat = ev.chat;
  useEffect(() => onChat(chat ?? null), [chat, onChat]);
  const [tab, setTab] = useState<Tab>("chat");
  const act = useAction();
  const [closing, setClosing] = useState(false);
  const [stopping, setStopping] = useState(false);
  /** 送出中的是停止或結束 (只在按下的那顆轉圈) */
  const [doing, setDoing] = useState<"stop" | "close" | "reopen" | null>(null);
  const post = (path: string, body: unknown, done?: string) => act.run(() => api(path, { method: "POST", body }), done).then((ok) => (ev.refresh(), ok));
  const stop = () => {
    setDoing("stop");
    void post("/api/chats/stop", { id }, "已停止這個回合");
  };
  const state = chat?.state ?? "";
  const taskId = chat?.task_id ?? null;
  return (
    <section className="ch-main" aria-label="對話">
      <div className="ch-head">
        {fold}
        <h1 className="ch-title">{chat ? <Txt value={chat.title} /> : "…"}</h1>
        {chat && (
          <span className="ch-tags">
            <Dot tone={chatLabel(state).tone}>{chatLabel(state).text}</Dot>
            <a className="ch-agent" href={href({ page: "agent", name: chat.agent })}>
              <AgentName name={chat.agent} />
            </a>
            <a className="tag" href={href({ page: "environment", name: chat.environment })}>
              {clean(chat.environment)}
            </a>
            {chat.origin === "auto" && <span className="tag">Auto</span>}
            {chat.task_id !== null && (
              <a className="tag" href={href({ page: "tasks", id: chat.task_id })}>
                任務 #{chat.task_id}
              </a>
            )}
          </span>
        )}
        <span className="sp" />
        {canStop(state) && (
          <Btn className="danger" busy={act.busy && doing === "stop"} disabled={act.busy} onClick={() => (taskId !== null ? setStopping(true) : stop())}>
            停止
          </Btn>
        )}
        {(canClose(state) || canReopen(state)) && (
          // 不常用、不急的操作收在「⋯」選單 (停止要即時，留在外面)
          <Menu label="對話操作" title="對話操作" buttonClass="btn ch-more" disabled={act.busy} button={act.busy && (doing === "close" || doing === "reopen") ? <Spinner size={16} /> : <Icon name="more" />}>
            {({ close }) => (
              <>
                {canClose(state) && (
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      close(false);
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
                      setDoing("reopen");
                      void post("/api/chats/reopen", { id }, "已取消封存");
                    }}
                  >
                    取消封存
                  </button>
                )}
              </>
            )}
          </Menu>
        )}
      </div>
      <div className="tabs ch-tabs" role="tablist" aria-label="檢視">
        {(
          [
            ["chat", "對話"],
            ["diff", "變更"],
          ] as const
        ).map(([t, label]) => (
          <button key={t} type="button" role="tab" aria-selected={tab === t} className={tab === t ? "on" : undefined} onClick={() => setTab(t)}>
            {label}
          </button>
        ))}
      </div>
      <MessageBar error={act.error ?? ev.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {tab === "chat" ? (
        <Conversation key={id} ev={ev} agent={chat?.agent ?? ""} busy={act.busy} onPermit={(request_id, allow) => {
          setDoing(null);
          void post("/api/chats/permit", { id, request_id, allow }, allow ? "已允許" : "已拒絕");
        }} />
      ) : chat ? (
        <DiffPane chat={chat} />
      ) : (
        <div className="ch-body" />
      )}
      {chat && (
        <SendBox
          key={id}
          chat={chat}
          onSend={(text) => {
            setDoing(null);
            return post("/api/chats/send", { id, text }, canSend(chat.state) ? undefined : "已排入，回合結束後送出");
          }}
          onUnqueue={(queue_id) => void post("/api/chats/unqueue", { id, queue_id }, "已取消排入的訊息")}
        />
      )}
      <Confirm
        message={closing ? "封存這段對話？" : null}
        title="封存對話"
        confirmLabel="封存"
        facts={[
          ["之後", "只能看；取消封存後可以再送出"],
          ...(chat?.threads
            ? ([["Thread", "回合已結束的 Thread 一併封存"]] as [string, string][])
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
        facts={[
          ["任務", taskId !== null ? `#${taskId} 標為失敗` : "—"],
          ["對話", "回到閒置，可以再送出"],
        ]}
        onCancel={() => setStopping(false)}
        onConfirm={() => {
          setStopping(false);
          stop();
        }}
      />
    </section>
  );
}

/** 下一句：回合結束時送出；回合進行中送出的排入 (回合結束後合併成下一個回合自動送出，送出前可取消)。
 *  Enter 送出、Shift+Enter 換行 */
function SendBox({ chat, onSend, onUnqueue }: { chat: ChatView; onSend: (text: string) => Promise<boolean>; onUnqueue: (id: number) => void }) {
  const [text, setText] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const ok = canType(chat.state);
  const queued = chat.queued ?? [];
  const submit = async () => {
    if (!ok || busy) return;
    const local = checkChatText(text);
    setErr(local);
    if (local) return;
    setBusy(true);
    if (await onSend(text)) setText("");
    setBusy(false);
  };
  const placeholder =
    chat.state === "closed" ? "對話已封存，取消封存後可以送出" : canSend(chat.state) ? `回覆 ${clean(chat.agent)}` : ok ? "回合進行中：送出的訊息會在回合結束後送出" : "這個狀態不能送出";
  return (
    <div className="ch-send">
      {queued.length > 0 && (
        <ul className="ch-queue" aria-label="排入的訊息">
          {queued.map((q) => (
            <li key={q.id} className="ch-queued">
              <span className="ch-queued-tag">排入</span>
              <span className="ch-queued-text" title={clean(q.text)}>
                <Txt value={q.text} />
              </span>
              <button type="button" className="icon-btn sm" aria-label={`取消排入的訊息 ${q.id}`} title="取消" onClick={() => onUnqueue(q.id)}>
                <Icon name="x" size={14} />
              </button>
            </li>
          ))}
        </ul>
      )}
      <Composer
        value={text}
        onChange={setText}
        onSubmit={() => void submit()}
        label="下一句"
        placeholder={placeholder}
        disabled={!ok}
        busy={busy}
        error={err}
        tools={
          <>
            <AgentName name={chat.agent} />
            <ModeTag agent={chat.agent} />
          </>
        }
      />
    </div>
  );
}

// ---------------------------------------------------------------- 內容

/** 接近底部時才自動捲到最新 (往上看舊的內容時不打擾) */
const STICK_PX = 80;

function Conversation({ ev, agent, busy, onPermit }: { ev: ReturnType<typeof useChatEvents>; agent: string; busy: boolean; onPermit: (requestId: string, allow: boolean) => void }) {
  const items = groupEvents(ev.events);
  // 主對話：Thread 操作的 tool 與「回合結束」折疊，留下 Thread 的通知與主對話的回覆
  const coordinator = (ev.chat?.threads ?? 0) > 0 && ev.chat?.parent === null;
  const ask = activeAsk(items, ev.chat);
  const box = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  // 長的對話只把最後 shown 項放進 DOM；「顯示較早的」往前加 WINDOW 項，捲動位置維持在原本的內容
  const [shown, setShown] = useState(WINDOW);
  const from = visibleFrom(items.length, shown);
  const fromBottom = useRef<number | null>(null);
  const sig = `${items.length}:${ev.chat?.state ?? ""}:${ask ?? ""}`;
  useLayoutEffect(() => {
    const el = box.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [sig]);
  useLayoutEffect(() => {
    const el = box.current;
    if (el && fromBottom.current !== null) el.scrollTop = el.scrollHeight - fromBottom.current;
    fromBottom.current = null;
  }, [shown]);
  return (
    <div
      ref={box}
      className="ch-body"
      aria-busy={ev.loading || undefined}
      onScroll={(e) => {
        const el = e.currentTarget;
        stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < STICK_PX;
      }}
    >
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
            setShown((n) => n + WINDOW);
          }}
        >
          顯示較早的 {Math.min(from, WINDOW)} 項 (還有 {from} 項)
        </button>
      )}
      <ol className="ch-items">
        {foldRows(items.slice(from), coordinator, from).map((row) => {
          const i = row.index;
          const first = row.kind === "item" ? row.item : row.items[0];
          return (
          <li key={first?.seq ?? i} className={row.kind === "item" ? `ch-i ch-i-${row.item.kind}` : "ch-i ch-i-fold"}>
            {/* 每段回覆的開頭標出是哪個 Agent (同 Claude 網頁版的回覆開頭) */}
            {first?.kind !== "user" && agent !== "" && (i === 0 || items[i - 1]?.kind === "user") && (
              <div className="ch-who">
                <AgentName name={agent} />
              </div>
            )}
            {row.kind === "item" ? (
              <ItemView it={row.item} permit={row.item.seq === ask ? (ev.chat?.permit ?? null) : null} busy={busy} onPermit={onPermit} />
            ) : (
              <details className="ch-quiet">
                <summary>
                  <Icon name="next" size={12} />
                  {foldLabel(row.items)}
                </summary>
                {row.items.map((it) => (
                  <div key={it.seq} className={`ch-i-${it.kind}`}>
                    <ItemView it={it} permit={null} busy={busy} onPermit={onPermit} />
                  </div>
                ))}
              </details>
            )}
          </li>
          );
        })}
      </ol>
      {ev.chat?.state === "running" && <RunningLine tool={runningTool(items)} />}
    </div>
  );
}

/** 折疊列的標題：幾個 Thread 操作、幾個回合結束 */
function foldLabel(items: readonly Item[]): string {
  const ops = items.filter((it) => it.kind === "tool").length;
  const ends = items.length - ops;
  return [ops > 0 ? `${ops} 個 Thread 操作` : "", ends > 0 ? `${ends > 1 ? `${ends} 個` : ""}回合結束` : ""].filter(Boolean).join("、");
}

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

function ItemView({ it, permit, busy, onPermit }: { it: Item; permit: PermitView | null; busy: boolean; onPermit: (requestId: string, allow: boolean) => void }) {
  switch (it.kind) {
    case "user":
      return it.from === null ? (
        <div className="ch-bubble">{it.text}</div>
      ) : (
        <div className="ch-bubble from-main">
          <span className="ch-from">
            <Icon name="org" />
            主對話 <Txt value={it.from} />
          </span>
          {it.text}
        </div>
      );
    case "notice":
      return <p className="ch-notice">{it.text}</p>;
    case "text":
      return (
        <div className="ch-text">
          <Markdown source={it.text} />
          {it.truncated && <p className="dim">{TRUNCATED_MARK}</p>}
        </div>
      );
    case "tool": {
      const spawned = spawnedThread(it);
      return (
        <>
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
        {spawned && (
          <a className="co-chip" href={href({ page: "chats", id: spawned.id })}>
            <Icon name="org" size={14} />
            開了 Thread{spawned.agent !== "" && <> · <AgentName name={spawned.agent} /></>}
            <Icon name="next" size={12} />
          </a>
        )}
        </>
      );
    }
    case "permit":
      return <PermitCard it={it} permit={permit} busy={busy} onPermit={onPermit} />;
    case "end":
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
    case "other":
      return <span className="dim">{it.name}</span>;
  }
}

const PERMIT_TEXT: Record<Exclude<PermitState, "ask">, { text: string; tone: Tone }> = {
  allowed: { text: "已允許", tone: "ok" },
  denied: { text: "已拒絕", tone: "bad" },
  expired: { text: "沒有回答，已拒絕", tone: "bad" },
  void: { text: "回合已結束，視為拒絕", tone: "off" },
};

/** 權限詢問：tool 與輸入 (純文字)、允許與拒絕、剩餘時間；回答後顯示結果與時間 */
function PermitCard({ it, permit, busy, onPermit }: { it: Extract<Item, { kind: "permit" }>; permit: PermitView | null; busy: boolean; onPermit: (requestId: string, allow: boolean) => void }) {
  const [now, setNow] = useState(() => Date.now());
  const live = permit !== null;
  useEffect(() => {
    if (!live) return;
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [live]);
  const st = permitState(it, live, now, permit?.expires_ms ?? null);
  // 按下的是允許或拒絕 (送出中只在那顆轉圈)
  const [answer, setAnswer] = useState<boolean | null>(null);
  const answerWith = (allow: boolean) => {
    if (!permit) return;
    setAnswer(allow);
    onPermit(permit.request_id, allow);
  };
  const input = permit ? permitInput(permit) : shown(it.input, it.truncated);
  return (
    <section className={st === "ask" ? "ch-permit ask" : "ch-permit"} aria-label="權限詢問">
      <div className="ch-permit-h">
        <span>
          要執行 <strong>{permit ? clean(permit.tool) : it.tool}</strong> 嗎？
        </span>
        <span className="sp" />
        {st === "ask" && permit && (
          <span className="ch-left num" title={formatMs(permit.expires_ms)}>
            剩 {countdown(permit.expires_ms, now)}
          </span>
        )}
      </div>
      {input !== "" && <LongPre text={input} />}
      {permit?.truncated && (
        <p className="dim ch-sha">
          完整輸入的 SHA-256 <span className="mono">{clean(permit.sha256)}</span>
        </p>
      )}
      {st === "ask" && permit ? (
        <div className="ch-permit-a">
          <Btn primary busy={busy && answer === true} disabled={busy} onClick={() => answerWith(true)}>
            允許
          </Btn>
          <Btn busy={busy && answer === false} disabled={busy} onClick={() => answerWith(false)}>
            拒絕
          </Btn>
          <span className="sp" />
          <InfoTip id={`permit-${it.seq}`} text="只對這一次呼叫生效；要一律允許時修改 Agent 的 Tool 權限。10 分鐘沒有回答視為拒絕。" />
        </div>
      ) : (
        st !== "ask" && (
          <p className="ch-permit-r">
            <Dot tone={PERMIT_TEXT[st].tone}>{PERMIT_TEXT[st].text}</Dot>
            {it.answeredMs !== null && <span className="dim"> · {shortTime(it.answeredMs)}</span>}
          </p>
        )
      )}
    </section>
  );
}

// ---------------------------------------------------------------- 變更

/** diff 上色的行數上限：超過時整段以純文字顯示 */
const COLOR_LINES = 20000;

function DiffPane({ chat }: { chat: ChatView }) {
  // 選單：先用總覽的 Agent 登記的 repo，讀到 diff 後以它回傳的清單為準
  const dash = useApi<DashboardView>("/api/dashboard?range=1h");
  const known = (dash.data?.repos ?? []).filter((r) => r.agent === chat.agent).map((r) => r.path);
  const [repo, setRepo] = useState<string | null>(null);
  const first = repo ?? known[0] ?? null;
  const diff = useApi<DiffView>(first === null ? null : `/api/chats/diff${query({ id: chat.id, repo: first })}`, { keep: true, keepKey: chat.id });
  const repos = diff.data?.repos ?? known;
  const text = diff.data ? cleanBlock(diff.data.diff) : "";
  const stat = diffStat(text);
  const lines = text === "" ? [] : text.replace(/\n$/, "").split("\n");
  return (
    <div className="ch-body ch-diff">
      <div className="ch-diff-h">
        {repos.length > 0 && first !== null && <Select name="repo" label="Repo" value={first} options={repos.map((r) => ({ value: r, label: clean(r) }))} onChange={setRepo} />}
        {diff.data && (
          <span className="chip">
            {stat.files} 個檔案 · +{stat.add} −{stat.del}
          </span>
        )}
        {diff.data?.running === false && <Tip tone="warn" text="Environment 的容器沒在執行，無法讀取變更" />}
        {diff.data?.truncated && <Tip tone="warn" text="變更超過 2 MiB，只顯示前面的部分 (檔案數與行數也只算這部分)" />}
        <span className="sp" />
        <button type="button" className="icon-btn" aria-label="重新整理" title="重新整理" disabled={first === null} onClick={diff.reload}>
          {diff.refreshing ? <Spinner /> : <Icon name="refresh" />}
        </button>
      </div>
      {diff.error && (
        <p>
          <BadText>
            <Txt value={diff.error} />
          </BadText>
        </p>
      )}
      {dash.data && first === null && <div className="empty">沒有登記的 repo</div>}
      {dash.error && first === null && (
        <p>
          <BadText>
            <Txt value={dash.error} />
          </BadText>
        </p>
      )}
      {diff.data && lines.length === 0 && <div className="empty">沒有變更</div>}
      {lines.length > 0 &&
        (lines.length > COLOR_LINES ? (
          <pre className="ch-diff-t">{text}</pre>
        ) : (
          <pre className="ch-diff-t">
            {lines.map((l, i) => (
              <span key={i} className={`dl dl-${diffKind(l)}`}>
                {l}
                {"\n"}
              </span>
            ))}
          </pre>
        ))}
    </div>
  );
}
