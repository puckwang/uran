// 對話頁右分割的 Thread 面板 (docs/web/threads.md#對話頁)：主對話開啟時，列出主對話的所有 Thread (點選後在右分割開啟)，
// 依狀態分組：等你處理 (等你回答、失敗)、待審查、執行中、閒置、已封存 (收合)。預設收起，有 Thread 等你處理時自動展開；
// 你打開或收起後依你的選擇。收起時由標題列的按鈕打開

import { useState } from "react";
import type { ChatView } from "../api/types";
import { AgentAvatar, type AvatarRing } from "./AgentAvatar";
import { Icon } from "./Icon";
import { PlanMeter } from "./PlanBar";
import { Dot, Txt, When, type Tone } from "./ui";
import { chatLabel } from "../lib/labels";
import { href } from "../lib/router";
import { clean } from "../lib/text";

/** 分組的順序：要你處理的在前 */
export const THREAD_GROUPS: { key: string; states: readonly string[]; title: string; tone: Tone; folded?: boolean }[] = [
  { key: "you", states: ["waiting", "failed"], title: "等你處理", tone: "warn" },
  { key: "review", states: ["review"], title: "待審查", tone: "ok" },
  { key: "running", states: ["running"], title: "執行中", tone: "run" },
  { key: "idle", states: ["idle"], title: "閒置", tone: "off" },
  { key: "closed", states: ["closed"], title: "已封存", tone: "off", folded: true },
];

/** 有 Thread 等你處理 (等你回答、失敗)：面板收起時在按鈕上以點標示 */
export function needsYou(threads: readonly ChatView[]): boolean {
  return threads.some((t) => t.state === "waiting" || t.state === "failed");
}

/** 面板是否打開：你選過的依你的選擇；沒選過 (`auto`) 時有 Thread 等你處理才打開 */
export const boardVisible = (pref: string, threads: readonly ChatView[]): boolean => pref === "shown" || (pref === "auto" && needsYou(threads));

const REPORT: Record<string, string> = { review_ready: "待審查", blocked: "卡住", note: "回報" };

function ThreadCard({ c, on, now, main }: { c: ChatView; on: boolean; now: number; main: string | null }) {
  return (
    <li>
      <a href={main === null ? href({ page: "chats", id: c.id }) : href({ page: "chats", id: main, side: c.id })} className={on ? "co-card on" : "co-card"} aria-current={on ? "page" : undefined}>
        <span title={clean(c.agent)}>
          <AgentAvatar name={c.agent} size="sm" />
        </span>
        <span className="co-card-c">
          <span className="co-card-t">
            <span className="co-card-tt" title={clean(c.title)}>
              <Txt value={c.title} />
            </span>
            <span className="co-card-w">
              <When ts={c.updated_ms} now={now} />
            </span>
          </span>
          <PlanMeter plan={c.plan} />
          {(c.state === "waiting" || c.state === "failed") && (
            <span className="co-card-m">
              <Dot tone={chatLabel(c.state).tone}>{chatLabel(c.state).text}</Dot>
            </span>
          )}
          {c.report && (
            <span className="co-card-r">
              <b>{REPORT[c.report.status] ?? clean(c.report.status)}：</b>
              <Txt value={c.report.summary} />
            </span>
          )}
        </span>
      </a>
    </li>
  );
}

/** main：主對話的 id (卡片在主對話的右分割開啟 Thread)；null 時開成整頁 */
export function ThreadBoard({ threads, open, main = null, onHide }: { threads: ChatView[]; open: string | null; main?: string | null; onHide: () => void }) {
  const now = Date.now();
  const [showClosed, setShowClosed] = useState(false);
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
      {threads.length === 0 && <div className="empty">主對話還沒有開 Thread</div>}
      {THREAD_GROUPS.map((g) => {
        const rows = threads.filter((t) => g.states.includes(t.state)).sort((a, b) => b.updated_ms - a.updated_ms);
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
                  <ThreadCard key={c.id} c={c} on={c.id === open} now={now} main={main} />
                ))}
              </ul>
            )}
          </section>
        );
      })}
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
export function ChatAvatar({ agent, threads, ring }: { agent: string; threads: number; ring?: AvatarRing }) {
  if (threads < 2) return <AgentAvatar name={agent} ring={ring} />;
  return (
    <span className="co-av" title={`主對話：${threads} 段 Thread`}>
      <AgentAvatar name={agent} ring={ring} />
      <span className="co-av-b" aria-hidden="true">
        {threads > 99 ? "99+" : threads}
      </span>
    </span>
  );
}
