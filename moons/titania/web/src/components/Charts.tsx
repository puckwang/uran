// 用量的長條與圓餅：SVG 屬性設定長度 (CSP 不允許 style 屬性)；色調依用量 (≥ 80% 黃、≥ 90% 紅)

import { usageTone } from "../lib/usage";

/** 長條：percent 為 0..100；null 時只有底色 */
export function UsageBar({ percent, label }: { percent: number | null; label: string }) {
  const w = percent === null ? 0 : Math.min(100, Math.max(0, percent));
  return (
    <svg className={`ch-bar ch-${usageTone(percent)}`} viewBox="0 0 100 6" preserveAspectRatio="none" role="img" aria-label={label}>
      <rect className="ch-track" x={0} y={0} width={100} height={6} rx={1.5} />
      {w > 0 && <rect className="ch-fill" x={0} y={0} width={w} height={6} rx={1.5} />}
    </svg>
  );
}

/** 數值在左、長條在右的一列 (表格與卡片用) */
export function BarCell({ percent, text, label }: { percent: number | null; text: string; label: string }) {
  return (
    <span className="ch-cell">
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
    <figure className={`ch-pie ch-${usageTone(percent)}`}>
      <svg viewBox="0 0 40 40" role="img" aria-label={`${title} ${percent === null ? "—" : `${Math.round(v)}%`}`}>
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
