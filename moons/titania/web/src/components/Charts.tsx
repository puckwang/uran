// 用量的長條與圓餅：SVG 屬性設定長度 (CSP 不允許 style 屬性)；色調依用量 (≥ 80% 黃、≥ 90% 紅)。
// hover 或鍵盤 focus 時以 `data-tip` (CSS 的 attr()) 顯示數值；SVG 另有 <title> (輔助技術與原生提示)。

import { usageTone } from "../lib/usage";

/** 長條：percent 為 0..100；null 時只有底色 */
/** 百分比的文字 (提示用，一位小數) */
export function percentText(percent: number | null): string {
  return percent === null ? "—" : `${Math.round(Math.min(100, Math.max(0, percent)) * 10) / 10}%`;
}

export function UsageBar({ percent, label }: { percent: number | null; label: string }) {
  const w = percent === null ? 0 : Math.min(100, Math.max(0, percent));
  return (
    <svg className={`ch-bar ch-${usageTone(percent)}`} viewBox="0 0 100 6" preserveAspectRatio="none" role="img" aria-label={`${label} ${percentText(percent)}`}>
      <title>{`${label} ${percentText(percent)}`}</title>
      <rect className="ch-track" x={0} y={0} width={100} height={6} rx={1.5} />
      {w > 0 && <rect className="ch-fill" x={0} y={0} width={w} height={6} rx={1.5} />}
    </svg>
  );
}

/** 數值在左、長條在右的一列 (表格與卡片用)；compact：長條固定寬度，緊接在數值後面 */
export function BarCell({ percent, text, label, compact = false }: { percent: number | null; text: string; label: string; compact?: boolean }) {
  return (
    <span className={compact ? "ch-cell compact tip" : "ch-cell tip"} tabIndex={0} data-tip={`${label}：${text} (${percentText(percent)})`}>
      <span className="ch-cell-t">{text}</span>
      <UsageBar percent={percent} label={label} />
    </span>
  );
}

const R = 15.915; // 圓周 100

/** 圓餅 (環形)：中間為百分比，下方為標題與說明 */
export function UsagePie({ percent, title, sub }: { percent: number | null; title: string; sub?: string }) {
  const v = percent === null ? 0 : Math.min(100, Math.max(0, percent));
  return (
    <figure className={`ch-pie ch-${usageTone(percent)} tip`} tabIndex={0} data-tip={`${title}：${percentText(percent)}${sub ? ` (${sub})` : ""}`}>
      <svg viewBox="0 0 40 40" role="img" aria-label={`${title} ${percent === null ? "—" : `${Math.round(v)}%`}`}>
        <title>{`${title} ${percentText(percent)}${sub ? ` (${sub})` : ""}`}</title>
        <circle className="ch-track" cx={20} cy={20} r={R} />
        {v > 0 && <circle className="ch-arc" cx={20} cy={20} r={R} strokeDasharray={`${v} ${100 - v}`} strokeDashoffset={25} />}
        <text x={20} y={21} className="ch-pie-v">
          {percent === null ? "—" : `${Math.round(v)}%`}
        </text>
      </svg>
      <figcaption>
        <span className="ch-pie-t">{title}</span>
        {sub && <span className="ch-pie-s">{sub}</span>}
      </figcaption>
    </figure>
  );
}
