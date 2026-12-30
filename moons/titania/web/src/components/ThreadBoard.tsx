// 對話頁右分割的 Thread 面板 (docs/web/threads.md#對話頁)：主對話開啟時，列出主對話的所有 Thread (點選後在右分割開啟)，
// 只分處理中與已封存 (收合)，細部狀態以頭像外框顏色表示；卡片顯示計畫的完成數與進行中的那一項 (可展開全部)。預設收起，有 Thread 等你處理時自動展開；
// 你打開或收起後依你的選擇。收起時由標題列的按鈕打開

import { apiOn, hostKey, hostOf, HostTag, ItemScope, useHost, useHref, type OnHost, type Unread } from "../lib/hosts";
import { chatRoute } from "../lib/router";
import { useState } from "react";
import type { ChatView } from "../api/types";
import { AgentAvatar, type AvatarRing } from "./AgentAvatar";
import { Icon } from "./Icon";
import { NewWindowItem } from "./NewWindowItem";
import { chatRing } from "./NavChats";

import { archiveTaskFacts, canClose } from "../lib/chat";
import { useAction } from "../lib/useApi";
import { Menu } from "./Menu";
import { Confirm, Dot, MessageBar, PanelNote, Txt, When, type Tone } from "./ui";
import { chatLabel } from "../lib/labels";
import { cardOpen, moreText, panelStep, planFraction, planProgress, planText } from "../lib/plan";
import { PlanSteps } from "./PlanBar";

import { TICK_MS, useTick } from "../lib/stamp";
import { clean } from "../lib/text";

/** 分組：處理中 (未封存) 與已封存 (預設收合)；狀態看頭像外框 */
export const THREAD_GROUPS: { key: string; states: readonly string[]; title: string; tone: Tone; folded?: boolean }[] = [
  { key: "active", states: ["running", "waiting", "review", "idle", "failed"], title: "處理中", tone: "run" },
  { key: "closed", states: ["closed"], title: "已封存", tone: "off", folded: true },
];

/** 有 Thread 等你處理 (等你回答、失敗)：面板收起時在按鈕上以點標示 */
export function needsYou(threads: readonly ChatView[]): boolean {
  return threads.some((t) => t.state === "waiting" || t.state === "failed");
}

/** 面板是否打開：你選過的依你的選擇；沒選過 (`auto`) 時有 Thread 等你處理才打開 */
export const boardVisible = (pref: string, threads: readonly ChatView[]): boolean => pref === "shown" || (pref === "auto" && needsYou(threads));

/** 等你回答的排最前，其他依更新時間 (新的在前) */
export const byNeed = (a: ChatView, b: ChatView): number => Number(b.state === "waiting") - Number(a.state === "waiting") || b.updated_ms - a.updated_ms;

/** 頭像 title 的計畫進度 */
const planNote = (plan: ChatView["plan"]): string => (planText(plan) === "" ? "" : `，${planText(plan)}`);

const REPORT: Record<string, string> = { review_ready: "待審查", blocked: "卡住", note: "回報" };

/** 面板卡片的計畫：只顯示進行中的那一項與「還有 n 項 · 展開」；展開後列出所有項目 */
function CardPlan({ c }: { c: ChatView }) {
  const [open, setOpen] = useState(false);
  const p = panelStep(c.plan);
  if (!p || !c.plan) return null;
  const list = `co-plan-${c.id}`;
  return (
    <div className="co-plan">
      {open ? <PlanSteps steps={c.plan.steps} id={list} className="co-steps" /> : p.current && <PlanSteps steps={[p.current]} className="co-steps" />}
      {p.expandable && (
        <button type="button" className="co-plan-more" aria-expanded={open} aria-controls={open ? list : undefined} aria-label={open ? `收起計畫：${clean(c.title)}` : `${moreText(p)}計畫：${clean(c.title)}`} onClick={() => setOpen(!open)}>
          {open ? "收起" : moreText(p)}
        </button>
      )}
    </div>
  );
}

function ThreadCard({ c, on, now, main, busy = false, onArchive }: { c: OnHost<ChatView>; on: boolean; now: number; main: string | null; busy?: boolean; onArchive?: (c: OnHost<ChatView>) => void }) {
  const href = useHref();
  const p = planProgress(c.plan);
  return (
    <li className={on ? "co-li on" : "co-li"}>
      <a href={href(main === null ? chatRoute(c) : { page: "chats", id: main, side: hostKey(c.host, c.id) })} className={on ? "co-card on" : "co-card"} aria-current={on ? "page" : undefined}>
        <span title={`${clean(c.agent)}：${chatLabel(c.state).text}${planNote(c.plan)}`}>
          <ItemScope of={c}>
            <AgentAvatar name={c.agent} size="sm" ring={chatRing(c.state)} progress={planFraction(c.plan)} />
          </ItemScope>
        </span>
        <span className="co-card-c">
          <span className="co-card-t">
            <span className="co-card-tt" title={clean(c.title)}>
              <Txt value={c.title} />
            </span>
            <HostTag host={c.host} />
            {c.state === "waiting" && (
              <span className="tag warn" aria-hidden="true">
                等你
              </span>
            )}
            <span className="sr-only">，{chatLabel(c.state).text}{planNote(c.plan)}</span>
            {p && (
              <span className="co-card-n num" aria-hidden="true">
                {p.done}/{p.total}
              </span>
            )}
            <span className="co-card-w">
              <When ts={c.updated_ms} now={now} />
            </span>
          </span>
          {c.report && (
            <span className="co-card-r">
              <b>{REPORT[c.report.status] ?? clean(c.report.status)}：</b>
              <Txt value={c.report.summary} />
            </span>
          )}
        </span>
      </a>
      <CardPlan c={c} />
      {/* 「⋯」：在整頁或新視窗開啟、封存 (回合結束的才能封存) */}
      <Menu label={`Thread 操作：${clean(c.title)}`} title="Thread 操作" buttonClass="icon-btn co-more" disabled={busy} button={<Icon name="more" />}>
        {({ close }) => (
          <>
            <a role="menuitem" className="menu-item" href={href(chatRoute(c))} onClick={() => close()}>
              <Icon name="expand" />
              開成整頁
            </a>
            <NewWindowItem url={href(chatRoute(c))} close={close} />
            {onArchive && canClose(c.state) && (
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  close();
                  onArchive(c);
                }}
              >
                <Icon name="box" />
                封存
              </button>
            )}
          </>
        )}
      </Menu>
    </li>
  );
}

/** main：主對話的 id (卡片在主對話的右分割開啟 Thread)；null 時開成整頁 */
export function ThreadBoard({ threads, unread = [], open, main = null, onHide, onChanged }: { threads: readonly OnHost<ChatView>[]; unread?: readonly Unread[]; open: string | null; main?: string | null; onHide: () => void; onChanged?: () => void }) {
  const scope = useHost();
  // 資料沒有變化時相對時間也要前進
  useTick(TICK_MS);
  const now = Date.now();
  const [showClosed, setShowClosed] = useState(false);
  const [archiving, setArchiving] = useState<OnHost<ChatView> | null>(null);
  const act = useAction();
  const active = threads.filter((t) => t.state !== "closed").length;
  return (
    <aside className="co-board" aria-label="Thread">
      <div className="co-board-h">
        <h2>Thread</h2>
        <span className="co-count">{active} 段未封存</span>
        <span className="sp" />
        <button type="button" className="btn sm" onClick={onHide} title="收起 Thread 面板" aria-label="收起 Thread 面板">
          <Icon name="x" />
        </button>
      </div>
      <MessageBar error={act.error} notice={act.notice} onClose={act.error ? () => act.setError(null) : undefined} />
      {unread.map((u) => (
        <PanelNote key={u.host} busy={u.why === "loading"} tip={u.tip}>
          {u.why === "loading" ? `正在讀取 ${u.host} 的 Thread` : `${u.why === "down" ? "連不上" : "讀不到"} ${u.host}，${u.stale ? "它的 Thread 可能不是最新的" : "看不到它的 Thread"}`}
        </PanelNote>
      ))}
      {threads.length === 0 && unread.length === 0 && <div className="empty">主對話還沒有開 Thread</div>}
      {THREAD_GROUPS.map((g) => {
        const rows = threads.filter((t) => g.states.includes(t.state)).sort(byNeed);
        if (rows.length === 0) return null;
        const folded = g.folded === true && !showClosed;
        return (
          <section key={g.key} className="co-group">
            <button type="button" className="co-group-h" aria-expanded={!folded} onClick={g.folded ? () => setShowClosed(!showClosed) : undefined} disabled={!g.folded}>
              <Dot tone={g.tone}>{g.title}</Dot>
              <span className="co-n">{rows.length}</span>
              {g.folded && <Icon name={folded ? "down" : "up"} />}
            </button>
            {!folded && (
              <ul className="co-cards">
                {rows.map((c) => (
                  <ThreadCard key={c.id} c={c} on={c.id === open} now={now} main={main} busy={act.busy} onArchive={setArchiving} />
                ))}
              </ul>
            )}
          </section>
        );
      })}
      <Confirm
        message={archiving ? `封存 Thread「${clean(archiving.title)}」？` : null}
        title="封存 Thread"
        confirmLabel="封存"
        facts={[
          ["之後", "只能看；取消封存後可以再送出"],
          ...archiveTaskFacts(archiving),
          ["保留", "封存後 30 天刪除"],
        ]}
        onCancel={() => setArchiving(null)}
        onConfirm={() => {
          const t = archiving;
          setArchiving(null);
          if (t) void act.run(() => apiOn(hostOf(scope, t))("/api/chats/close", { method: "POST", body: { id: t.id } }), "已封存").then((ok) => ok && onChanged?.());
        }}
      />
    </aside>
  );
}

/** 收起的 Thread 面板：標題列的按鈕，有 Thread 等你處理時加一個點 */
export function ThreadBoardToggle({ threads, onShow }: { threads: readonly ChatView[]; onShow: () => void }) {
  const dot = needsYou(threads);
  return (
    <button type="button" className="btn sm co-toggle" onClick={onShow} title={dot ? "Thread 面板 (有 Thread 等你處理)" : "Thread 面板"} aria-label={dot ? "打開 Thread 面板，有 Thread 等你處理" : "打開 Thread 面板"}>
      <Icon name="org" />
      Thread
      {dot && <span className="co-dot" aria-hidden="true" />}
    </button>
  );
}

/** 對話清單的頭像：開過兩段以上 Thread 的主對話改為方形，右下角標示 Thread 數 */
export function ChatAvatar({ agent, threads, ring, progress = null }: { agent: string; threads: number; ring?: AvatarRing; progress?: number | null }) {
  if (threads < 2) return <AgentAvatar name={agent} ring={ring} progress={progress} />;
  return (
    <span className="co-av" title={`主對話：${threads} 段 Thread`}>
      {/* 方形頭像不畫圓形的進度環：只用外框顏色 */}
      <AgentAvatar name={agent} ring={ring} />
      <span className="co-av-b" aria-hidden="true">
        {threads > 99 ? "99+" : threads}
      </span>
    </span>
  );
}

/**
 * 主對話裡開出的 Thread 的卡片：頭像、標題 (link 開在右分割)、狀態、計畫的勾選清單。
 * 執行中的 Thread 預設展開計畫，其他收起只顯示「n/m」；你按過後依你的選擇
 */
/** Thread 卡片的說明：`任務 #N · Agent · model · effort` (沒有的省略) */
export function threadMeta(c: Pick<ChatView, "task_id" | "agent" | "model" | "effort">): string {
  return [c.task_id != null ? `任務 #${c.task_id}` : null, clean(c.agent), c.model ? clean(c.model) : null, c.effort ? clean(c.effort) : null].filter((x) => x !== null && x !== "").join(" · ");
}

export function ThreadPlanCard({ c, link }: { c: OnHost<ChatView>; link: string }) {
  const [pref, setPref] = useState<boolean | null>(null);
  const p = planProgress(c.plan);
  const steps = c.plan?.steps ?? [];
  const open = steps.length > 0 && (pref ?? cardOpen(c.state));
  const l = chatLabel(c.state);
  const list = `co-tc-${c.id}`;
  return (
    <div className="co-tc" role="group" aria-label={`Thread：${clean(c.title)}`}>
      <div className="co-tc-h">
        <a className="co-tc-a" href={link}>
          <ItemScope of={c}>
            <AgentAvatar name={c.agent} size="sm" ring={chatRing(c.state)} />
          </ItemScope>
          <span className="co-tc-t">
            <Txt value={c.title} />
          </span>
        </a>
        <HostTag host={c.host} />
        <span className="co-tc-m" title={threadMeta(c)}>
          {threadMeta(c)}
        </span>
        <span className="sp" />
        <Dot tone={l.tone}>{l.text}</Dot>
        {p &&
          (steps.length > 0 ? (
            <button type="button" className="co-tc-n" aria-expanded={open} aria-controls={list} aria-label={`計畫 ${p.done}/${p.total}，${open ? "收起" : "展開"}`} onClick={() => setPref(!open)}>
              <span className="num">
                {p.done}/{p.total}
              </span>
              <Icon name={open ? "up" : "down"} size={12} />
            </button>
          ) : (
            <span className="co-tc-n num" aria-label={`計畫 ${p.done}/${p.total}`}>
              {p.done}/{p.total}
            </span>
          ))}
      </div>
      {open && <PlanSteps steps={steps} id={list} className="co-steps" />}
    </div>
  );
}
