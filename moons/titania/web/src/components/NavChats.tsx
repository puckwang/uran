// 左側導覽下方的對話清單 (像 Claude 網頁版的「最近」)：最近有活動的在前，捲到底時再多顯示 STEP 段 (無限捲動)。
// 已封存的不列 (在全部對話頁看)；狀態以 Agent 頭像的外框顏色表示 (文字在 title 與 aria-label)。
// 篩選 (Agent) 與「依 Agent 分群」收在漏斗按鈕的選單。
// 遠端控制開的對話 (唯讀) 依時間排在其中，標題前有手機圖示。
// Thread 依層級縮排在開它的對話底下，預設收合；滑鼠移到主對話的頭像時，頭像變成展開、收合的開關。

import { useHref, hostKey, HostTag, ItemScope, joinChats, type OnHost, useJoined, useMerged } from "../lib/hosts";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import type { AgentView, ChatList, ChatView, FlowRun } from "../api/types";
import { levelClass, nestThreads, type ChatGroup } from "../lib/chat";
import { openByChat, useConfirmations } from "../lib/confirmations";
import { runNeedsYou, runState } from "../lib/flows";
import { chatLabel } from "../lib/labels";
import { planFraction, planText } from "../lib/plan";
import { navAgentFilter, navFolded, navGrouped } from "../lib/prefs";
import { useFeatures } from "../lib/features";
import { clean } from "../lib/text";
import { isUnread, useSeen } from "../lib/unread";
import { AgentAvatar, type AvatarRing } from "./AgentAvatar";
import { Icon } from "./Icon";
import { ChatRowMenu, RenameChatDialog } from "./ChatMenu";
import { Menu } from "./Menu";
import { POLL } from "./OverviewContext";
import { RemoteMenu } from "./RemoteMenu";
import { Txt } from "./ui";

/** 一次多顯示的段數 */
export const STEP = 40;

/**
 * 對話狀態 → 頭像外框：完成 (待審查) 綠、執行中與等你回答橘 (執行中外框有動畫)、閒置黑、封存灰、失敗紅。
 * 回合結束後還沒打開過的另在列尾標圓點、標題加粗 (lib/unread)
 */
export function chatRing(state: string): AvatarRing {
  switch (state) {
    case "review":
      return "done";
    case "running":
      return "live";
    case "waiting":
      return "wait";
    case "failed":
      return "bad";
    case "closed":
      return "off";
    default:
      return "idle";
  }
}

type Nested = { id: string; parent?: string | null; state: string };

/** 往上的每一層 (由近到遠)；層數最多 3，另防資料互相指向 */
function ancestors<T extends Nested>(c: T, by: ReadonlyMap<string, T>): T[] {
  const out: T[] = [];
  for (let p = by.get(c.parent ?? ""); p && p !== c && out.length < 8 && !out.includes(p); p = by.get(p.parent ?? "")) out.push(p);
  return out;
}

/** 有 Thread (含下層的) 等你回答的最上層主對話 */
export function threadsWaiting(rows: readonly Nested[]): ReadonlySet<string> {
  const by = new Map(rows.map((c) => [c.id, c]));
  return new Set(rows.filter((c) => c.state === "waiting").flatMap((c) => ancestors(c, by).slice(-1)).map((c) => c.id));
}

/** 對話 → 底下 (含下層的) 執行中的 Thread 段數；沒有的不列。每一層都算：上一層被篩掉或封存時，中間那層自成一列 */
export function threadsRunning(rows: readonly Nested[]): ReadonlyMap<string, number> {
  const by = new Map(rows.map((c) => [c.id, c]));
  const out = new Map<string, number>();
  for (const c of rows) if (c.state === "running") for (const p of ancestors(c, by)) out.set(p.id, (out.get(p.id) ?? 0) + 1);
  return out;
}

/** 主對話那列要標的執行中 Thread 段數：扣掉底下列出的 (它們自己的頭像會轉) */
export const hiddenRuns = (id: string, listed: readonly { chat: { state: string } }[], runs: ReadonlyMap<string, number>): number => Math.max(0, (runs.get(id) ?? 0) - listed.filter((t) => t.chat.state === "running").length);

/** `hiddenRuns` 的說明 (title 與螢幕閱讀器) */
const runsText = (n: number): string => (n > 0 ? `${n} 段 Thread 執行中` : "");

/** 等你處理的排在最前 (其餘維持原本的順序) */
export const waitingFirst = <T,>(rows: readonly T[], first: (x: T) => boolean): T[] => [...rows.filter(first), ...rows.filter((x) => !first(x))];

/** 一組裡有等你回答的 (對話本身或顯示的 Thread) */
const groupWaits = (g: ChatGroup<{ state: string }>): boolean => g.chat.state === "waiting" || g.threads.some((t) => t.chat.state === "waiting");

/** 上面列出的對話：已封存的不列 (在全部對話頁看)，開著的 `current` 例外；Thread 收在開它的對話底下，中間那段已封存時收到再上一層。
 * agent 不為空時只列它的。`waiting`：另外要排最前的對話 */
export function navChats<T extends { id: string; parent?: string | null; state: string; agent?: string }>(rows: readonly T[], agent = "", waiting: ReadonlySet<string> = new Set(), current: string | null = null): ChatGroup<T>[] {
  // 清單最近有活動的在前：一組排在其中最近有活動的那段的位置 (剛有動靜的 Thread 不會跟著閒置的主對話沉下去)
  const at = new Map(rows.map((c, i) => [c.id, i]));
  const place = (g: ChatGroup<T>) => Math.min(...[g.chat, ...g.threads.map((t) => t.chat)].map((c) => at.get(c.id)!));
  const first = (g: ChatGroup<T>) => groupWaits(g) || waiting.has(g.chat.id);
  const picked = rows.filter((c) => agent === "" || c.agent === agent);
  const by = new Map(picked.map((c) => [c.id, c]));
  const listed = (c: T) => c.state !== "closed" || c.id === current;
  const parentOf = (c: T) => {
    let up = c.parent;
    // 層數最多 3，另防資料互相指向
    for (let i = 0; i < 8; i++) {
      const p = by.get(up ?? "");
      if (!p || listed(p)) break;
      up = p.parent;
    }
    return up;
  };
  return waitingFirst(nestThreads(picked.filter(listed), parentOf).sort((a, b) => place(a) - place(b)), first);
}

/** 依 Agent 分群的一群；key：`<主機>/<Agent>`，這台電腦的只有 Agent */
export interface AgentSection<T> {
  key: string;
  agent: string;
  host?: string;
  groups: ChatGroup<T>[];
  remotes: RemoteItem[];
}

/** 一段遠端控制的對話 (看得到內容的)；沒有執行中、等你的狀態 */
export interface RemoteItem {
  remote: string;
  agent: string;
  host?: string;
  title: string;
  last_ms: number;
}

/** 各 Agent 的遠端對話，新的在前 */
export const remoteItems = (agents: readonly OnHost<AgentView>[]): RemoteItem[] =>
  agents
    .flatMap((a) => (a.remote?.chats ?? []).flatMap((c) => (c.id ? [{ remote: c.id, agent: a.name, host: a.host, title: c.title, last_ms: c.last_ms }] : [])))
    .sort((a, b) => b.last_ms - a.last_ms);

/** 把新的在前的 `extra` 依時間插進 `base`，`base` 維持原本的順序；不插在 `pinned` (排最前的) 之前 */
export function weave<A, B>(base: readonly A[], extra: readonly B[], at: (a: A) => number, extraAt: (b: B) => number, pinned: (a: A) => boolean): (A | B)[] {
  const rest = [...extra];
  const out: (A | B)[] = [];
  for (const x of base) {
    while (rest.length > 0 && !pinned(x) && extraAt(rest[0]!) > at(x)) out.push(rest.shift()!);
    out.push(x);
  }
  return [...out, ...rest];
}

/** 一組最後的活動 */
const groupAt = (g: ChatGroup<{ updated_ms: number }>): number => Math.max(g.chat.updated_ms, ...g.threads.map((t) => t.chat.updated_ms));

/** 依主對話的 Agent 分群 (Thread 跟著主對話)；順序固定不隨活動跳動：這台電腦的在前，再依主機與名稱。群內維持原本的順序 */
export function agentSections<T extends { agent: string; host?: string }>(groups: readonly ChatGroup<T>[], remotes: readonly RemoteItem[] = []): AgentSection<T>[] {
  const out = new Map<string, AgentSection<T>>();
  const of = ({ agent, host }: { agent: string; host?: string }) => {
    const key = hostKey(host, agent);
    const sec = out.get(key) ?? { key, agent, host, groups: [], remotes: [] };
    out.set(key, sec);
    return sec;
  };
  for (const g of groups) of(g.chat).groups.push(g);
  for (const r of remotes) of(r).remotes.push(r);
  const cmp = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  return [...out.values()].sort((a, b) => cmp(a.host ?? "", b.host ?? "") || cmp(a.agent, b.agent));
}

/** 每群先列幾段 (不含縮排的 Thread) */
export const SECTION = 5;

/** 沒按「再顯示」時列出的：前 SECTION 段，加上後面等你的、開著的與 `marked` 的 (標題收合時標出的，展開後要找得到) */
export const sectionShown = <T extends { id: string; state: string }, X extends ChatGroup<T> | RemoteItem = ChatGroup<T>>(rows: readonly X[], current: string | null, waiting: ReadonlySet<string>, marked: (c: T) => boolean = () => false): X[] =>
  rows.filter((g: ChatGroup<T> | RemoteItem, i) => i < SECTION || ("remote" in g ? g.remote === current : groupWaits(g) || waiting.has(g.chat.id) || [g.chat, ...g.threads.map((t) => t.chat)].some((c) => c.id === current || marked(c))));

/** 一群裡等你的段數：等你回答的對話與 Thread，加上流程或沒列出的 Thread 在等你的主對話 (`waiting`) */
export const sectionWaits = (groups: readonly ChatGroup<{ id: string; state: string }>[], waiting: ReadonlySet<string>): number =>
  groups.reduce((n, g) => n + ([g.chat, ...g.threads.map((t) => t.chat)].filter((c) => c.state === "waiting").length || (waiting.has(g.chat.id) ? 1 : 0)), 0);

type Listed = ChatGroup<OnHost<ChatView>> | OnHost<FlowRun>;

/** 清單上的執行與對話：流程的步驟不逐一列出，從對話開始的執行收在那段對話，其他的各一列，依最後活動排在各組對話之間。`waiting`：另外排最前的對話 (navChats) */
export function withRuns(open: readonly ChatGroup<OnHost<ChatView>>[], runs: readonly OnHost<FlowRun>[], waiting: ReadonlySet<string> = new Set()): Listed[] {
  const listed = new Set(open.flatMap((g) => [g.chat.id, ...g.threads.map((t) => t.chat.id)]));
  const own = runs.filter((r) => !listed.has(r.chat ?? ""));
  return [...own.filter(runNeedsYou), ...weave(open, own.filter((r) => !runNeedsYou(r)), groupAt, (r) => r.updated_ms, (g) => groupWaits(g) || waiting.has(g.chat.id))];
}

const isRun = (x: Listed | RemoteItem): x is OnHost<FlowRun> => !("threads" in x) && !("remote" in x);

/** 再加上遠端對話 */
export const withRemotes = <X extends Listed>(rows: readonly X[], remotes: readonly RemoteItem[], waiting: ReadonlySet<string>): (X | RemoteItem)[] =>
  weave(
    rows,
    remotes,
    (x) => (isRun(x) ? x.updated_ms : groupAt(x as ChatGroup<OnHost<ChatView>>)),
    (r) => r.last_ms,
    (x) => (isRun(x) ? runNeedsYou(x) : groupWaits(x as ChatGroup<OnHost<ChatView>>) || waiting.has((x as ChatGroup<OnHost<ChatView>>).chat.id)),
  );

/** 有流程在等你的對話 */
export const flowsWaiting = (runs: readonly OnHost<FlowRun>[]): ReadonlySet<string> => new Set(runs.filter((r) => (r.chat ?? null) !== null && runNeedsYou(r)).map((r) => r.chat!));

function RunRow({ r, onPick }: { r: OnHost<FlowRun>; onPick: () => void }) {
  const href = useHref();
  const needs = runNeedsYou(r);
  const label = `${clean(r.text)}，流程「${clean(r.name)}」，${needs ? "等你" : runState(r.status).label}`;
  return (
    <li className="navc-li">
      <a href={href({ page: "flows", open: { kind: "run", id: r.id } })} className="navc-row" aria-label={label} title={label} onClick={onPick}>
        <span className="navc-flow">
          <Icon name="flow" size={16} />
        </span>
        <span className="navc-row-t">
          <Txt value={r.text} />
        </span>
        <HostTag host={r.host} />
        {needs && <span className="navc-wait">等你</span>}
      </a>
    </li>
  );
}

/** 遠端對話：沒有狀態，頭像不加外框。own：在它的 Agent 的群裡，手機圖示放在狀態的位置 */
function RemoteRow({ r, own, on, onPick }: { r: RemoteItem; own: boolean; on: boolean; onPick: () => void }) {
  const href = useHref();
  const title = clean(r.title) || "(沒有標題)";
  return (
    <li className="navc-li">
      <a href={href({ page: "remoteChat", name: r.agent, id: r.remote })} className={`navc-row${on ? " on" : ""}`} aria-current={on ? "page" : undefined} aria-label={`${title}，${clean(r.agent)}，遠端對話，唯讀`} title={`${title} (遠端對話，唯讀)`} onClick={onPick}>
        {own ? (
          <span className="navc-phone">
            <Icon name="phone" size={14} />
          </span>
        ) : (
          <AgentAvatar name={r.agent} size="sm" />
        )}
        <span className="navc-row-t">
          {!own && <Icon name="phone" size={12} />}
          <Txt value={title} />
        </span>
        {!own && <HostTag host={r.host} />}
      </a>
    </li>
  );
}

/** 主對話那列的待追認數：它與所有 Thread 的，扣掉底下列出的 Thread 自己標的 */
export const hiddenConfirms = (id: string, listed: readonly { chat: { id: string } }[], n: { own: ReadonlyMap<string, number>; all: ReadonlyMap<string, number> }): number => listed.reduce((k, t) => k - (n.own.get(t.chat.id) ?? 0), n.all.get(id) ?? 0);

/** 篩選的 Agent：已經沒有它的對話 (刪除、改名) 時當成全部 (同全部對話頁) */
export const navAgent = (agents: readonly string[], agent: string): string => (agents.includes(agent) ? agent : "");

/** 沒有頭像時的狀態：顏色同頭像外框，形狀也不同 (完成實心圓、等你三角形、失敗方形、執行中轉圈、其他空心圓) */
const StateMark = ({ state }: { state: string }) => <span className={`navc-st navc-st-${chatRing(state)}`} aria-hidden="true" />;

/** 列尾的「轉圈 + 段數」：底下沒列出的 Thread 在執行 (主對話自己的狀態在頭像外框) */
export const RunsMark = ({ n }: { n: number }) => (
  <span className="navc-runs num" title={runsText(n)}>
    <StateMark state="running" />
    <span aria-hidden="true">{n}</span>
    <span className="sr-only">{runsText(n)}</span>
  </span>
);

/** level：縮排在主對話底下的第幾層 Thread (0 為不縮排，沒有縮排的 Thread 以圖示表示)；toggle：蓋在頭像上的開關；under：在哪個 Agent 的群裡 (同一個 Agent 的不重複頭像，只留狀態) */
function Row({ c, under, level = 0, toggle, current, unread = false, threadWaits = false, threadRuns = 0, flowWaits = false, confirms = 0, top, onPick, onRename, onChanged }: { top?: string; c: OnHost<ChatView>; under?: string; level?: number; toggle?: ReactNode; current: string | null; unread?: boolean; threadWaits?: boolean; threadRuns?: number; flowWaits?: boolean; confirms?: number; onPick: () => void; onRename: (c: ChatView) => void; onChanged: () => void }) {
  const href = useHref();
  const on = c.id === current;
  const l = chatLabel(c.state);
  const status = [unread ? `${l.text}，未讀` : l.text, threadWaits ? "有 Thread 等你回答" : "", runsText(threadRuns), flowWaits ? "流程等你" : "", confirms > 0 ? `${confirms} 筆待追認` : "", planText(c.plan)].filter(Boolean).join("，");
  return (
    <li className={level > 0 ? levelClass("navc-li navc-nested", level) : "navc-li"}>
      {toggle}
      <a href={href({ page: "chats", id: c.id })} className={`navc-row${on ? " on" : ""}${unread ? " unread" : ""}`} aria-current={on ? "page" : undefined} aria-label={[clean(c.title), clean(c.agent), level > 0 ? `第 ${level} 層 Thread` : "", status].filter(Boolean).join("，")} title={`${clean(c.title)} (${status})`} onClick={onPick}>
        {under === hostKey(c.host, c.agent) ? <StateMark state={c.state} /> : <AgentAvatar name={c.agent} size="sm" ring={chatRing(c.state)} progress={planFraction(c.plan)} />}
        <span className="navc-row-t">
          {(c.parent ?? null) !== null && level === 0 && <Icon name="branch" size={12} />}
          <Txt value={c.title} />
        </span>
        {level === 0 ? under === undefined && <HostTag host={c.host} /> : c.host !== top && <HostTag host={c.host} here />}
        {(c.state === "waiting" || threadWaits || flowWaits) && <span className="navc-wait">{c.state === "waiting" ? "等你" : threadWaits ? "Thread 等你" : "流程等你"}</span>}
        {threadRuns > 0 && !threadWaits && <RunsMark n={threadRuns} />}
        {confirms > 0 && <span className="navc-cf num">{confirms}</span>}
        {unread && <span className={c.state === "failed" ? "navc-dot bad" : "navc-dot done"} aria-hidden="true" />}
      </a>
      <ChatRowMenu c={c} onRename={() => onRename(c)} onChanged={onChanged} />
    </li>
  );
}

type RowOf = (c: OnHost<ChatView>, level: number, listed: ChatGroup<OnHost<ChatView>>["threads"], folded: boolean, toggle?: ReactNode, top?: string) => ReactNode;

/** 一組：對話與縮排在底下的 Thread。預設收合；開啟的是其中的 Thread，或有 Thread 等你回答時展開，你按過後依你的選擇 */
function Group({ g, current, row }: { g: ChatGroup<OnHost<ChatView>>; current: string | null; row: RowOf }) {
  const [pref, setPref] = useState<boolean | null>(null);
  const n = g.threads.length;
  if (n === 0) return row(g.chat, 0, [], false);
  const open = pref ?? g.threads.some((t) => t.chat.id === current || t.chat.state === "waiting");
  const toggle = (
    <button type="button" className="navc-fold" aria-expanded={open} aria-label={`${open ? "收合" : "展開"} Thread：${clean(g.chat.title)}`} title={open ? "收合 Thread" : `展開 ${n} 段 Thread`} onClick={() => setPref(!open)}>
      <span className="navc-fold-i">
        <Icon name={open ? "down" : "next"} size={14} />
      </span>
    </button>
  );
  return (
    <>
      {row(g.chat, 0, open ? g.threads : [], !open, toggle)}
      {open && g.threads.map((t) => row(t.chat, t.level, [], false, undefined, g.chat.host))}
    </>
  );
}

/** 標題的「+」：在那台主機開 */
function NewIn({ agent, label, onPick }: { agent: string; label: string; onPick: () => void }) {
  const href = useHref();
  return (
    <a href={href({ page: "newChat", agent })} className="navc-new" aria-label={label} title="新增對話" onClick={onPick}>
      <Icon name="add" size={14} />
    </a>
  );
}

/** 一個 Agent 的群：點標題收合 (存在這個瀏覽器)；收合時標題標出裡面等你的、執行中的、未讀與待追認。
 * 只有標題屬於那台主機：底下可能有在這台電腦執行的 Thread，各依自己的 `host` */
function Section({ s, current, waiting, seen, confirms: byChat, onPick, row, remoteRow }: { s: AgentSection<OnHost<ChatView>>; current: string | null; waiting: ReadonlySet<string>; seen: Parameters<typeof isUnread>[1]; confirms: ReadonlyMap<string, number>; onPick: () => void; row: RowOf; remoteRow: (r: RemoteItem, own: boolean) => ReactNode }) {
  const [folded, setFolded] = navFolded.use();
  const [all, setAll] = useState(false);
  const keys = folded === "" ? [] : folded.split(",");
  const open = !keys.includes(s.key);
  const chats = s.groups.flatMap((g) => [g.chat, ...g.threads.map((t) => t.chat)]);
  const waits = sectionWaits(s.groups, waiting);
  const live = chats.some((c) => c.state === "running");
  const unread = chats.filter((c) => isUnread(c, seen, current));
  const holds = !open && (chats.some((c) => c.id === current) || s.remotes.some((r) => r.remote === current));
  // 主對話的數字含它所有 Thread 的 (也含沒列出的)
  const confirms = s.groups.reduce((n, g) => n + (byChat.get(g.chat.id) ?? 0), 0);
  const rows = withRemotes(s.groups, s.remotes, waiting);
  const first = sectionShown<OnHost<ChatView>, (typeof rows)[number]>(rows, current, waiting, (c) => isUnread(c, seen, current) || (byChat.get(c.id) ?? 0) > 0);
  // 寬度有限：有等你的時只標它與待追認，其他的在 title
  const status = open ? "" : [waits > 0 ? `${waits} 段等你` : "", live ? "執行中" : "", unread.length > 0 ? `${unread.length} 段未讀` : "", confirms > 0 ? `${confirms} 筆待追認` : ""].filter(Boolean).join("，");
  const name = [clean(s.agent), s.host ? `在 ${s.host}` : ""].filter(Boolean).join("，");
  return (
    <li className="navc-sec">
      <div className="navc-sh">
        <button type="button" className={holds ? "navc-sb on" : "navc-sb"} aria-expanded={open} aria-label={[name, status].filter(Boolean).join("，")} title={status || undefined} onClick={() => setFolded((open ? [...keys, s.key] : keys.filter((k) => k !== s.key)).join(","))}>
          <Icon name={open ? "down" : "next"} size={12} />
          <ItemScope of={s}>
            <AgentAvatar name={s.agent} size="sm" />
          </ItemScope>
          <span className="navc-sn">{clean(s.agent)}</span>
          <HostTag host={s.host} />
          <span className="sp" />
          {!open && live && waits === 0 && <StateMark state="running" />}
          {!open && waits > 0 && <span className="navc-wait">{waits} 段等你</span>}
          {!open && confirms > 0 && <span className="navc-cf num">{confirms}</span>}
          {!open && unread.length > 0 && waits === 0 && <span className={unread.some((c) => c.state === "failed") ? "navc-dot bad" : "navc-dot done"} />}
        </button>
        <ItemScope of={s}>
          <span className="navc-remote">
            <RemoteMenu agent={s.agent} />
          </span>
          <NewIn agent={s.agent} label={`新增對話：${name}`} onPick={onPick} />
        </ItemScope>
      </div>
      {open && (
        <ul className="navc-rows">
          {(all ? rows : first).map((g) => ("remote" in g ? remoteRow(g, true) : <Group key={g.chat.id} g={g} current={current} row={row} />))}
          {first.length < rows.length && (
            <li>
              <button type="button" className="navc-sm" aria-expanded={all} onClick={() => setAll(!all)}>
                {all ? "顯示較少" : `再顯示 ${rows.length - first.length} 段`}
              </button>
            </li>
          )}
        </ul>
      )}
    </li>
  );
}

/** 篩選的選單：依 Agent 分群的開關、Agent */
function Filters({ agents, agent }: { agents: string[]; agent: string }) {
  const [, setAgent] = navAgentFilter.use();
  const [grouped, setGrouped] = navGrouped.use();
  const active = agent !== "";
  return (
    <Menu label="篩選對話" title="篩選" buttonClass={active ? "navc-f on" : "navc-f"} button={<Icon name="filter" size={14} />}>
      {({ close }) => (
        <>
          <button
            type="button"
            role="menuitemcheckbox"
            aria-checked={grouped === "on"}
            className="menu-item"
            onClick={() => {
              setGrouped(grouped === "on" ? "off" : "on");
              close();
            }}
          >
            <Icon name={grouped === "on" ? "check" : "bot"} />
            依 Agent 分群
          </button>
          <div className="menu-sep" role="separator" />
          {["", ...agents].map((a) => (
            <button
              key={a || "*"}
              type="button"
              role="menuitemradio"
              aria-checked={a === agent}
              className="menu-item"
              onClick={() => {
                setAgent(a);
                close();
              }}
            >
              {a === "" ? <Icon name={agent === "" ? "check" : "bot"} /> : <AgentAvatar name={a} size="sm" />}
              {a === "" ? "所有 Agent" : clean(a)}
            </button>
          ))}
        </>
      )}
    </Menu>
  );
}

/** 捲到底再多顯示 STEP 段：`total` 為清單的段數，`end` 放在最後一列 */
function useMore(total: number) {
  const [count, setCount] = useState(STEP);
  const end = useRef<HTMLLIElement>(null);
  const more = total > count;
  useEffect(() => {
    const el = end.current;
    if (!el || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver((es) => {
      if (es.some((e) => e.isIntersecting)) setCount((n) => n + STEP);
    });
    io.observe(el);
    return () => io.disconnect();
  }, [more]);
  return { count, end: more && <li ref={end} className="navc-more" aria-hidden="true" /> };
}

/** current：開著的對話或遠端對話 */
export function NavChats({ current, onPick }: { current: string | null; onPick: () => void }) {
  const list = useJoined<ChatList>("/api/chats?status=all", joinChats, { ...POLL, keep: true });
  const [picked] = navAgentFilter.use();
  // 流程的步驟在流程看，大廳的在大廳看
  const all = (list.data?.chats ?? []).filter((c) => c.origin !== "flow" && c.origin !== "lobby");
  const features = useFeatures();
  const remoteOn = features.on("remote");
  // 關閉時不讀，也不顯示上次讀到的
  const agentList = useMerged<AgentView>(remoteOn ? "/api/agents" : null, { ...POLL, keep: true }).data;
  const allRemotes = remoteOn ? remoteItems(agentList ?? []) : [];
  const runs = features.on("flows") ? (list.data?.runs ?? []) : [];
  const flowWaits = flowsWaiting(runs);
  const agents = [...new Set([...all, ...allRemotes].map((c) => c.agent))].sort();
  const agent = navAgent(agents, picked);
  const waits = threadsWaiting(all);
  const runningIn = threadsRunning(all);
  const waiting = new Set([...waits, ...flowWaits]);
  const chats = navChats(all, agent, waiting, current);
  const remotes = allRemotes.filter((r) => agent === "" || r.agent === agent);
  const open = withRemotes(withRuns(chats, agent === "" ? runs : [], waiting), remotes, waiting);
  const cf = useConfirmations().list;
  // 主對話的待追認含沒列出的 Thread (收合、被篩掉、超過清單上限)；`listed`：底下列出的 Thread，各標各的
  const confirms = useMemo(() => ({ own: openByChat(cf, true), all: openByChat(cf, false) }), [cf]);
  const [grouped] = navGrouped.use();
  // 分群時沒有捲到底再載入 (關掉分群後重新開始觀察)
  const openMore = useMore(grouped === "on" ? 0 : open.length);
  const [renaming, setRenaming] = useState<OnHost<ChatView> | null>(null);
  // 完成未讀：開著的對話由對話頁記為看過 (左側收起時也記)
  const [seen] = useSeen();
  const rowIn = (under?: string): RowOf => (c, level, listed, folded, toggle, top) => (
    <ItemScope key={c.id} of={c}>
      <Row top={top} c={c} under={under} level={level} toggle={toggle} current={current} unread={isUnread(c, seen, current)} threadWaits={(folded || agent !== "") && waits.has(c.id)} threadRuns={level > 0 ? 0 : hiddenRuns(c.id, listed, runningIn)} flowWaits={flowWaits.has(c.id)} confirms={level > 0 ? confirms.own.get(c.id) : hiddenConfirms(c.id, listed, confirms)} onPick={onPick} onRename={setRenaming} onChanged={list.reload} />
    </ItemScope>
  );
  const row = rowIn();
  // 分群時流程的執行不屬於任何 Agent：等你的在最上面，其他的在最下面
  const sections = grouped === "on" ? agentSections(chats, remotes) : null;
  const remoteRow = (r: RemoteItem, own: boolean) => (
    <ItemScope key={`remote-${hostKey(r.host, r.remote)}`} of={r}>
      <RemoteRow r={r} own={own} on={r.remote === current} onPick={onPick} />
    </ItemScope>
  );
  const single = (x: Listed | RemoteItem) =>
    "remote" in x ? (
      remoteRow(x, false)
    ) : isRun(x) ? (
      <ItemScope key={`run-${hostKey(x.host, x.id)}`} of={x}>
        <RunRow r={x} onPick={onPick} />
      </ItemScope>
    ) : (
      <Group key={x.chat.id} g={x} current={current} row={row} />
    );
  return (
    <div className="navc" aria-label="對話">
      <div className="navc-h">
        <span className="navc-t">對話</span>
        <span className="sp" />
        <Filters agents={agents} agent={agent} />
      </div>
      <ul className="navc-rows">
        {list.initial && (
          <li className="navc-empty">
            <span className="skel skel-line" aria-hidden="true" />
          </li>
        )}
        {list.data && open.length === 0 && <li className="navc-empty">{agent ? "沒有符合的對話" : "沒有對話"}</li>}
        {sections ? (
          <>
            {open.filter((x) => isRun(x) && runNeedsYou(x)).map(single)}
            {sections.map((x) => (
              <Section key={x.key} s={x} current={current} waiting={waiting} seen={seen} confirms={confirms.all} onPick={onPick} row={rowIn(x.key)} remoteRow={remoteRow} />
            ))}
            {open.filter((x) => isRun(x) && !runNeedsYou(x)).map(single)}
          </>
        ) : (
          <>
            {open.slice(0, openMore.count).map(single)}
            {openMore.end}
          </>
        )}
      </ul>
      <ItemScope of={renaming}>
        <RenameChatDialog chat={renaming} onClose={() => setRenaming(null)} onDone={list.reload} />
      </ItemScope>
    </div>
  );
}
