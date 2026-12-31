// 對話中的流程進度卡 (docs/web/flows.md)：每一步一行，點了看那一步的對話；等你確認、失敗時直接在卡上處理。

import { isFar } from "../lib/coordinate";
import { useHostApi, useHref, HostTag } from "../lib/hosts";
import { splitFar } from "../lib/hostScope";
import { useEffect, useState } from "react";

import type { FlowNode, FlowRunDetail, FlowStep } from "../api/types";
import { errorText } from "../lib/coreText";
import { useFeatures } from "../lib/features";
import { cardNodes, human, lastResult, lastStep, outcomeText, runState, stepState, summary, waiting } from "../lib/flows";

import { clean } from "../lib/text";
import { useAction, useApi } from "../lib/useApi";
import { AgentAvatar, AgentName } from "./AgentAvatar";
import { Decide, Jump, type RunAct, useSeatLink } from "./FlowPanel";
import { Icon } from "./Icon";
import { BadText, Btn, Dot, Txt } from "./ui";
import { RefText } from "./RefText";

const OVER = ["done", "stopped"];

const ICON: Record<string, string> = { done: "completed", run: "in_progress", wait: "need", limit: "need", failed: "bad" };

/** `open`：步驟的對話開在哪裡 (右分割，或整頁) */
export function FlowCard({ id, name, open }: { id: number; name: string; open: (chat: { id: string; host?: string }) => string }) {
  const api = useHostApi();
  const href = useHref();
  // 結束的不訂閱：一段對話可以有很多張卡，伺服器能同時訂閱的數量有限
  const [going, setGoing] = useState(false);
  const { data, error, reload } = useApi<FlowRunDetail>(`/api/flows/run?id=${id}`, { poll: going });
  const status = data?.run.status;
  useEffect(() => setGoing(status !== undefined && !OVER.includes(status)), [status]);
  const act = useAction();
  // 流程關著：只剩停止，其他要重新開啟後才能做
  const on = useFeatures().on("flows");
  if (data === null) {
    return (
      <section className="fc" aria-label={`流程 ${clean(name)}`}>
        <div className="fc-h">
          <Icon name="flow" size={16} />
          <strong>{clean(name)}</strong>
          <span className="sp" />
          {error !== null && (
            <span className="dim">
              <Txt value={errorText(error) ?? error} />
            </span>
          )}
        </div>
        {error === null && <span className="skel skel-line" aria-hidden="true" />}
      </section>
    );
  }
  const send = (a: RunAct) => void act.run(() => api("/api/flows/act", { method: "POST", body: { id, do: a } })).then(reload);
  const state = runState(data.run.status);
  const you = on ? waiting(data) : [];
  const last = data.run.status === "done" ? lastResult(data) : null;
  return (
    <section className="fc" aria-label={`流程 ${clean(data.run.name)}`}>
      <div className="fc-h">
        <Icon name="flow" size={16} />
        {on ? (
          <a href={href({ page: "flows", open: { kind: "run", id } })}>
            <Txt value={data.run.name} />
          </a>
        ) : (
          <strong>{clean(data.run.name)}</strong>
        )}
        <span className="sp" />
        <Dot tone={state.tone}>{state.label}</Dot>
        {on && data.run.status === "stopped" && (
          <Btn className="sm" paused={act.busy} onClick={() => send({ action: "resume" })}>
            繼續
          </Btn>
        )}
        {!OVER.includes(data.run.status) && (
          <Btn className="sm" paused={act.busy} onClick={() => send({ action: "stop" })}>
            停止
          </Btn>
        )}
      </div>
      <RefText className="fc-task" value={data.run.text} />
      <ol className="fc-steps">
        {cardNodes(data).map((n) => (
          <Row key={n.id} node={n} step={lastStep(data, n.id)} open={open} />
        ))}
      </ol>
      {act.error && (
        <p className="fc-do">
          <BadText>
            <Txt value={errorText(act.error) ?? act.error} />
          </BadText>
        </p>
      )}
      {you.map((node) => {
        const s = lastStep(data, node)!;
        const def = data.def.nodes.find((n) => n.id === node);
        return (
          <div key={`${node}-${s.nth}`} className="fc-do" role="group" aria-label={clean(s.name)}>
            {you.length > 1 && <strong>{clean(s.name)}</strong>}
            {s.state === "wait" ? (
              <Decide rows={1} hint={def?.text ?? ""} busy={act.busy} onDecide={(yes, note) => send({ action: "decide", node, yes, note })} />
            ) : (
              <span className="fl-row">
                <Btn primary paused={act.busy} onClick={() => send({ action: "retry", node })}>
                  {s.state === "limit" ? "再給一次" : "再試一次"}
                </Btn>
                <Jump run={data} from={node} busy={act.busy} act={send} />
              </span>
            )}
          </div>
        );
      })}
      {on && data.run.status === "stuck" && (
        <div className="fc-do">
          <Jump run={data} from={null} busy={act.busy} act={send} />
        </div>
      )}
      {last !== null && <RefText className="fc-last" value={last} />}
    </section>
  );
}

function Row({ node, step, open }: { node: FlowNode; step: FlowStep | undefined; open: (chat: { id: string; host?: string }) => string }) {
  const seats = step && step.seats.length > 0 ? step.seats : node.agents.map((agent) => ({ agent, chat: null, chat_state: null, host: undefined }));
  const state = step ? stepState(step) : null;
  const asks = seats.filter((s) => s.chat_state === "waiting" && step?.state === "run");
  const label = step === undefined ? "還沒開始" : state!.label;
  const text = step === undefined ? "" : step.outcome !== null ? outcomeText(node, step.outcome) : "";
  const about = step ? summary(step) : "";
  const link = useSeatLink(open);
  const to = asks.length > 0 ? link(asks[0]!) : seats.length === 1 ? link(seats[0]!) : null;
  const inner = (
    <>
      <span className={`plan-s ${ICON[step?.state ?? ""] ?? ""}`}>
        <span className="plan-i" title={label} aria-hidden="true">
          {step?.state === "done" && <Icon name="check" size={10} />}
        </span>
        <span className="sr-only">{label}：</span>
      </span>
      {seats.length === 1 && <AgentAvatar name={seats[0]!.agent} size="sm" />}
      <strong className={step ? undefined : "dim"}>{clean(step?.name ?? node.name)}</strong>
      {seats.length === 1 && isFar(seats[0]!.agent) && <HostTag host={splitFar(seats[0]!.agent)[0]} always />}
      <span className="fc-sum">
        {text !== "" && <span>{clean(text)}</span>}
        {about !== "" && <Txt value={about} />}
      </span>
      {step?.state === "run" && state!.tone === "warn" && <Dot tone="warn">{state!.label}</Dot>}
      {step && step.nth > 1 && <span className="fc-n">第 {step.nth} 次</span>}
    </>
  );
  return (
    <li>
      {to !== null ? (
        <a className="fc-s" href={to}>
          {inner}
        </a>
      ) : (
        <span className="fc-s">{inner}</span>
      )}
      {!human(node) && seats.length > 1 && (
        <span className="fc-seats">
          {seats.map((s) => {
            const who = (
              <>
                <AgentName name={s.agent} />
              </>
            );
            const to = link(s);
            return to !== null ? (
              <a key={s.agent} href={to}>
                {who}
              </a>
            ) : (
              <span key={s.agent}>{who}</span>
            );
          })}
        </span>
      )}
    </li>
  );
}
