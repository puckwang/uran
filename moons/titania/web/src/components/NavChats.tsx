// 左側導覽下方的對話清單 (像 Claude 網頁版的「最近」)：最近有活動的在前，捲到底時再多顯示 STEP 段 (無限捲動)。
// 只分未封存與已封存 (預設收起) 兩群；狀態以 Agent 頭像的外框顏色表示 (文字在 title 與 aria-label)。
// 篩選 (Agent) 收在漏斗按鈕的選單。
// Thread 依層級縮排在開它的對話底下，預設收合；滑鼠移到主對話的頭像時，頭像變成展開、收合的開關。

import { useHref, hostKey, HostTag, ItemScope, joinChats, type OnHost, useJoined } from "../lib/hosts";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import type { ChatList, ChatView, FlowRun } from "../api/types";
import { groupOpen, levelClass, nestThreads, type ChatGroup } from "../lib/chat";
import { openByChat, useConfirmations } from "../lib/confirmations";
import { runNeedsYou, runState } from "../lib/flows";
import { chatLabel } from "../lib/labels";
import { planFraction, planText } from "../lib/plan";
import { archivedOpen, navAgentFilter } from "../lib/prefs";
import { useFeatures } from "../lib/features";
import { clean } from "../lib/text";
import { isUnread, useSeen } from "../lib/unread";
import { AgentAvatar, type AvatarRing } from "./AgentAvatar";
import { Icon } from "./Icon";
import { ChatRowMenu, RenameChatDialog } from "./ChatMenu";
import { Menu } from "./Menu";
import { POLL } from "./OverviewContext";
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

/** 有 Thread (含下層的) 等你回答的最上層主對話 */
export function threadsWaiting(rows: readonly { id: string; parent?: string | null; state: string }[]): ReadonlySet<string> {
  const by = new Map(rows.map((c) => [c.id, c]));
  const out = new Set<string>();
  for (const c of rows) {
    if (c.state !== "waiting") continue;
    let top = c;
    // 層數最多 3，另防資料互相指向
    for (let i = 0; i < 8; i++) {
      const p = by.get(top.parent ?? "");
      if (!p) break;
      top = p;
    }
    if (top !== c) out.add(top.id);
  }
  return out;
}

/** 等你處理的排在最前 (其餘維持原本的順序) */
export const waitingFirst = <T,>(rows: readonly T[], first: (x: T) => boolean): T[] => [...rows.filter(first), ...rows.filter((x) => !first(x))];

/** 一組裡有等你回答的 (對話本身或顯示的 Thread) */
const groupWaits = (g: ChatGroup<{ state: string }>): boolean => g.chat.state === "waiting" || g.threads.some((t) => t.chat.state === "waiting");

/** 篩選後分成未封存與已封存 (同全部對話頁：整組都封存才算)，Thread 收在開它的對話底下；agent 不為空時只列它的。`waiting`：另外要排最前的對話 */
export function navChats<T extends { id: string; parent?: string | null; state: string; agent?: string }>(rows: readonly T[], agent = "", waiting: ReadonlySet<string> = new Set()): { open: ChatGroup<T>[]; archived: ChatGroup<T>[] } {
  // 清單最近有活動的在前：一組排在其中最近有活動的那段的位置 (剛有動靜的 Thread 不會跟著閒置的主對話沉下去)
  const at = new Map(rows.map((c, i) => [c.id, i]));
  const place = (g: ChatGroup<T>) => Math.min(...[g.chat, ...g.threads.map((t) => t.chat)].map((c) => at.get(c.id)!));
  const first = (g: ChatGroup<T>) => groupWaits(g) || waiting.has(g.chat.id);
  const groups = nestThreads(rows.filter((c) => agent === "" || c.agent === agent)).sort((a, b) => place(a) - place(b));
  return { open: waitingFirst(groups.filter(groupOpen), first), archived: groups.filter((g) => !groupOpen(g)) };
}

/** 清單上的執行與對話：流程的步驟不逐一列出，從對話開始的執行收在那段對話，其他的各一列，依最後活動排在各組對話之間 */
export function withRuns(open: readonly ChatGroup<OnHost<ChatView>>[], runs: readonly OnHost<FlowRun>[]): (ChatGroup<OnHost<ChatView>> | OnHost<FlowRun>)[] {
  const listed = new Set(open.flatMap((g) => [g.chat.id, ...g.threads.map((t) => t.chat.id)]));
  const own = runs.filter((r) => !listed.has(r.chat ?? ""));
  const first = own.filter(runNeedsYou);
  const rest = own.filter((r) => !runNeedsYou(r));
  const out: (ChatGroup<OnHost<ChatView>> | OnHost<FlowRun>)[] = [...first];
  for (const g of open) {
    while (rest.length > 0 && !groupWaits(g) && rest[0]!.updated_ms > Math.max(g.chat.updated_ms, ...g.threads.map((t) => t.chat.updated_ms))) out.push(rest.shift()!);
    out.push(g);
  }
  return [...out, ...rest];
}

const isRun = (x: ChatGroup<OnHost<ChatView>> | OnHost<FlowRun>): x is OnHost<FlowRun> => !("threads" in x);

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

/** 主對話那列的待確認數：它與所有 Thread 的，扣掉底下列出的 Thread 自己標的 */
export const hiddenConfirms = (id: string, listed: readonly { chat: { id: string } }[], n: { own: ReadonlyMap<string, number>; all: ReadonlyMap<string, number> }): number => listed.reduce((k, t) => k - (n.own.get(t.chat.id) ?? 0), n.all.get(id) ?? 0);

/** 篩選的 Agent：已經沒有它的對話 (刪除、改名) 時當成全部 (同全部對話頁) */
export const navAgent = (agents: readonly string[], agent: string): string => (agents.includes(agent) ? agent : "");

/** level：縮排在主對話底下的第幾層 Thread (0 為不縮排，沒有縮排的 Thread 以圖示表示)；toggle：蓋在頭像上的開關 */
function Row({ c, level = 0, toggle, current, unread = false, threadWaits = false, flowWaits = false, confirms = 0, onPick, onRename, onChanged }: { c: OnHost<ChatView>; level?: number; toggle?: ReactNode; current: string | null; unread?: boolean; threadWaits?: boolean; flowWaits?: boolean; confirms?: number; onPick: () => void; onRename: (c: ChatView) => void; onChanged: () => void }) {
  const href = useHref();
  const on = c.id === current;
  const l = chatLabel(c.state);
  const status = [unread ? `${l.text}，未讀` : l.text, threadWaits ? "有 Thread 等你回答" : "", flowWaits ? "流程等你" : "", confirms > 0 ? `${confirms} 筆待確認` : "", planText(c.plan)].filter(Boolean).join("，");
  return (
    <li className={level > 0 ? levelClass("navc-li navc-nested", level) : "navc-li"}>
      {toggle}
      <a href={href({ page: "chats", id: c.id })} className={`navc-row${on ? " on" : ""}${unread ? " unread" : ""}`} aria-current={on ? "page" : undefined} aria-label={[clean(c.title), clean(c.agent), level > 0 ? `第 ${level} 層 Thread` : "", status].filter(Boolean).join("，")} title={`${clean(c.title)} (${status})`} onClick={onPick}>
        <AgentAvatar name={c.agent} size="sm" ring={chatRing(c.state)} progress={planFraction(c.plan)} />
        <span className="navc-row-t">
          {(c.parent ?? null) !== null && level === 0 && <Icon name="branch" size={12} />}
          <Txt value={c.title} />
        </span>
        {level === 0 && <HostTag host={c.host} />}
        {(c.state === "waiting" || threadWaits || flowWaits) && <span className="navc-wait">{c.state === "waiting" ? "等你" : threadWaits ? "Thread 等你" : "流程等你"}</span>}
        {confirms > 0 && <span className="navc-cf num">{confirms}</span>}
        {unread && <span className={c.state === "failed" ? "navc-dot bad" : "navc-dot done"} aria-hidden="true" />}
      </a>
      <ChatRowMenu c={c} onRename={() => onRename(c)} onChanged={onChanged} />
    </li>
  );
}

/** 一組：對話與縮排在底下的 Thread。預設收合；開啟的是其中的 Thread，或有 Thread 等你回答時展開，你按過後依你的選擇 */
function Group({ g, current, row }: { g: ChatGroup<OnHost<ChatView>>; current: string | null; row: (c: OnHost<ChatView>, level: number, listed: ChatGroup<OnHost<ChatView>>["threads"], folded: boolean, toggle?: ReactNode) => ReactNode }) {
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
      {open && g.threads.map((t) => row(t.chat, t.level, [], false))}
    </>
  );
}

/** 篩選的選單：Agent */
function Filters({ agents, agent }: { agents: string[]; agent: string }) {
  const [, setAgent] = navAgentFilter.use();
  const active = agent !== "";
  return (
    <Menu label="篩選對話" title="篩選" buttonClass={active ? "navc-f on" : "navc-f"} button={<Icon name="filter" size={14} />}>
      {({ close }) => (
        <>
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

export function NavChats({ current, onPick }: { current: string | null; onPick: () => void }) {
  const list = useJoined<ChatList>("/api/chats?status=all", joinChats, { ...POLL, keep: true });
  const [picked] = navAgentFilter.use();
  const [arch, setArch] = archivedOpen.use();
  // 流程的步驟在流程看，大廳的在大廳看
  const all = (list.data?.chats ?? []).filter((c) => c.origin !== "flow" && c.origin !== "lobby");
  const runs = useFeatures().on("flows") ? (list.data?.runs ?? []) : [];
  const flowWaits = flowsWaiting(runs);
  const agents = [...new Set(all.map((c) => c.agent))].sort();
  const agent = navAgent(agents, picked);
  const waits = threadsWaiting(all);
  const { open: chats, archived } = navChats(all, agent, new Set([...waits, ...flowWaits]));
  const open = withRuns(chats, agent === "" ? runs : []);
  const cf = useConfirmations().list;
  // 主對話的待確認含沒列出的 Thread (收合、被篩掉、超過清單上限)；`listed`：底下列出的 Thread，各標各的
  const confirms = useMemo(() => ({ own: openByChat(cf, true), all: openByChat(cf, false) }), [cf]);
  const openMore = useMore(open.length);
  const archMore = useMore(arch === "open" ? archived.length : 0);
  const [renaming, setRenaming] = useState<OnHost<ChatView> | null>(null);
  // 完成未讀：開著的對話由對話頁記為看過 (左側收起時也記)
  const [seen] = useSeen();
  const row = (c: OnHost<ChatView>, level: number, listed: ChatGroup<OnHost<ChatView>>["threads"], folded: boolean, toggle?: ReactNode) => (
    <ItemScope key={c.id} of={c}>
      <Row c={c} level={level} toggle={toggle} current={current} unread={isUnread(c, seen, current)} threadWaits={(folded || agent !== "") && waits.has(c.id)} flowWaits={flowWaits.has(c.id)} confirms={level > 0 ? confirms.own.get(c.id) : hiddenConfirms(c.id, listed, confirms)} onPick={onPick} onRename={setRenaming} onChanged={list.reload} />
    </ItemScope>
  );
  return (
    <div className="navc" aria-label="對話">
      <div className="navc-h">
        <span className="navc-t">對話</span>
        <span className="sp" />
        <Filters agents={agents} agent={agent} />
      </div>
      <ul className="navc-rows">
        {list.data && open.length === 0 && <li className="navc-empty">{agent ? "沒有符合的對話" : "沒有對話"}</li>}
        {open.slice(0, openMore.count).map((c) =>
          isRun(c) ? (
            <ItemScope key={`run-${hostKey(c.host, c.id)}`} of={c}>
              <RunRow r={c} onPick={onPick} />
            </ItemScope>
          ) : (
            <Group key={c.chat.id} g={c} current={current} row={row} />
          ),
        )}
        {openMore.end}
      </ul>
      {archived.length > 0 && (
        <div className="navc-arch">
          <button type="button" className="navc-ah" aria-expanded={arch === "open"} onClick={() => setArch(arch === "open" ? "closed" : "open")}>
            <Icon name={arch === "open" ? "down" : "next"} size={12} />
            已封存 <span className="num">{archived.length}</span>
          </button>
          {arch === "open" && (
            <ul className="navc-rows">
              {archived.slice(0, archMore.count).map((g) => (
                <Group key={g.chat.id} g={g} current={current} row={row} />
              ))}
              {archMore.end}
            </ul>
          )}
        </div>
      )}
      <ItemScope of={renaming}>
        <RenameChatDialog chat={renaming} onClose={() => setRenaming(null)} onDone={list.reload} />
      </ItemScope>
    </div>
  );
}
