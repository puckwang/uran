// 流程畫布右側的面板：修改流程與步驟 (手機與鍵盤也在這裡連線)，以及執行中每一步的結果與動作。

import { chatRoute } from "../lib/router";
import { isFar } from "../lib/coordinate";
import { useHref, useReach } from "../lib/hosts";
import { useEffect, useId, useState } from "react";
import type { FlowDef, FlowEdge, FlowNode, FlowRunDetail, FlowStep, FlowVersion } from "../api/types";
import { shortTime } from "../lib/format";
import { checkBody, connect, END, human, lastStep, MAX_DO, MAX_LABEL, MAX_OUTCOMES, MAX_RUNS, MAX_SEATS, outcomeText, patchNode, removeNode, results, seatError, stepState } from "../lib/flows";
import { changeText } from "../lib/flowChange";
import { clean } from "../lib/text";
import { AgentName } from "./AgentAvatar";
import type { Picked } from "./FlowCanvas";
import { Icon } from "./Icon";
import { Select } from "./Select";
import { Btn, Dot, Field, InfoTip, SelectField, Txt } from "./ui";

const HELP = {
  runs: "同一個步驟做到這個次數後，再走到它時會停下來問你。避免一直退回、一直改。",
  text: "每次做這一步時送給 Agent。任務和其他步驟的結果會自動附上，不用再寫。最多 4 KiB。",
  outcomes: "Agent 做完要選其中一個，不同結果可以走不同的下一步。不需要分支時不用加。",
  need: "選第一個結果的人數達到這個數字，才算第一個結果；否則算第二個。",
  all: "連到這裡的步驟都做完才開始。沒有勾時，任何一個做完就開始。",
  fresh: "再做一次時不看上一次的內容，適合審查。沒有勾時接著同一段對話做。",
  edits: "做這一步的 Agent 可以改這次的流程，也可以改存起來的流程。\n加入新的 Agent、增加次數、讓別的步驟也能改、動到由你做的步驟，都會先問你。",
  you: "流程停在這裡，等你選「同意」或「退回」。這不會代替 push 等操作的核准。",
};

/** 選了才顯示：不問使用者就能做的事 */
const EDITS_ON = "其他步驟不用問你就能改，改了會通知你";

type Change = (d: FlowDef) => void;

// ---------------------------------------------------------------- 修改

/** 沒有選步驟時：整個流程的設定 */
export function FlowSettings({ def, onChange, name, onName, nameError }: { def: FlowDef; onChange: Change; name?: string; onName?: (s: string) => void; nameError?: string | null }) {
  return (
    <>
      {onName && (
        <Field label="名稱" htmlFor="fl-title" error={nameError}>
          <input id="fl-title" value={name} maxLength={MAX_LABEL * 2} aria-invalid={nameError ? true : undefined} onChange={(e) => onName(e.target.value)} autoComplete="off" />
        </Field>
      )}
      <SelectField label="第一步" value={def.start} options={def.nodes.map((n) => ({ value: n.id, label: clean(n.name) }))} onChange={(start) => onChange({ ...def, start })} />
      <Labeled label="每步最多幾次" help={HELP.runs}>
        <Select label="每步最多幾次" value={def.max_runs} options={range(1, MAX_RUNS)} onChange={(max_runs) => onChange({ ...def, max_runs })} />
      </Labeled>
    </>
  );
}

const range = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => ({ value: from + i, label: String(from + i) }));

function Labeled({ label, help, children }: { label: string; help: string; children: React.ReactNode }) {
  const id = useId();
  return (
    <div className="field">
      <div className="field-c">
        <span className="field-l">
          {label}
          <InfoTip id={id} text={help} label={`${label}的說明`} />
        </span>
        {children}
      </div>
    </div>
  );
}

function Check({ label, help, on, onChange }: { label: string; help: string; on: boolean; onChange: (v: boolean) => void }) {
  const id = useId();
  return (
    <div className="fl-check">
      <label>
        <input type="checkbox" checked={on} onChange={(e) => onChange(e.target.checked)} />
        {label}
      </label>
      <InfoTip id={id} text={help} label={`${label}的說明`} />
    </div>
  );
}

/** 離開欄位才套用：打到一半時和別的結果同名，連線會混在一起 */
function OutcomeInput({ value, n, onCommit }: { value: string; n: number; onCommit: (s: string) => void }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  return <input aria-label={`結果 ${n}`} value={text} maxLength={MAX_LABEL} onChange={(e) => setText(e.target.value)} onBlur={() => text.trim() !== value && onCommit(text.trim())} autoComplete="off" />;
}

export function NodeEditor({ def, node, agents, locked, onChange, onPick }: { def: FlowDef; node: FlowNode; agents: readonly string[]; /** 還沒做完的步驟：不能刪除或換成由你做 */ locked: boolean; onChange: Change; onPick: (p: Picked) => void }) {
  const set = (p: Partial<FlowNode>) => onChange(patchNode(def, node.id, p));
  const mine = human(node);
  // 已刪除的 Agent 也列出來，才看得到要換
  const names = [...new Set([...agents, ...node.agents])];
  const joins = def.edges.filter((e) => e.to === node.id).length > 1;
  const out = def.edges.filter((e) => e.from === node.id);
  const swap = (old: FlowEdge, next: FlowEdge | null) => onChange({ ...def, edges: def.edges.flatMap((e) => (e === old ? (next === null ? [] : [next]) : e.from === next?.from && e.to === next.to && e.when === next.when ? [] : [e])) });
  const nodeOptions = [...def.nodes.map((n) => ({ value: n.id, label: clean(n.name) })), { value: END, label: "結束" }];
  const whenOptions = [{ value: "", label: "做完" }, ...results(node).map((r) => ({ value: r, label: clean(outcomeText(node, r)) }))];
  const next = nodeOptions.find((o) => o.value !== node.id && !out.some((e) => e.to === o.value)) ?? nodeOptions.at(-1)!;
  return (
    <>
      <Field label="名稱" htmlFor="fl-name">
        <input id="fl-name" value={node.name} maxLength={MAX_LABEL} onChange={(e) => set({ name: e.target.value })} autoComplete="off" />
      </Field>
      <fieldset className="fl-who-f">
        <legend className="field-l">由誰做</legend>
        <label>
          <input type="checkbox" checked={mine} disabled={locked || (!mine && names.length === 0) || (mine && names.length === 0)} onChange={() => set({ agents: mine ? names.slice(0, 1) : [] })} />
          你
          <InfoTip id="fl-you" text={HELP.you} label="由你做的說明" />
        </label>
        {names.map((a) => {
          const on = node.agents.includes(a);
          return (
            <label key={a}>
              <input type="checkbox" checked={on} disabled={(locked && (mine || (on && node.agents.length === 1))) || (!on && node.agents.length >= MAX_SEATS)} onChange={() => set({ agents: on ? node.agents.filter((x) => x !== a) : [...node.agents, a] })} />
              <AgentName name={a} />
              {!agents.includes(a) && <span className="tag warn">{isFar(a) ? "讀不到" : "已刪除"}</span>}
            </label>
          );
        })}
      </fieldset>
      <Field label={mine ? "提醒自己看什麼" : "要做的事"} help={mine ? undefined : HELP.text} htmlFor={mine ? undefined : "fl-do"} error={node.text === "" ? null : checkBody(node.text, MAX_DO, true)}>
        <textarea id="fl-do" rows={6} value={node.text} onChange={(e) => set({ text: e.target.value, by: undefined })} />
      </Field>
      {node.by !== undefined && <p className="fl-by dim">由 {clean(node.by)} 寫</p>}
      {!mine && (
        <Labeled label="結果" help={HELP.outcomes}>
          <span className="fl-outs">
            {node.outcomes.map((o, i) => (
              <span key={i} className="fl-row">
                <OutcomeInput value={o} n={i + 1} onCommit={(s) => set({ outcomes: node.outcomes.map((x, j) => (j === i ? s : x)) })} />
                <Btn className="sm" aria-label={`刪除結果 ${clean(o)}`} onClick={() => set({ outcomes: node.outcomes.length <= 2 ? [] : node.outcomes.filter((_, j) => j !== i) })}>
                  <Icon name="x" size={12} />
                </Btn>
              </span>
            ))}
            {node.outcomes.length < (node.agents.length > 1 ? 2 : MAX_OUTCOMES) && (
              <Btn className="sm" onClick={() => set({ outcomes: node.outcomes.length === 0 ? ["通過", "退回"] : [...node.outcomes, `結果 ${node.outcomes.length + 1}`] })}>
                <Icon name="add" size={12} />
                {node.outcomes.length === 0 ? "加上通過、退回" : "新增結果"}
              </Btn>
            )}
          </span>
        </Labeled>
      )}
      {node.need !== null && (
        <Labeled label={`幾人選「${clean(node.outcomes[0] ?? "")}」才算`} help={HELP.need}>
          <Select label="幾人同意" value={node.need} options={range(1, node.agents.length)} onChange={(need) => set({ need })} />
        </Labeled>
      )}
      <div className="field">
        <span className="field-l">下一步</span>
        <span className="fl-outs">
          {out.map((e, i) => (
            <span key={i} className="fl-row">
              {whenOptions.length > 1 && <Select label={`第 ${i + 1} 條的結果`} value={e.when ?? ""} options={whenOptions} onChange={(w) => swap(e, { ...e, when: w === "" ? null : w })} />}
              <Select label={`第 ${i + 1} 條的下一步`} value={e.to} options={nodeOptions} onChange={(to) => swap(e, { ...e, to })} />
              <Btn className="sm" aria-label={`刪除第 ${i + 1} 條`} onClick={() => swap(e, null)}>
                <Icon name="x" size={12} />
              </Btn>
            </span>
          ))}
          <Btn className="sm" onClick={() => onChange(connect(def, node.id, next.value))}>
            <Icon name="add" size={12} />
            新增下一步
          </Btn>
        </span>
      </div>
      {joins && <Check label="等全部做完" help={HELP.all} on={node.all} onChange={(all) => set({ all })} />}
      {!mine && <Check label="每次重開對話" help={HELP.fresh} on={node.fresh} onChange={(fresh) => set({ fresh })} />}
      {!mine && <Check label="可以改這個流程" help={HELP.edits} on={node.edits ?? false} onChange={(edits) => set({ edits: edits || undefined })} />}
      {node.edits && <p className="fl-warn">{EDITS_ON}</p>}
      <Btn
        className="danger"
        disabled={locked || def.nodes.length === 1}
        onClick={() => {
          onPick(null);
          onChange(removeNode(def, node.id));
        }}
      >
        刪除步驟
      </Btn>
    </>
  );
}

/** 存過的版本；只有一版時不顯示 */
export function Versions({ list, busy, dirty, onRestore }: { list: readonly FlowVersion[]; busy: boolean; dirty: boolean; onRestore: (v: FlowVersion) => void }) {
  const now = Date.now();
  if (list.length < 2) return null;
  return (
    <section className="fl-vers">
      <h3 className="field-l">版本</h3>
      {list.map((v, i) => (
        <section key={v.rev} className="fl-ver" aria-label={i === 0 ? "目前的版本" : `${shortTime(v.saved_ms, now)} 的版本`}>
          <span className="fl-row">
            {v.agent === undefined ? <span>你</span> : <AgentName name={v.agent} />}
            <span className="dim">{shortTime(v.saved_ms, now)}</span>
            <span className="sp" />
            {i === 0 ? (
              <span className="tag">目前</span>
            ) : (
              <Btn className="sm" paused={busy} disabled={dirty} title={dirty ? "先儲存" : undefined} onClick={() => onRestore(v)}>
                還原
              </Btn>
            )}
          </span>
          <Changes all={v.changes} />
        </section>
      ))}
    </section>
  );
}

const CHANGES_SHOWN = 3;

function Changes({ all }: { all: readonly string[] }) {
  const line = (c: string, i: number) => <li key={i}>{clean(changeText(c))}</li>;
  const more = all.length > CHANGES_SHOWN + 1 ? all.slice(CHANGES_SHOWN) : [];
  if (all.length === 0) return null;
  return (
    <>
      <ul>{all.slice(0, all.length - more.length).map(line)}</ul>
      {more.length > 0 && (
        <details>
          <summary>還有 {more.length} 項</summary>
          <ul>{more.map(line)}</ul>
        </details>
      )}
    </>
  );
}

export function EdgeEditor({ def, edge, onChange, onPick }: { def: FlowDef; edge: FlowEdge; onChange: Change; onPick: (p: Picked) => void }) {
  const node = def.nodes.find((n) => n.id === edge.from);
  const is = (e: FlowEdge) => e.from === edge.from && e.to === edge.to && e.when === edge.when;
  if (!node || !def.edges.some(is)) return null;
  const name = (id: string) => (id === END ? "結束" : clean(def.nodes.find((n) => n.id === id)?.name ?? id));
  const to = (when: string | null) => {
    const next = { ...edge, when };
    onChange({ ...def, edges: [...def.edges.filter((e) => !is(e) && !(e.from === next.from && e.to === next.to && e.when === when)), next] });
    onPick({ edge: next });
  };
  return (
    <>
      <p className="fl-path">
        {name(edge.from)} → {name(edge.to)}
      </p>
      {results(node).length > 0 && <SelectField label="何時走" value={edge.when ?? ""} options={[{ value: "", label: "做完" }, ...results(node).map((r) => ({ value: r, label: clean(outcomeText(node, r)) }))]} onChange={(w) => to(w === "" ? null : w)} />}
      <Btn
        className="danger"
        onClick={() => {
          onPick(null);
          onChange({ ...def, edges: def.edges.filter((e) => !is(e)) });
        }}
      >
        刪除連線
      </Btn>
    </>
  );
}

// ---------------------------------------------------------------- 執行

export type RunAct = { action: "decide"; node: string; yes: boolean; note: string } | { action: "retry"; node: string } | { action: "jump"; node: string | null; to: string } | { action: "stop" } | { action: "resume" } | { action: "edit"; def: FlowDef; rev: string };

export function StepHistory({ run, node, busy, act }: { run: FlowRunDetail; node: string; busy: boolean; act: (a: RunAct) => void }) {
  const steps = run.steps.filter((s) => s.node === node).reverse();
  const def = run.def.nodes.find((n) => n.id === node);
  const last = lastStep(run, node);
  const stopped = run.run.status === "stopped";
  return (
    <>
      {last?.state === "wait" && !stopped && <Decide key={`${node}-${last.nth}`} hint={def?.text ?? ""} busy={busy} onDecide={(yes, note) => act({ action: "decide", node, yes, note })} />}
      {(last?.state === "failed" || last?.state === "limit") && !stopped && (
        <div className="fl-fix">
          <Btn primary paused={busy} onClick={() => act({ action: "retry", node })}>
            {last.state === "limit" ? "再給一次" : "再試一次"}
          </Btn>
          <Jump run={run} from={node} busy={busy} act={act} />
        </div>
      )}
      {steps.length === 0 && <p className="dim">還沒走到</p>}
      {steps.map((s, i) => (
        <StepCard key={steps.length - i} step={s} def={def} />
      ))}
    </>
  );
}

export function Decide({ hint, busy, onDecide, rows = 3 }: { rows?: number; hint: string; busy: boolean; onDecide: (yes: boolean, note: string) => void }) {
  const [note, setNote] = useState("");
  const error = checkBody(note, MAX_DO, true);
  return (
    <div className="fl-decide">
      {hint !== "" && <Txt className="fl-text" value={hint} />}
      <Field label="說明" help="可以不填。會交給下一步的 Agent。" error={error}>
        <textarea rows={rows} value={note} onChange={(e) => setNote(e.target.value)} />
      </Field>
      <span className="fl-row">
        <Btn primary paused={busy} disabled={error !== null} onClick={() => onDecide(true, note.normalize("NFC"))}>
          同意
        </Btn>
        <Btn paused={busy} disabled={error !== null} onClick={() => onDecide(false, note.normalize("NFC"))}>
          退回
        </Btn>
      </span>
    </div>
  );
}

/** 跳到別的步驟：不能跳到還在進行的 */
export function Jump({ run, from, busy, act }: { run: FlowRunDetail; from: string | null; busy: boolean; act: (a: RunAct) => void }) {
  const open = (id: string) => ["run", "wait", "limit", "failed"].includes(lastStep(run, id)?.state ?? "");
  const to = run.def.nodes.filter((n) => n.id !== from && !open(n.id));
  if (to.length === 0) return null;
  return <Select label="跳到別的步驟" value="" options={[{ value: "", label: busy ? "處理中" : "跳到…" }, ...to.map((n) => ({ value: n.id, label: clean(n.name) }))]} disabled={busy} onChange={(id) => id !== "" && act({ action: "jump", node: from, to: id })} />;
}

/** 步驟的對話；這個畫面看不到那台主機時為 null */
export function useSeatLink(open: (chat: { id: string; host?: string }) => string): (s: { chat: string | null; host?: string }) => string | null {
  const reach = useReach();
  return (s) => (s.chat === null || !reach(s.host) ? null : open({ id: s.chat, ...(s.host === undefined ? {} : { host: s.host }) }));
}

function StepCard({ step, def }: { step: FlowStep; def: FlowNode | undefined }) {
  const href = useHref();
  const link = useSeatLink((c) => href(chatRoute(c)));
  const state = stepState(step);
  const now = Date.now();
  return (
    <section className="fl-step">
      <h3>
        第 {step.nth} 次 <Dot tone={state.tone}>{step.outcome === null ? state.label : clean(outcomeText(def, step.outcome))}</Dot>
        {step.state !== "limit" && <span className="dim">{shortTime(step.started_ms, now)}</span>}
      </h3>
      {step.note !== "" && <Txt className="fl-text" value={step.note} />}
      {step.seats.map((s) => (
        <div key={s.agent} className="fl-seat">
          <span className="fl-row">
            <AgentName name={s.agent} />
            {step.seats.length > 1 && s.outcome !== null && <span className="tag">{clean(s.outcome)}</span>}
            {!s.done && s.chat_state === "waiting" && <Dot tone="warn">等你回答</Dot>}
            {step.seats.length > 1 && s.off && <Dot tone="warn">等主機連上</Dot>}
            {link(s) !== null && (
              <a href={link(s)!} aria-label={`開啟 ${clean(s.agent)} 第 ${step.nth} 次的對話`}>
                對話
              </a>
            )}
          </span>
          {s.error !== null && (
            <span className="fl-bad">
              <Txt value={seatError(s)!} />
            </span>
          )}
          {s.cut ? <span className="dim">較舊的結果請到對話看</span> : s.text !== "" && <Txt className="fl-text" value={s.text} />}
        </div>
      ))}
    </section>
  );
}
