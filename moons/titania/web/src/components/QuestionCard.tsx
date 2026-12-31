// Agent 的選擇題 (AskUserQuestion)：一次一題，選項有代號與說明；答完後收合 (docs/web/chats.md)。

import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { answerText, MAX_OTHER_CHARS, nextOpen, SKIPPED, withOther, type Question } from "../lib/chat";
import { WAITS, WORKING } from "../lib/inbox";
import { useVolatile } from "../lib/unsaved";
import { useRowGuard } from "../lib/useRowGuard";
import { sendsOnEnter } from "./Composer";
import { Icon } from "./Icon";
import { Refd } from "./RefText";
import { Btn, PlainBtn } from "./ui";

/** 移焦點並把整張卡片 (含下方的按鈕) 捲進畫面；已經看得到時不動 */
const focusIn = (el: HTMLElement | null) => {
  el?.focus({ preventScroll: true });
  el?.closest(".ch-q-card")?.scrollIntoView({ block: "nearest" });
};

const letter = (i: number) => String.fromCharCode(65 + i);

function Title({ q, id }: { q: Question; id?: string }) {
  return (
    <>
      {q.header !== "" && <span className="ch-q-h">{q.header}</span>}
      <span id={id} className="ch-q-t">
        <Refd text={q.question} />
        {q.multiSelect && <span className="ch-q-multi">可複選</span>}
      </span>
    </>
  );
}

function OptionText({ o }: { o: Question["options"][number] }) {
  return (
    <span className="ch-opt-b">
      <span className="ch-opt-l">
        {o.label}
        {o.recommended && <span className="ch-opt-r">推薦</span>}
      </span>
      {o.description !== "" && <span className="ch-opt-d">{o.description}</span>}
    </span>
  );
}

/** 已經有下一句的題目：收成一行，展開看題目與選項 (選了什麼在下一則訊息) */
function Answered({ questions }: { questions: Question[] }) {
  return (
    <details className="ch-quiet ch-asked" role="group" aria-label="Agent 的問題">
      <summary>
        <Icon name="next" size={12} />
        <span className="ch-asked-t">{questions.length === 1 ? `問題：${questions[0]!.question}` : `${questions.length} 個問題：${questions[0]!.question}…`}</span>
      </summary>
      {questions.map((q, qi) => (
        <div key={qi} className="ch-q">
          <Title q={q} />
          <ul className="ch-opts">
            {q.options.map((o, i) => (
              <li key={o.label} className="ch-opt">
                <span className="ch-opt-k">{letter(i)}</span>
                <OptionText o={o} />
              </li>
            ))}
          </ul>
        </div>
      ))}
    </details>
  );
}

/** 選到一半的回答 (以題目區分)：Agent 又問了別的題時卡片會重新建立，已選的還在 */
export type KeptAnswers = Map<string, { pick: string[]; other: string | null; skip: boolean }>;

/**
 * `open`：還沒有下一句；`active`：可以回答；`waits`：Agent 停下來等 (還在做時也可以先回答)。
 * 只有一題單選時點了就送出；其他的逐題選，單選點了到下一題，都選好後按「送出回答」。每題可選「其他」自行輸入，或略過
 */
export function QuestionCard({ questions, open, active, waits, busy, kept, onAnswer }: { questions: Question[]; open: boolean; active: boolean; waits: boolean; busy: boolean; kept: KeptAnswers; onAnswer: (text: string) => void }) {
  const before = (q: Question) => (open ? kept.get(q.question) : undefined);
  const [picks, setPicks] = useState<string[][]>(() => questions.map((q) => before(q)?.pick.filter((p) => q.options.some((o) => o.label === p)) ?? []));
  // 每題「其他」的輸入；null 表示沒選「其他」
  const [others, setOthers] = useState<(string | null)[]>(() => questions.map((q) => before(q)?.other ?? null));
  const [skips, setSkips] = useState<boolean[]>(() => questions.map((q) => before(q)?.skip ?? false));
  // 停在還沒答完的那一題
  const [at, setAt] = useState(() => Math.max(0, questions.findIndex((q) => !before(q)?.skip && ((before(q)?.other ?? null) !== null || !before(q)?.pick.length))));
  const title = useId();
  const box = useRef<HTMLDivElement>(null);
  // 換題後按鈕暫停一下：連按兩下不會答到下一題
  const { paused } = useRowGuard([String(at)]);
  const moved = useRef(false);
  useLayoutEffect(() => {
    if (moved.current) focusIn(box.current);
    moved.current = false;
  }, [at]);
  useEffect(() => {
    if (open) questions.forEach((q, i) => kept.set(q.question, { pick: picks[i]!, other: others[i]!, skip: skips[i]! }));
  }, [picks, others, skips]);
  // 選到一半的回答不留草稿：重新載入前先問
  useVolatile(active && !busy && (picks.some((p) => p.length > 0) || skips.includes(true) || others.some((o) => o !== null && o !== "")));
  if (!open) return <Answered questions={questions} />;

  const q = questions[at]!;
  const many = questions.length > 1;
  const other = others[at]!;
  const put = <T,>(list: readonly T[], v: T) => list.map((x, i) => (i === at ? v : x));
  const answers = (p: string[][], o: (string | null)[], s: boolean[]) => questions.map((x, i) => (s[i] ? [SKIPPED] : withOther(p[i]!, x.multiSelect, o[i]!)));
  const final = answers(picks, others, skips);
  const next = nextOpen(final, at);
  const go = (i: number) => {
    moved.current = true;
    setAt(i);
  };
  /** 記下這一題的回答；`done` 時到下一個還沒答的，只有一題時直接送出 */
  const answer = (pick: string[], o: string | null, skip: boolean, done: boolean) => {
    const p = put(picks, pick);
    const os = put(others, o);
    const s = put(skips, skip);
    const list = answers(p, os, s);
    if (done && !many) {
      const t = answerText(questions, list);
      if (t !== null) onAnswer(t);
      return;
    }
    setPicks(p);
    setOthers(os);
    setSkips(s);
    const to = nextOpen(list, at);
    if (done && to !== null) go(to);
  };
  const forward = () => {
    if (final[at]!.length === 0) return;
    if (next !== null) return go(next);
    const t = answerText(questions, final);
    if (t !== null) onAnswer(t);
  };
  const locked = !active;
  const inert = busy || paused;

  return (
    <div className="ch-question" role="group" aria-label="Agent 的問題">
      <div className={["ch-q-card", many ? "stack" : "", questions.length > 2 ? "more" : ""].filter(Boolean).join(" ")}>
        <div ref={box} className="ch-q" role="group" aria-labelledby={title} tabIndex={-1}>
          <Title q={q} id={title} />
          {active && (waits ? <span className="tag warn ch-q-w">{WAITS}</span> : <span className="dim ch-q-w">{WORKING}</span>)}
          <div className="ch-opts">
            {q.options.map((o, i) => {
              const on = picks[at]!.includes(o.label);
              const pick = q.multiSelect ? (on ? picks[at]!.filter((x) => x !== o.label) : [...picks[at]!, o.label]) : [o.label];
              return (
                <PlainBtn key={`${at}-${o.label}`} className="ch-opt" aria-pressed={on} busy={inert} disabled={locked} onClick={() => answer(pick, q.multiSelect ? other : null, false, !q.multiSelect)}>
                  <span className="ch-opt-k" aria-hidden="true">
                    {on ? <Icon name="check" size={14} /> : letter(i)}
                  </span>
                  <OptionText o={o} />
                </PlainBtn>
              );
            })}
            <PlainBtn key={`${at}-other`} className="ch-opt" aria-pressed={other !== null} busy={inert} disabled={locked} onClick={() => answer(q.multiSelect || other !== null ? picks[at]! : [], other === null ? "" : null, false, false)}>
              <span className="ch-opt-k" aria-hidden="true">
                <Icon name={other !== null ? "check" : "edit"} size={14} />
              </span>
              <span className="ch-opt-b">
                <span className="ch-opt-l">其他</span>
              </span>
            </PlainBtn>
          </div>
          {other !== null && (
            <input
              key={at}
              className="ch-q-other"
              aria-label={`${q.question} 的其他回答`}
              placeholder="輸入其他回答"
              maxLength={MAX_OTHER_CHARS}
              ref={focusIn}
              disabled={locked}
              value={other}
              onChange={(e) => setOthers(put(others, e.target.value))}
              onKeyDown={(e) => {
                if (!sendsOnEnter(e)) return;
                e.preventDefault();
                if (!inert) forward();
              }}
            />
          )}
        </div>
        <div className="ch-q-foot">
          <PlainBtn className="ch-q-skip" aria-pressed={many ? skips[at] : undefined} busy={inert} disabled={locked} onClick={() => answer([], null, true, true)}>
            {skips[at] && <Icon name="check" size={14} />}
            略過
          </PlainBtn>
          {(q.multiSelect || other !== null || final[at]!.length > 0) && (
            <Btn primary busy={busy} paused={paused} disabled={locked || final[at]!.length === 0} onClick={forward}>
              {next === null ? "送出回答" : "下一題"}
            </Btn>
          )}
        </div>
      </div>
      {many && (
        <div className="ch-q-pager">
          <button type="button" className="icon-btn sm" aria-label="上一題" title="上一題" disabled={at === 0} onClick={() => go(at - 1)}>
            <Icon name="prev" size={14} />
          </button>
          <span aria-label={`第 ${at + 1} 題，共 ${questions.length} 題`} role="status">
            {at + 1}/{questions.length}
          </span>
          <button type="button" className="icon-btn sm" aria-label="看下一題" title="下一題" disabled={at === questions.length - 1} onClick={() => go(at + 1)}>
            <Icon name="next" size={14} />
          </button>
        </div>
      )}
    </div>
  );
}
