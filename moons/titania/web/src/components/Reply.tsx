// 回覆對話中的某一則 (docs/web/chats.md「回覆某一則」)：訊息上方的引用、訊息下方的「回覆」、輸入框上方正在回覆的那一則

import { createContext, useContext } from "react";
import type { ReplyTo } from "../lib/chat";
import { clean } from "../lib/text";
import { Icon } from "./Icon";

export interface Replies {
  /** 這段對話的 Agent */
  agent: string;
  /** 開始回覆；不能回覆時 (關閉、已封存、大廳) 為 null */
  start: ((to: ReplyTo) => void) | null;
  /** 捲到原本那則 */
  jump: ((seq: number) => void) | null;
}
export const RepliesOf = createContext<Replies>({ agent: "", start: null, jump: null });

const nameOf = (to: ReplyTo, agent: string) => (to.who === "you" ? "你" : to.who === "main" ? "主對話" : clean(agent));

function Quoted({ to, agent }: { to: ReplyTo; agent: string }) {
  return (
    <>
      <Icon name="quote" size={12} />
      <b>{nameOf(to, agent)}</b>
      <span className="ch-re-t">{to.text}</span>
    </>
  );
}

/** 引用：點了捲到原本那則 */
export function ReplyQuote({ to }: { to: ReplyTo }) {
  const { agent, jump } = useContext(RepliesOf);
  if (jump === null)
    return (
      <span className="ch-re">
        <Quoted to={to} agent={agent} />
      </span>
    );
  return (
    <button type="button" className="ch-re" aria-label={`回覆${nameOf(to, agent)}：${to.text}`} title="看原本的訊息" onClick={() => jump(to.seq)}>
      <Quoted to={to} agent={agent} />
    </button>
  );
}

export function ReplyButton({ to }: { to: ReplyTo | null }) {
  const { start } = useContext(RepliesOf);
  if (start === null || to === null) return null;
  return (
    <button type="button" className="icon-btn ch-reply-btn" aria-label="回覆" title="回覆" onClick={() => start(to)}>
      <Icon name="quote" size={14} />
    </button>
  );
}

/** 輸入框上方：正在回覆的那一則 */
export function Replying({ to, agent, onCancel }: { to: ReplyTo; agent: string; onCancel: () => void }) {
  return (
    <div className="cmp-reply" role="group" aria-label="正在回覆">
      <Quoted to={to} agent={agent} />
      <button type="button" className="icon-btn sm" aria-label="取消回覆" title="取消回覆" onClick={onCancel}>
        <Icon name="x" size={14} />
      </button>
    </div>
  );
}
