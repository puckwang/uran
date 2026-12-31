// 計畫 (docs/web/chats.md#計畫)：對話頂端的完成數、進度條與進行中的項目 (點開列出所有項目)；勾選清單 (主對話的 Thread 卡片與 Thread 面板共用)
import { useState } from "react";
import type { PlanStep, PlanView } from "../api/types";
import { Icon } from "./Icon";
import { Txt } from "./ui";
import { planProgress, STEP_LABEL, stepLabel, stepState } from "../lib/plan";
import { RefText } from "./RefText";

export function PlanMeter({ plan, label = true }: { plan: PlanView | null | undefined; label?: boolean }) {
  const p = planProgress(plan);
  if (!p) return null;
  return (
    <span className="plan-m" title={`計畫 ${p.done}/${p.total}`}>
      <progress className="plan-bar" max={p.total} value={p.done} aria-label={`計畫完成 ${p.done}/${p.total}`} />
      {label && (
        <span className="plan-n num" aria-hidden="true">
          {p.done}/{p.total}
        </span>
      )}
    </span>
  );
}

export function PlanBar({ plan, id, live }: { plan: PlanView | null | undefined; id: string; live: boolean }) {
  const [open, setOpen] = useState(false);
  const p = planProgress(plan);
  if (!p || !plan) return null;
  const list = `plan-${id}`;
  return (
    <div className={open ? "plan open" : "plan"} role="region" aria-label="計畫">
      <button type="button" className="plan-h" aria-expanded={open} aria-controls={list} disabled={plan.steps.length === 0} onClick={() => setOpen(!open)}>
        <Icon name="checklist" size={14} />
        <span className="plan-t">計畫</span>
        <PlanMeter plan={plan} />
        <span className="plan-cur">{p.current !== null ? <>{!live && `${STEP_LABEL.unmarked}：`}<Txt value={p.current} /></> : p.done === p.total ? "全部完成" : ""}</span>
        <Icon name={open ? "up" : "down"} size={14} />
      </button>
      {open && <PlanSteps steps={plan.steps} id={list} live={live} />}
    </div>
  );
}

/**
 * 計畫的勾選清單：完成的打勾加刪除線、進行中的轉圈 (減少動態時不轉)、未開始的空心圈；
 * 回合結束後 (`live` 為 false) 仍是進行中的不轉，標「未標完成」；
 * 狀態以文字給螢幕閱讀器 (圖示只是裝飾)
 */
export function PlanSteps({ steps, id, className, live }: { steps: readonly PlanStep[]; id?: string; className?: string; live: boolean }) {
  return (
    <ol id={id} className={className ? `plan-list ${className}` : "plan-list"}>
      {steps.map((s, i) => {
        const st = stepState(s.status, live);
        return (
          <li key={i} className={`plan-s ${st}`}>
            <span className="plan-i" aria-hidden="true" title={stepLabel(st)}>
              {st === "completed" ? <Icon name="check" size={12} /> : null}
            </span>
            <span className="sr-only">{stepLabel(st)}：</span>
            <span className="plan-x">
              <RefText value={s.text} />
            </span>
            {st === "unmarked" && (
              <span className="plan-u" aria-hidden="true">
                {STEP_LABEL.unmarked}
              </span>
            )}
          </li>
        );
      })}
    </ol>
  );
}
