// 排程頁的資料 (docs/web/schedules.md)：頻率與 cron 的互換、表單檢查、說明文字。

import type { ScheduleView } from "../api/types";
import type { Tone } from "../components/ui";
import { clean } from "./text";
import { checkNoteBody, checkTaskTitle, nfc, RUST_BLANK, utf8Bytes, type Check } from "./validate";

export type Freq = "hourly" | "daily" | "weekdays" | "weekly" | "custom";

export const FREQS: { value: Freq; label: string }[] = [
  { value: "hourly", label: "每小時" },
  { value: "daily", label: "每天" },
  { value: "weekdays", label: "週一到週五" },
  { value: "weekly", label: "每週" },
  { value: "custom", label: "自訂 (cron)" },
];

export const WEEKDAYS = ["日", "一", "二", "三", "四", "五", "六"] as const;

/** 表單的時間：依頻率用到其中幾個 */
export interface Timing {
  freq: Freq;
  /** `HH:MM` (每天、平日、每週) */
  time: string;
  /** 每小時的第幾分 */
  minute: string;
  /** 0 為星期日 */
  weekday: string;
  cron: string;
}

export interface ScheduleForm extends Timing {
  agent: string;
  title: string;
  text: string;
  sameChat: boolean;
  catchUp: boolean;
}

export const EMPTY_SCHEDULE: ScheduleForm = { agent: "", title: "", text: "", freq: "daily", time: "09:00", minute: "0", weekday: "1", cron: "0 9 * * *", sameChat: false, catchUp: true };

/** 8 KiB (proto 的 schedules::MAX_TEXT) */
export const SCHEDULE_TEXT_MAX = 8192;
/** proto 的 schedules::MAX_CRON */
const CRON_MAX = 120;

const TIME_RE = /^([01][0-9]|2[0-3]):([0-5][0-9])$/;

/** 表單 → cron；欄位不完整時為 null */
export function toCron(t: Timing): string | null {
  if (t.freq === "custom") return t.cron.trim().replace(/ +/g, " ");
  if (t.freq === "hourly") return /^[1-5]?[0-9]$/.test(t.minute) ? `${Number(t.minute)} * * * *` : null;
  const m = TIME_RE.exec(t.time);
  if (!m) return null;
  const at = `${Number(m[2])} ${Number(m[1])} * *`;
  if (t.freq === "daily") return `${at} *`;
  if (t.freq === "weekdays") return `${at} 1-5`;
  return /^[0-6]$/.test(t.weekday) ? `${at} ${t.weekday}` : null;
}

const two = (s: string) => s.padStart(2, "0");

/** cron → 表單的頻率；認不得的為自訂 */
export function fromCron(cron: string): Timing {
  const t: Timing = { freq: "custom", time: "09:00", minute: "0", weekday: "1", cron };
  const h = /^([1-5]?[0-9]) \* \* \* \*$/.exec(cron);
  if (h) return { ...t, freq: "hourly", minute: h[1]! };
  const d = /^([1-5]?[0-9]) (1?[0-9]|2[0-3]) \* \* (\*|1-5|[0-7])$/.exec(cron);
  if (!d) return t;
  const time = `${two(d[2]!)}:${two(d[1]!)}`;
  if (d[3] === "*") return { ...t, freq: "daily", time };
  if (d[3] === "1-5") return { ...t, freq: "weekdays", time };
  return { ...t, freq: "weekly", time, weekday: String(Number(d[3]) % 7) };
}

/** 給人看的頻率：認不得的照原樣顯示 cron */
export function cronText(cron: string): string {
  const t = fromCron(cron);
  switch (t.freq) {
    case "hourly":
      return `每小時的 ${t.minute} 分`;
    case "daily":
      return `每天 ${t.time}`;
    case "weekdays":
      return `週一到週五 ${t.time}`;
    case "weekly":
      return `每週${WEEKDAYS[Number(t.weekday)]} ${t.time}`;
    case "custom":
      return clean(cron);
  }
}

function checkCron(t: Timing): Check {
  const c = toCron(t);
  if (c === null) return t.freq === "hourly" ? "0 到 59" : "需為 HH:MM";
  if (t.freq !== "custom") return null;
  // 內容 (範圍、永遠不會到的日期) 由 core 檢查
  return c.length <= CRON_MAX && /^[0-9*,/-]+( [0-9*,/-]+){4}$/.test(c) ? null : "5 個以空白分隔的欄位：分 時 日 月 星期，只能用數字、*、-、/、,";
}

export function checkSchedule(raw: ScheduleForm): Record<string, Check> {
  const f = { ...raw, title: nfc(raw.title), text: nfc(raw.text) };
  return {
    agent: f.agent === "" ? "選擇 Agent" : null,
    title: checkTaskTitle(f.title),
    text: RUST_BLANK.test(f.text) ? "不可空白" : utf8Bytes(f.text) > SCHEDULE_TEXT_MAX ? `不可超過 ${SCHEDULE_TEXT_MAX} bytes` : checkNoteBody(f.text),
    cron: checkCron(f),
  };
}

export function formOf(s: ScheduleView): ScheduleForm {
  return { agent: s.agent, title: s.title, text: s.text, sameChat: s.same_chat, catchUp: s.catch_up, ...fromCron(s.cron ?? "") };
}

/** POST /api/schedules/save 的 body */
export function scheduleBody(f: ScheduleForm, id: number | null) {
  return { ...(id === null ? {} : { id }), agent: f.agent, title: nfc(f.title), text: nfc(f.text), cron: toCron(f) ?? "", same_chat: f.sameChat, catch_up: f.catchUp };
}

export function stateOf(s: ScheduleView): { tone: Tone; label: string } {
  if (s.state === "proposed") return { tone: "warn", label: "等你啟用" };
  if (s.state === "paused") return { tone: "off", label: "已暫停" };
  return { tone: "ok", label: "啟用中" };
}

/** 上一次的結果；執行中以對話目前的狀態為準 (等你回答) */
export function lastOf(s: ScheduleView): { tone: Tone; label: string } | null {
  switch (s.last_result) {
    case "started":
      return s.last_chat_state === "waiting" ? { tone: "warn", label: "等你回答" } : { tone: "run", label: "執行中" };
    case "done":
      return { tone: "ok", label: "完成" };
    case "failed":
      return { tone: "bad", label: "失敗" };
    case "missed":
      return { tone: "off", label: "錯過" };
    case "skipped":
      return { tone: "off", label: "略過" };
    default:
      return null;
  }
}

/** 上一次的對話：沒有執行，或開始不了 (core 不給 `last_chat`) 時為 null，不連到更早的對話 */
export const lastChat = (s: ScheduleView): string | null => (s.last_result === "missed" || s.last_result === "skipped" ? null : s.last_chat);

/** 等你啟用的在前，其他依下一次的時間 (沒有的在後) */
export function sortSchedules<T extends ScheduleView>(list: readonly T[]): T[] {
  const rank = (s: ScheduleView) => (s.state === "proposed" ? -1 : (s.next_ms ?? Number.MAX_SAFE_INTEGER));
  return list.filter((s) => s.kind !== "wake").sort((a, b) => rank(a) - rank(b) || a.id - b.id);
}

const PIPELINES: Record<string, string> = { failed: "或 pipeline 失敗", success: "或 pipeline 成功", all: "或 pipeline 結束" };

/** 盯 MR 的對象；其他種類為 null */
export function watchText(s: ScheduleView): string | null {
  if (s.kind !== "watch") return null;
  const on = clean(s.on ?? "");
  const ended = Object.hasOwn(PIPELINES, s.pipelines ?? "") ? PIPELINES[s.pipelines!] : "";
  return on.startsWith("reviewer ") ? `等 ${on.slice(9)} 審查的 MR 有變動時` : `${on} 有變動${ended}時`;
}

/** 對話等待中的稍後喚醒 (先到期的在前) */
export function wakesOf(list: readonly ScheduleView[], chat: string): ScheduleView[] {
  return list.filter((s) => s.kind === "wake" && s.chat === chat).sort((a, b) => (a.next_ms ?? 0) - (b.next_ms ?? 0) || a.id - b.id);
}
