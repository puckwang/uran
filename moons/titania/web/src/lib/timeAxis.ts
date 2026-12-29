// 時間圖表的刻度與選取 (純函式，方便測試)

import { formatHm } from "./format";

export interface Tick {
  ms: number;
  label: string;
}

const S = 1000;
const M = 60 * S;
const H = 60 * M;
const D = 24 * H;
const STEPS = [S, 5 * S, 15 * S, 30 * S, M, 2 * M, 5 * M, 10 * M, 15 * M, 30 * M, H, 2 * H, 3 * H, 6 * H, 12 * H, D, 2 * D, 5 * D, 7 * D, 14 * D, 30 * D];
/** 相鄰刻度的距離至少這麼寬：放得下時間，其中一個可以帶日期；寫到秒的較長 */
const TICK_PX = 56;
const SECOND_PX = 72;

const pad = (n: number) => String(n).padStart(2, "0");
const md = (d: Date) => `${pad(d.getMonth() + 1)}/${pad(d.getDate())}`;
const hms = (d: Date) => `${formatHm(d)}:${pad(d.getSeconds())}`;
const dayOf = (d: Date) => `${d.getFullYear()}/${md(d)}`;

/** 刻度文字的位置：置中，超出 `[min, max]` 時改為對齊邊緣。10px 的字：數字與符號約 6px 寬 */
export function tickBox(x: number, label: string, min: number, max: number): { anchor: "start" | "middle" | "end"; x: number; left: number; right: number } {
  const w = label.length * 6;
  if (x - w / 2 < min) return { anchor: "start", x: Math.max(min, x), left: Math.max(min, x), right: Math.max(min, x) + w };
  if (x + w / 2 > max) return { anchor: "end", x: Math.min(max, x), left: Math.min(max, x) - w, right: Math.min(max, x) };
  return { anchor: "middle", x, left: x - w / 2, right: x + w / 2 };
}

/** 文字之間至少的空隙 */
const TICK_GAP = 4;

/** 文字會蓋到前一個的，只留刻度線 (label 為空)；換日的日期優先，改為前一個不寫 */
function spaced(ticks: Tick[], from: number, to: number, px: number): Tick[] {
  const box = (t: Tick) => tickBox(to > from ? ((t.ms - from) / (to - from)) * px : 0, t.label, 0, px);
  let prev: Tick | null = null;
  for (const t of ticks) {
    if (prev !== null && box(t).left < box(prev).right + TICK_GAP) {
      if (/^\d\d\/\d\d$/.test(t.label)) prev.label = "";
      else {
        t.label = "";
        continue;
      }
    }
    prev = t;
  }
  return ticks;
}

/** `[from, to]` 的刻度，落在整點、整日等好讀的本地時間，寬 `px` 時放得下。
 *  0 點寫日期；第一個刻度不是今天、或換日時加上日期；範圍太短而放不下好讀的刻度時只標起點 */
export function timeTicks(from: number, to: number, px: number, now: number = Date.now()): Tick[] {
  const fits = (s: number) => Math.max(1, Math.floor(px / (s < M ? SECOND_PX : TICK_PX)));
  const step = STEPS.find((s) => (to - from) / s <= fits(s)) ?? STEPS[STEPS.length - 1]!;
  const day0 = new Date(from);
  const at = (k: number): number =>
    step >= D
      ? new Date(day0.getFullYear(), day0.getMonth(), day0.getDate() + k * (step / D)).getTime()
      : // 每天由 0 點起算：日光節約的日子刻度仍在整點
        new Date(day0.getFullYear(), day0.getMonth(), day0.getDate(), 0, 0, (k * step) / S).getTime();
  const out: Tick[] = [];
  let day = dayOf(new Date(now));
  const add = (ms: number) => {
    const d = new Date(ms);
    const time = step < M ? hms(d) : formatHm(d);
    const date = dayOf(d) !== day;
    day = dayOf(d);
    out.push({ ms, label: step >= D || d.getHours() + d.getMinutes() + d.getSeconds() === 0 ? md(d) : date ? `${md(d)} ${time}` : time });
  };
  // 從 from 之前的一格開始找
  const first = step >= D ? 0 : Math.max(0, Math.floor((from - at(0)) / step) - 1);
  for (let k = first; k < first + fits(step) + 30; k++) {
    const ms = at(k);
    if (ms > to) break;
    if (ms >= from && ms > (out.at(-1)?.ms ?? -Infinity)) add(ms);
  }
  if (out.length === 0) add(from);
  return spaced(out, from, to, px);
}

/** 一段時間 (tooltip 的標題)：`12/29 13:00–13:30`；一律帶日期 */
export function spanText(from: number, to: number): string {
  const a = new Date(from);
  const b = new Date(to);
  if (to - from >= D) return `${md(a)} ${formatHm(a)} – ${md(b)} ${formatHm(b)}`;
  return `${md(a)} ${formatHm(a)}–${dayOf(a) === dayOf(b) ? "" : `${md(b)} `}${formatHm(b)}`;
}

/** 一個時刻 (tooltip 的標題)：`12/29 13:00:05` */
export function momentText(ms: number): string {
  const d = new Date(ms);
  return `${md(d)} ${hms(d)}`;
}

/** 離 `x` 最近的一個 (`xs` 由小到大)；沒有時為 null */
export function nearest(xs: readonly number[], x: number): number | null {
  if (xs.length === 0) return null;
  let lo = 0;
  let hi = xs.length - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (xs[mid]! <= x) lo = mid;
    else hi = mid;
  }
  return Math.abs(xs[hi]! - x) < Math.abs(x - xs[lo]!) ? hi : lo;
}
