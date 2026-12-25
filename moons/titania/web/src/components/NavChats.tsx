// 左側導覽下方的對話清單 (像 Claude 網頁版的「最近」)：最近有活動的在前，捲到底時再多顯示 STEP 段 (無限捲動)。
// 只分未封存與已封存 (預設收起) 兩群；狀態以 Agent 頭像的外框顏色表示 (文字在 title 與 aria-label)。
// 篩選 (Thread、Agent) 收在漏斗按鈕的選單。

import { useEffect, useMemo, useRef, useState } from "react";
import type { ChatList, ChatView, FlowRun } from "../api/types";
import { openByChat, useConfirmations } from "../lib/confirmations";
import { runNeedsYou, runState } from "../lib/flows";
import { chatLabel } from "../lib/labels";
import { planFraction, planText } from "../lib/plan";
import { archivedOpen, navAgentFilter, navThreadsShown } from "../lib/prefs";
import { href } from "../lib/router";
import { clean } from "../lib/text";
import { isUnread, useSeen } from "../lib/unread";
import { useApi } from "../lib/useApi";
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

/** 篩選後分成未封存與已封存：預設不含 Thread (有主對話的)；agent 不為空時只列它的。`waiting`：Thread 在等你的主對話 */
export function navChats<T extends { id?: string; parent?: string | null; state: string; agent?: string }>(rows: readonly T[], threads: boolean, agent = "", waiting: ReadonlySet<string> = new Set()): { open: T[]; archived: T[] } {
  const first = (c: T) => c.state === "waiting" || (c.id !== undefined && waiting.has(c.id));
  const shown = rows.filter((c) => (threads || (c.parent ?? null) === null) && (agent === "" || c.agent === agent));
  return { open: waitingFirst(shown.filter((c) => c.state !== "closed"), first), archived: shown.filter((c) => c.state === "closed") };
}

/** 清單上的執行與對話：流程的步驟不逐一列出，從對話開始的執行收在那段對話，其他的各一列，依最後活動排在對話之間 */
export function withRuns(open: readonly ChatView[], runs: readonly FlowRun[]): (ChatView | FlowRun)[] {
  const own = runs.filter((r) => !open.some((c) => c.id === r.chat));
  const first = own.filter(runNeedsYou);
  const rest = own.filter((r) => !runNeedsYou(r));
  const out: (ChatView | FlowRun)[] = [...first];
  for (const c of open) {
    while (rest.length > 0 && c.state !== "waiting" && rest[0]!.updated_ms > c.updated_ms) out.push(rest.shift()!);
    out.push(c);
  }
  return [...out, ...rest];
}

/** 流程的 id 是數字，對話的是 UUID */
const isRun = (x: ChatView | FlowRun): x is FlowRun => typeof x.id === "number";

/** 有流程在等你的對話 */
export const flowsWaiting = (runs: readonly FlowRun[]): ReadonlySet<string> => new Set(runs.filter((r) => (r.chat ?? null) !== null && runNeedsYou(r)).map((r) => r.chat!));

function RunRow({ r, onPick }: { r: FlowRun; onPick: () => void }) {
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
        {needs && <span className="navc-wait">等你</span>}
      </a>
    </li>
  );
}

/** 篩選的 Agent：已經沒有它的對話 (刪除、改名) 時當成全部 (同全部對話頁) */
export const navAgent = (agents: readonly string[], agent: string): string => (agents.includes(agent) ? agent : "");

function Row({ c, current, unread = false, threadWaits = false, flowWaits = false, confirms = 0, onPick, onRename, onChanged }: { c: ChatView; current: string | null; unread?: boolean; threadWaits?: boolean; flowWaits?: boolean; confirms?: number; onPick: () => void; onRename: (c: ChatView) => void; onChanged: () => void }) {
  const on = c.id === current;
  const l = chatLabel(c.state);
  const status = [unread ? `${l.text}，未讀` : l.text, threadWaits ? "有 Thread 等你回答" : "", flowWaits ? "流程等你" : "", confirms > 0 ? `${confirms} 筆待確認` : "", planText(c.plan)].filter(Boolean).join("，");
  return (
    <li className="navc-li">
      <a href={href({ page: "chats", id: c.id })} className={`navc-row${on ? " on" : ""}${unread ? " unread" : ""}`} aria-current={on ? "page" : undefined} aria-label={[clean(c.title), clean(c.agent), status].join("，")} title={`${clean(c.title)} (${status})`} onClick={onPick}>
        <AgentAvatar name={c.agent} size="sm" ring={chatRing(c.state)} progress={planFraction(c.plan)} />
        <span className="navc-row-t">
          {(c.parent ?? null) !== null && <Icon name="branch" size={12} />}
          <Txt value={c.title} />
        </span>
        {(c.state === "waiting" || threadWaits || flowWaits) && <span className="navc-wait">{c.state === "waiting" ? "等你" : threadWaits ? "Thread 等你" : "流程等你"}</span>}
        {confirms > 0 && <span className="navc-cf num">{confirms}</span>}
        {unread && <span className={c.state === "failed" ? "navc-dot bad" : "navc-dot done"} aria-hidden="true" />}
      </a>
      <ChatRowMenu c={c} onRename={() => onRename(c)} onChanged={onChanged} />
    </li>
  );
}

/** 篩選的選單：Thread 的顯示與 Agent */
function Filters({ agents, agent }: { agents: string[]; agent: string }) {
  const [threads, setThreads] = navThreadsShown.use();
  const [, setAgent] = navAgentFilter.use();
  const active = threads === "shown" || agent !== "";
  return (
    <Menu label="篩選對話" title="篩選" buttonClass={active ? "navc-f on" : "navc-f"} button={<Icon name="filter" size={14} />}>
      {({ close }) => (
        <>
          <button type="button" role="menuitemcheckbox" aria-checked={threads === "shown"} className="menu-item" onClick={() => setThreads(threads === "shown" ? "hidden" : "shown")}>
            <Icon name={threads === "shown" ? "check" : "branch"} />
            顯示 Thread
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

export function NavChats({ current, onPick }: { current: string | null; onPick: () => void }) {
  const list = useApi<ChatList>("/api/chats?status=all", { ...POLL, keep: true });
  const [threads] = navThreadsShown.use();
  const [picked] = navAgentFilter.use();
  const [arch, setArch] = archivedOpen.use();
  const all = (list.data?.chats ?? []).filter((c) => c.origin !== "flow");
  const runs = list.data?.runs ?? [];
  const flowWaits = flowsWaiting(runs);
  const agents = [...new Set(all.map((c) => c.agent))].sort();
  const agent = navAgent(agents, picked);
  // Thread 顯示時它自己排在前面；隱藏時標在主對話那列
  const waits = threads === "shown" ? new Set<string>() : threadsWaiting(all);
  const { open: chats, archived } = navChats(all, threads === "shown", agent, new Set([...waits, ...flowWaits]));
  const open = withRuns(chats, agent === "" ? runs : []);
  const cf = useConfirmations().list;
  const confirms = useMemo(() => openByChat(cf, threads === "shown"), [cf, threads]);
  const openMore = useMore(open.length);
  const archMore = useMore(arch === "open" ? archived.length : 0);
  const [renaming, setRenaming] = useState<ChatView | null>(null);
  // 完成未讀：開著的對話由對話頁記為看過 (左側收起時也記)
  const [seen] = useSeen();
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
            <RunRow key={`run-${c.id}`} r={c} onPick={onPick} />
          ) : (
            <Row key={c.id} c={c} current={current} unread={isUnread(c, seen, current)} threadWaits={waits.has(c.id)} flowWaits={flowWaits.has(c.id)} confirms={confirms.get(c.id)} onPick={onPick} onRename={setRenaming} onChanged={list.reload} />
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
              {archived.slice(0, archMore.count).map((c) => (
                <Row key={c.id} c={c} current={current} confirms={confirms.get(c.id)} onPick={onPick} onRename={setRenaming} onChanged={list.reload} />
              ))}
              {archMore.end}
            </ul>
          )}
        </div>
      )}
      <RenameChatDialog chat={renaming} onClose={() => setRenaming(null)} onDone={list.reload} />
    </div>
  );
}
