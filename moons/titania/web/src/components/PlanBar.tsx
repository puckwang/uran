// 對話頂端的計畫進度 (docs/web/chats.md#計畫)：完成數、進度條與進行中的項目；點開列出所有項目
import { useState } from "react";
import type { PlanView } from "../api/types";
import { Icon } from "./Icon";
import { Txt } from "./ui";
import { planProgress, stepLabel } from "../lib/plan";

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

export function PlanBar({ plan, id }: { plan: PlanView | null | undefined; id: string }) {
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
        <span className="plan-cur">{p.current !== null ? <Txt value={p.current} /> : p.done === p.total ? "全部完成" : ""}</span>
        <Icon name={open ? "up" : "down"} size={14} />
      </button>
      {open && (
        <ol id={list} className="plan-list">
          {plan.steps.map((s, i) => (
            <li key={i} className={`plan-s ${s.status === "completed" || s.status === "in_progress" ? s.status : "pending"}`}>
              <span className="plan-i" title={stepLabel(s.status)}>
                {s.status === "completed" ? <Icon name="check" size={12} /> : null}
              </span>
              <span className="sr-only">{stepLabel(s.status)}：</span>
              <Txt value={s.text} />
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
