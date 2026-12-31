// 對話大廳 (#/lobby，docs/web/lobby.md)：以 @ 指定 Agent 發話。你的一則訊息是一個話題，回覆排在它下面；
// 只顯示結論、進度與要你回答的事，完整的過程在右分割打開。

import { apiOn, hostKey, HostTag, ItemScope, useHost, useHostApi, useHref, useGo, useHosts, useRemotes, tagged, type HostName, type OnHost } from "../lib/hosts";
import { farName, splitFar } from "../lib/hostScope";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { AgentView, LobbyMessage, LobbySeat, LobbyTopic, LobbyTopics, PermitGrant } from "../api/types";
import { AgentAvatar } from "../components/AgentAvatar";
import { errText, useMounted } from "../components/ChatDialogs";
import { Composer } from "../components/Composer";
import { Icon } from "../components/Icon";
import { chatRing } from "../components/NavChats";
import { Waiting } from "../components/Orbit";
import { POLL } from "../components/OverviewContext";
import { useTextMenu } from "../components/SlashMenu";
import { Splitter } from "../components/Splitter";
import { Btn, Confirm, CopyButton, Dot, InlineError, LoadFailed, MessageBar, SearchBox, Txt, When } from "../components/ui";
import { announce } from "../lib/announce";
import { APPROVAL_QUERY, sideAt } from "../lib/router";
import { chatDraft, setChatDraft, useChatDraft } from "../lib/chatDrafts";
import { OutgoingActions, SendMark, whyText } from "../components/Outgoing";
import { checkChatText } from "../lib/chat";
import { arrived, retry, send, settle, takeBack, useOutgoing, type Outgoing } from "../lib/outbox";
import { closeConfirmations, useConfirmPanel } from "../lib/confirmations";
import { reasonText } from "../lib/coreText";
import { formatMs } from "../lib/format";
import { agentLabel } from "../lib/labels";
import { allOf, insertMention, isLong, mentions, onlyAgent, quote, recipients, RECENT, replies, saidParts, seatLabel, seatPlan, seatShown, topicBusy, topicOrder, topicTitle, topicWaits, toEveryone, typingMention } from "../lib/lobby";
import { FilesOf, FileViewer } from "../components/FilePath";
import { useFilePanel } from "../components/FilePanel";
import { MentionText } from "../components/ThreadMention";
import { Markdown } from "../lib/markdown";
import { NO_MENTIONS } from "../lib/mentions";
import { chatFileWidth, chatSideWidth } from "../lib/prefs";
import { TICK_MS, useTick } from "../lib/stamp";
import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { nfc } from "../lib/validate";
import { useNarrow, useTight } from "../lib/viewport";
import { ChatPane, chatRoom, GRANT_DONE, PermitGroup, SPLIT_MIN } from "./Chats";
import { RefText } from "../components/RefText";

/** 新話題的草稿；回覆為 `lobby <話題 id>`，其他主機的前面加上主機。選過的 Agent 記在同名加 ` to` */
const NEW_TOPIC = "lobby";
const draftKey = (host: HostName, topic: number | null): string => hostKey(host, topic === null ? NEW_TOPIC : `${NEW_TOPIC} ${topic}`);
/** 你的訊息裡最新的編號 */
const newest = (topics: readonly LobbyTopic[]): number => Math.max(0, ...topics.flatMap((t) => t.messages.map((m) => m.id)));
/** 清單裡已經有這一則 (送出後才出現、文字相同) */
const landed = (items: readonly Outgoing[], topics: readonly LobbyTopic[]): Set<string> =>
  arrived(items, topics.flatMap((t) => t.messages.filter((m) => (m.agent ?? null) === null).map((m) => ({ kind: "user" as const, seq: m.id, text: m.text }))).sort((a, b) => a.seq - b.seq), []);
/** 送到後最多等清單多久 (文字被遮蔽時對不上) */
const SHOW_MS = 5000;
const picksOf = (raw: string): string[] => (raw === "" ? [] : raw.split("\n"));

export function Lobby({ closed, side }: { closed: boolean; side: string | null }) {
  const go = useGo();
  const href = useHref();
  const path = `/api/lobby?status=${closed ? "closed" : "open"}`;
  const list = useApi<LobbyTopics>(path, { ...POLL, keep: true, keepKey: String(closed) });
  // 其他主機自己開的話題列在同一個清單 (新話題一律在這台)；那台的大廳關著時沒有
  const far = useRemotes<LobbyTopics>(path);
  const agents = useApi<AgentView[]>("/api/agents", POLL).data;
  const act = useAction();
  const newKey = draftKey(useHost(), null);
  const parts = [{ host: null as HostName, data: list.data }, ...far].flatMap((p) => (p.data === null ? [] : [{ host: p.host, data: p.data }]));
  const byHost = useRef<ReadonlyMap<HostName, LobbyTopics>>(new Map());
  byHost.current = new Map(parts.map((p) => [p.host, p.data]));
  const latestOn = (host: HostName): Latest => ({
    get current() {
      return byHost.current.get(host)?.topics ?? [];
    },
  });
  const [q, setQ] = useState("");
  useTick(TICK_MS);
  const now = Date.now();
  const all = topicOrder(parts.flatMap((p) => tagged(p.host, p.data.topics)));
  const needle = q.trim().toLowerCase();
  const topics = needle === "" ? all : all.filter((t) => t.messages.some((m) => clean(m.text).toLowerCase().includes(needle)));
  const waiting = all.filter(topicWaits);

  const wrap = useRef<HTMLDivElement>(null);
  const tight = useTight(wrap, SPLIT_MIN);
  const narrow = useNarrow() || tight;
  const beside = side === null ? null : sideAt(side);
  const seat = beside === null ? null : (all.flatMap((t) => t.seats).find((s) => s.chat === beside.id) ?? null);
  // 待追認的側欄與右分割一次只開一個：後開的為準 (同對話頁)
  const confirming = useConfirmPanel().open;
  const shown = useRef({ side: null as string | null, confirming: false });
  useEffect(() => {
    const was = shown.current;
    shown.current = { side, confirming };
    if (!confirming || side === null || (was.side === side && was.confirming)) return;
    if (was.side !== side) closeConfirmations();
    else go({ page: "lobby", closed }, true);
  }, [side, confirming, closed]);
  const files = useFilePanel(wrap, narrow);
  const closeFile = files.close;
  useEffect(() => closeFile(), [side, closeFile]);
  useEffect(() => {
    if (confirming) closeFile();
  }, [confirming, closeFile]);
  useEffect(() => {
    if (files.on) closeConfirmations();
  }, [files.on]);
  const split = !narrow && (side !== null || files.beside);
  const scope = useHost();
  const joined = useHosts();
  /** 「看過程」：其他主機的 Agent 的對話在那一台；從這裡連不到時為 null */
  const openSide = (on: HostName): OpenSide => (agent, chat) => {
    const [host] = splitFar(agent);
    if (host !== null && (on !== null || scope !== null || !joined.some((h) => h.name === host))) return null;
    const at = host ?? on;
    return narrow ? href({ page: "chats", id: chat, ...(at === null ? {} : { host: at }) }) : href({ page: "lobby", closed, side: hostKey(at, chat) });
  };
  // 焦點：開啟時移到右分割的標題，關閉時回到原本的「看過程」
  const last = useRef(side);
  useEffect(() => {
    const from = last.current;
    last.current = side;
    if (from === side || narrow) return;
    const to = side !== null ? "#ch-side h2" : `.lb a[href="${CSS.escape(href({ page: "lobby", closed, side: from }))}"]`;
    document.querySelector<HTMLElement>(to)?.focus({ preventScroll: true });
  }, [side, narrow]);

  // 進來時、送出新話題後停在最下面
  const body = useRef<HTMLDivElement>(null);
  const [toEnd, setToEnd] = useState(0);
  const loaded = list.data !== null;
  useLayoutEffect(() => {
    if (loaded) body.current?.scrollTo({ top: body.current.scrollHeight });
  }, [loaded, closed, toEnd]);

  // 展開過的不自己收起來 (做完、變成舊話題時正在看)；進行中與等你的一律展開
  const [folds, setFolds] = useState<Record<string, boolean>>({});
  const open = new Set(topics.filter((t, i) => topicBusy(t) || (folds[keyOf(t)] ?? (needle !== "" || i >= topics.length - RECENT))).map(keyOf));
  const openKey = [...open].join();
  useEffect(() => setFolds((f) => (openKey === "" || openKey.split(",").every((id) => f[id]) ? f : { ...f, ...Object.fromEntries(openKey.split(",").map((id) => [id, true])) })), [openKey]);

  const remotes = useRemotes<AgentView[]>("/api/agents");
  const seats: Seats | null = agents === null ? null : [{ host: null, data: agents }, ...remotes].flatMap(({ host, data }) => (data ?? []).filter((a) => a.configured).map((agent) => ({ name: host === null ? agent.name : farName(host, agent.name), host, agent })));
  // 其他主機的話題只能找那台自己的 Agent，名稱與它的大廳相同
  const seatsOn = (host: HostName): Seats | null => (host === null || seats === null ? seats : seats.filter((s) => s.host === host).map((s) => ({ ...s, name: s.agent.name, host: null })));
  const postOn = (on: HostName): Post => (path, body, done, host = on) => act.run(() => apiOn(host)(path, { method: "POST", body }), done).then((ok) => (list.reload(), ok));
  const jump = () => {
    const el = document.getElementById(`lb-${keyOf(waiting[0]!)}`);
    el?.scrollIntoView({ block: "start" });
    el?.focus({ preventScroll: true });
  };
  return (
    <FileViewer.Provider value={files.viewer}>
    <div className="page ch-page">
      <div ref={wrap} className={split ? "ch-wrap split" : "ch-wrap"}>
        <section className="ch-main lb" aria-label="大廳">
          <div className="ch-head">
            {closed && (
              <a className="btn sm" href={href({ page: "lobby" })}>
                <Icon name="prev" />
                大廳
              </a>
            )}
            <h1 className="ch-title">{closed ? "已封存的話題" : "大廳"}</h1>
            <HostTag host={scope} always />
            <span className="ch-tools">
              {waiting.length > 0 && (
                <button type="button" className="btn sm lb-wait" onClick={jump}>
                  {waiting.length} 個話題等你
                </button>
              )}
              <SearchBox className="lb-q" value={q} onChange={setQ} placeholder="搜尋話題" />
              {!closed && (
                <a className="btn sm" href={href({ page: "lobby", closed: true })}>
                  已封存
                </a>
              )}
            </span>
          </div>
          <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
          <div ref={body} className="lb-b" tabIndex={-1}>
            <div className="lb-c">
              {list.error !== null && (list.data === null ? <LoadFailed error={list.error} onRetry={list.reload} /> : <InlineError error={list.error} onRetry={list.reload} />)}
              {list.initial && <Waiting text="讀取話題中" />}
              {parts.some((p) => p.data.truncated) && <p className="dim lb-more">只列出最近的 {all.length} 個話題</p>}
              {list.data && topics.length === 0 && <div className="empty">{needle !== "" ? "沒有符合的話題" : closed ? "沒有已封存的話題" : "還沒有話題"}</div>}
              {topics.map((t) => (
                <ItemScope key={keyOf(t)} of={t}>
                <Topic
                  t={t}
                  open={open.has(keyOf(t))}
                  onFold={(v) => setFolds((f) => ({ ...f, [keyOf(t)]: v }))}
                  now={now}
                  agents={seatsOn(t.host ?? null)}
                  side={side}
                  busy={act.busy}
                  relay={byHost.current.get(t.host ?? null)?.mentions ?? 0}
                  openSide={openSide(t.host ?? null)}
                  post={postOn(t.host ?? scope)}
                  latest={latestOn(t.host ?? null)}
                  onSent={list.reload}
                  onQuote={(m) => {
                    const who = (m.agent ?? null) === null || t.host === undefined || splitFar(m.agent!)[0] !== null ? m : { ...m, agent: farName(t.host, m.agent!) };
                    setChatDraft(newKey, quote(who, chatDraft(newKey)));
                    if (closed) go({ page: "lobby" });
                    else document.querySelector<HTMLElement>(".lb-s textarea")?.focus();
                  }}
                />
                </ItemScope>
              ))}
              {!closed && <Leaving topic={null} topics={list.data?.topics ?? []} />}
            </div>
          </div>
          {!closed && (
            <div className="lb-s">
              <div className="lb-c">
                <Say topic={null} fallback={null} agents={seats} label="新話題" placeholder="開始新話題，輸入 @ 指定 Agent" latest={latestOn(null)} onSend={() => setToEnd((n) => n + 1)} onSent={() => (list.reload(), setToEnd((n) => n + 1))} />
              </div>
            </div>
          )}
        </section>
        {split && <Splitter key={files.beside ? "file" : "side"} store={files.beside ? chatFileWidth : chatSideWidth} name="--ch-side-w" grow={-1} room={chatRoom} label="右分割的寬度" controls="ch-side" />}
        {files.panel}
        {split && !files.beside && beside !== null && (
          <ItemScope of={beside}>
          <ChatPane
            key={side}
            id={beside.id}
            side
            title={seat ? `${clean(seat.agent)} 的過程` : undefined}
            lead={
              <a className="icon-btn" href={href({ page: "lobby", closed, host: scope })} aria-label="關閉右分割" title="關閉">
                <Icon name="x" />
              </a>
            }
          />
          </ItemScope>
        )}
      </div>
    </div>
    </FileViewer.Provider>
  );
}

// ---------------------------------------------------------------- 話題

/** 分辨各台的話題 (編號會相同) */
const keyOf = (t: OnHost<LobbyTopic>): string => hostKey(t.host, t.id);

/** `host` 省略時在話題那一台執行 */
type Post = (path: string, body: unknown, done?: string, host?: HostName) => Promise<boolean>;
type OpenSide = (agent: string, chat: string) => string | null;
/** 可以 @ 的 Agent；其他主機的 `name` 為 `<主機>:<Agent>` */
type Seats = readonly { name: string; host: HostName; agent: AgentView }[];

const At = ({ name }: { name: string }) => <span className="lb-at">@{clean(name)}</span>;

function Topic({ t, open, onFold, now, agents, side, busy, relay, openSide, post, latest, onSent, onQuote }: { latest: Latest; t: OnHost<LobbyTopic>; open: boolean; onFold: (open: boolean) => void; now: number; agents: Seats | null; side: string | null; busy: boolean; relay: number; openSide: OpenSide; post: Post; onSent: () => void; onQuote: (m: LobbyMessage) => void }) {
  const title = topicTitle(t);
  const n = replies(t);
  if (!open)
    return (
      <article id={`lb-${keyOf(t)}`} className="lbtp">
        <button type="button" className="lb-mini" aria-expanded={false} onClick={() => onFold(true)}>
          <Icon name="next" size={14} />
          <b>
            <Txt value={title} />
          </b>
          <HostTag host={t.host} />
          <span className="dim">{n > 0 ? `${n} 則回覆` : "沒有回覆"}</span>
          <When ts={t.updated_ms} now={now} className="lb-t" />
        </button>
      </article>
    );
  const held = t.held ?? [];
  const waits = topicWaits(t);
  const on = side !== null && t.seats.some((s) => s.chat === sideAt(side)?.id);
  const doAct = (act: unknown, done?: string) => void post("/api/lobby/act", { topic: t.id, do: act }, done);
  return (
    <article id={`lb-${keyOf(t)}`} className={`lbtp${waits ? " ask" : on ? " on" : ""}`} tabIndex={-1} aria-label={`話題：${title}`}>
      {t.messages.map((m, i) => (
        <div key={m.id} className="lb-m">
          {(m.agent ?? null) === null ? (
            <Said m={m} host={i === 0 ? t.host : undefined} chat={t.seats.find((s) => splitFar(s.agent)[0] === null)?.chat ?? null} now={now} first={i === 0} onFold={i === 0 && !topicBusy(t) ? () => onFold(false) : undefined} />
          ) : (
            <Reply m={m} now={now} process={m.chat !== undefined && t.seats.some((s) => s.chat === m.chat) ? openSide(m.agent!, m.chat) : null} onQuote={() => onQuote(m)} />
          )}
          {i === 0 && t.skipped > 0 && <p className="dim lb-more">中間還有 {t.skipped} 則，在「看過程」裡看</p>}
        </div>
      ))}
      {t.seats.filter(seatShown).map((s) => (
        <Seat key={s.chat} s={s} busy={busy} process={openSide(s.agent, s.chat)} post={post} onRetry={() => doAct({ action: "retry", chat: s.chat }, `已請 ${clean(s.agent)} 再試一次`)} />
      ))}
      {held.map((h) => (
        <div key={h.message} className="lb-held" role="status">
          <span>
            Agent 之間已經接力 {relay} 次，還有 {h.count} 則沒送出
          </span>
          <Btn className="sm" disabled={busy} onClick={() => doAct({ action: "continue", message: h.message }, "已繼續")}>
            繼續
          </Btn>
        </div>
      ))}
      <Leaving topic={t.id} topics={[t]} />
      <ReplyBox t={t} agents={agents} latest={latest} onSent={onSent} />
    </article>
  );
}

/** 目前的話題 (送出後等它出現時用最新的) */
type Latest = { readonly current: readonly LobbyTopic[] };

/** 送出中與沒送出的 (lib/outbox)；清單裡有了就不再顯示 */
function Leaving({ topic, topics }: { topic: number | null; topics: readonly LobbyTopic[] }) {
  const key = draftKey(useHost(), topic);
  const mine = useOutgoing(key);
  const got = useMemo(() => landed(mine, topics), [mine, topics]);
  useEffect(() => settle(key, got), [key, got]);
  const shown = mine.filter((x) => !got.has(x.id));
  const take = (id: string) => {
    const x = takeBack(key, id, key);
    if (x === null) return;
    setChatDraft(key, [x.text, chatDraft(key)].filter((t) => t !== "").join("\n"));
    setChatDraft(`${key} to`, [...new Set([...picksOf(x.note), ...picksOf(chatDraft(`${key} to`))])].join("\n"));
  };
  if (shown.length === 0) return null;
  const list = shown.map((x) => (
    <div key={x.id} className={topic === null ? "lb-me" : "lb-me next"}>
      <span className="lb-me-x">
        <RefText value={x.text} />
        {x.state === "failed" && (
          <span className="lb-err" role="alert">
            沒有送出：
            <Txt value={whyText(x.error ?? "")} />
          </span>
        )}
      </span>
      <SendMark state={x.state === "failed" ? "failed" : "sending"} />
      <OutgoingActions x={x} onRetry={(id) => retry(key, id)} onTake={take} />
    </div>
  ));
  return topic === null ? <article className="lbtp">{list}</article> : <>{list}</>;
}

/** 你說的 */
/** chat：這個話題的一段對話 (檔案由它的 Agent 讀；所有 Agent 共用 workspace) */
function Said({ m, host, chat, now, first, onFold }: { m: LobbyMessage; /** 話題在哪一台 */ host?: string; chat: string | null; now: number; first: boolean; onFold?: () => void }) {
  return (
    <div className={first ? "lb-me" : "lb-me next"}>
      <FilesOf.Provider value={chat}>
        <span className="lb-me-x">{saidParts(clean(m.text), m.to).map((p, i) => (typeof p === "string" ? <MentionText key={i} text={p} mentions={NO_MENTIONS} /> : <At key={i} name={p.agent} />))}</span>
      </FilesOf.Provider>
      <HostTag host={host} />
      <When ts={m.created_ms} now={now} className="lb-t" />
      {onFold && (
        <button type="button" className="icon-btn sm" aria-label="收合話題" title="收合" aria-expanded onClick={onFold}>
          <Icon name="down" size={14} />
        </button>
      )}
    </div>
  );
}

function Row({ agent, state, children, head }: { agent: string; state?: LobbySeat; head: ReactNode; children?: ReactNode }) {
  const [host, name] = splitFar(agent);
  return (
    <div className="lb-r">
      <ItemScope of={host === null ? null : { host }}>
        <AgentAvatar name={name} size="sm" ring={state ? chatRing(state.state === "queued" || state.offline ? "idle" : state.state) : undefined} />
      </ItemScope>
      <div className="lb-n">
        <b>{clean(name)}</b>
        <HostTag host={host} />
        {head}
      </div>
      <div className="lb-x">{children}</div>
    </div>
  );
}

/** Agent 說的：回合的結論，或交給別的 Agent 的話 */
function Reply({ m, now, process, onQuote }: { m: LobbyMessage; now: number; process: string | null; onQuote: () => void }) {
  const [all, setAll] = useState(false);
  const handed = m.to.length > 0;
  const long = isLong(m.text);
  const held = new Set(m.held ?? []);
  const [far] = splitFar(m.agent!);
  const files = far !== null && process === null ? null : (m.chat ?? null);
  return (
    <Row
      agent={m.agent!}
      head={
        <>
          {handed && (
            <span className="dim">
              交給{" "}
              {m.to.map((a) => (
                <span key={a}>
                  <At name={a} />
                  {held.has(a) && " (還沒送出)"}{" "}
                </span>
              ))}
            </span>
          )}
          {m.untrusted && (
            <span className="tag warn" title="這段對話處理過不受信任的任務，其他 Agent 讀不到這則回覆">
              只有你看得到
            </span>
          )}
          <When ts={m.created_ms} now={now} className="lb-t" />
        </>
      }
    >
      <div className={`${handed ? "lb-via" : "ch-text"}${long && !all ? " lb-cut" : ""}`}>
        {/* 路徑是它那一台的 */}
        <ItemScope of={far === null ? null : { host: far }}>
          <FilesOf.Provider value={files}>
            <Markdown source={m.text} linkify paths={files !== null} />
          </FilesOf.Provider>
        </ItemScope>
      </div>
      <div className="lb-go">
        {long && (
          <button type="button" aria-expanded={all} onClick={() => setAll(!all)}>
            {all ? "收合" : "顯示全部"}
          </button>
        )}
        {process !== null && <a href={process}>看過程</a>}
        {!handed && (
          <button type="button" title="帶到新話題" onClick={onQuote}>
            引用
          </button>
        )}
        <CopyButton text={m.text} label="回覆" />
      </div>
    </Row>
  );
}

/** 還沒做完的：狀態、進度、等你回答的詢問、失敗的原因 */
function Seat({ s, busy, process, post, onRetry }: { s: LobbySeat; busy: boolean; process: string | null; post: Post; onRetry: () => void }) {
  const href = useHref();
  const l = seatLabel(s);
  const plan = seatPlan(s);
  const [host, name] = splitFar(s.agent);
  // 連不過去的主機的詢問在那一台回答
  const permits = process === null ? [] : (s.permits ?? []);
  const permit = (request_id: string, allow: boolean, grant?: PermitGrant) => void post("/api/chats/permit", { id: s.chat, request_id, allow, ...(grant ? { grant } : {}) }, allow ? (grant ? GRANT_DONE[grant] : "已允許") : "已拒絕", host ?? undefined);
  // 逐個送出：各自綁定內容、各記一筆稽核；有一個失敗就停下來顯示原因
  const permitAll = async (ids: string[]) => {
    for (const id of ids) if (!(await post("/api/chats/permit", { id: s.chat, request_id: id, allow: true }, `已允許 ${ids.length} 個`, host ?? undefined))) return;
  };
  const failed = s.error ?? null;
  return (
    <Row
      agent={s.agent}
      state={s}
      head={
        <>
          <Dot tone={l.tone}>{l.text}</Dot>
          {(s.resume_ms ?? null) !== null && <span className="dim">{formatMs(s.resume_ms!)} 自動繼續</span>}
          {plan !== "" && <span className="dim lb-plan">{plan}</span>}
        </>
      }
    >
      {failed !== null && s.state !== "running" && (
        <p className="lb-err">
          <Txt value={reasonText(failed) ?? failed} />
        </p>
      )}
      {permits.length > 0 && <PermitGroup permits={permits} busy={busy} onPermit={permit} onPermitAll={(ids) => void permitAll(ids)} />}
      <div className="lb-go">
        {failed !== null && s.state !== "running" && s.state !== "gone" && (
          <button type="button" disabled={busy} onClick={onRetry}>
            再試一次
          </button>
        )}
        {s.approval && process !== null && <a href={href({ page: "approvals", filter: { ...APPROVAL_QUERY, agent: name } })}>檢視並核准</a>}
        {process !== null && <a href={process}>看過程</a>}
      </div>
    </Row>
  );
}

/** 話題下的回覆：平時只是一行，點了才打開輸入框 */
function ReplyBox({ t, agents, latest, onSent }: { latest: Latest; t: LobbyTopic; agents: Seats | null; onSent: () => void }) {
  const [text] = useChatDraft(draftKey(useHost(), t.id));
  const [open, setOpen] = useState(false);
  const only = onlyAgent(t);
  if (!open && text === "")
    return (
      <button type="button" className="lb-rp" onClick={() => setOpen(true)}>
        {only !== null ? `回覆 ${clean(only)}` : "回覆，輸入 @ 指定 Agent"}
      </button>
    );
  return (
    <div className="lb-reply">
      <Say topic={t.id} fallback={only} agents={agents} label="回覆" placeholder={only !== null ? `回覆 ${clean(only)}，或輸入 @ 指定別的 Agent` : "輸入 @ 指定 Agent"} autoFocus={open} latest={latest} onSend={() => setOpen(false)} onSent={onSent} />
    </div>
  );
}

// ---------------------------------------------------------------- 輸入框

/** agent 為 null：那一台的所有 Agent (count 個) */
type Target = { key: string; host: HostName; agent: AgentView | null; count: number };

function Say({ topic, fallback, agents, label, placeholder, autoFocus = false, latest, onSend, onSent }: { latest: Latest; /** 按下送出 */ onSend: () => void; topic: number | null; fallback: string | null; agents: Seats | null; label: string; placeholder: string; autoFocus?: boolean; onSent: () => void }) {
  const api = useHostApi();
  const key = draftKey(useHost(), topic);
  const [text, setText] = useChatDraft(key);
  const [raw, setRaw] = useChatDraft(`${key} to`);
  const [caret, setCaret] = useState(text.length);
  const [want, setWant] = useState<{ at: number } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const mounted = useMounted();
  // 那台還沒讀到清單時，話題裡的照樣可以回覆
  const names = [...new Set([...(agents ?? []).map((a) => a.name), ...(fallback === null ? [] : [fallback])])];
  const picks = picksOf(raw);
  const to = recipients(text, picks, names, fallback);

  // 依主機分組，這台電腦的在前；`@vm:` 之後只剩那一台的
  const typing = typingMention(text, caret);
  const query = typing?.query ?? "";
  const groups = [...new Set((agents ?? []).map((a) => a.host))].map((host) => (agents ?? []).filter((a) => a.host === host));
  const choices: Target[] =
    typing === null
      ? []
      : groups.flatMap((group) => {
          const host = group[0]!.host;
          const found = group.filter((a) => a.name.includes(query)).sort((a, b) => Number(b.agent.name.startsWith(query)) - Number(a.agent.name.startsWith(query)));
          const whole = group.length > 1 && (query === "" || (host !== null && query === farName(host, "")));
          return [...found.map((a) => ({ key: a.name, host, agent: a.agent, count: 1 })), ...(whole ? [{ key: allOf(host), host, agent: null, count: group.length }] : [])];
        });
  const menu = useTextMenu(`${text}\n${typing?.from ?? -1}`, choices, {
    label: "Agent",
    pick: (c) => {
      if (typing === null) return;
      const next = insertMention(text, typing.from, caret, c.key);
      setText(next.text);
      setRaw([...new Set([...picks, c.key])].join("\n"));
      setCaret(next.caret);
      setWant({ at: next.caret });
    },
    row: (c) =>
      c.agent === null ? (
        <>
          <span>所有 Agent</span>
          <HostTag host={c.host} />
          <span className="dim fm-hint">{c.count} 個</span>
        </>
      ) : (
        <>
          <ItemScope of={c.host === null ? null : { host: c.host }}>
            <AgentAvatar name={c.agent.name} size="sm" />
          </ItemScope>
          <span>{clean(c.agent.name)}</span>
          <HostTag host={c.host} />
          <span className="dim fm-hint">{agentLabel(c.agent.state).text}</span>
        </>
      ),
  });

  const post = () => {
    const say = nfc(text);
    send(key, { text: say, after: newest(latest.current), note: raw }, null, async (x, { stage }) => {
      stage("sending");
      try {
        await api("/api/lobby/send", { method: "POST", body: { ...(topic === null ? {} : { topic }), agents: to, text: x.text, request: x.id } });
      } catch (e) {
        if (!mounted()) announce({ error: `訊息沒有送出：${errText(e)}` });
        throw e;
      }
      stage("sent");
      onSent();
      for (const until = Date.now() + SHOW_MS; Date.now() < until && !landed([x], latest.current).has(x.id); ) await new Promise((r) => window.setTimeout(r, 100));
    });
    setText("");
    setRaw("");
    onSend();
  };
  const submit = () => {
    const local = to.length === 0 ? (mentions(text, names) ? "從 @ 的選單選 Agent，自己打的不算" : "輸入 @，選一個 Agent") : checkChatText(nfc(text));
    setErr(local);
    if (local !== null) return;
    if (toEveryone(text, picks, names)) setConfirming(true);
    else post();
  };
  return (
    <>
      <Composer
        value={text}
        onChange={(v) => {
          setText(v);
          setErr(null);
          if (v === "") setRaw("");
        }}
        onSubmit={submit}
        label={label}
        placeholder={placeholder}
        disabled={agents === null || names.length === 0}
        error={err}
        autoFocus={autoFocus}
        menu={menu}
        caret={{ onMove: setCaret, want }}
        tools={
          text.trim() !== "" && to.length > 0 ? (
            <span className="lb-to">
              給 {to.length > 3 ? `${to.length} 個 Agent` : to.map(clean).join("、")}
            </span>
          ) : null
        }
      />
      <Confirm
        message={confirming ? `要讓 ${to.length} 個 Agent 都開始嗎？` : null}
        title="送給所有 Agent"
        confirmLabel={`送給 ${to.length} 個`}
        facts={[
          ["同時", "最多 8 個，其他排隊"],
          ["用量", "每個 Agent 各算各的"],
        ]}
        onCancel={() => setConfirming(false)}
        onConfirm={() => {
          setConfirming(false);
          post();
        }}
      />
    </>
  );
}
