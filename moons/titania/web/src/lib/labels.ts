// 狀態值 → 顯示文字與色調；不認得的值以清洗後的原文顯示

import type { Tone } from "../components/ui";
import { clean } from "./text";

type Label = { text: string; tone: Tone };

const TASK: Record<string, Label> = {
  queued: { text: "佇列中", tone: "off" },
  claimed: { text: "處理中", tone: "run" },
  done: { text: "完成", tone: "ok" },
  failed: { text: "失敗", tone: "bad" },
  cancelled: { text: "已取消", tone: "off" },
};

const APPROVAL: Record<string, Label> = {
  pending: { text: "待核准", tone: "warn" },
  approved: { text: "已核准", tone: "ok" },
  denied: { text: "已拒絕", tone: "bad" },
  used: { text: "已使用", tone: "off" },
  expired: { text: "已過期", tone: "off" },
};

const AGENT: Record<string, Label> = {
  working: { text: "執行中", tone: "run" },
  waiting: { text: "等待核准", tone: "warn" },
  session: { text: "使用中", tone: "run" },
  idle: { text: "閒置", tone: "off" },
};

const SERVICE: Record<string, Label> = {
  running: { text: "執行中", tone: "ok" },
  stopped: { text: "已停止", tone: "bad" },
  missing: { text: "未建立", tone: "off" },
};

const lookup = (table: Record<string, Label>, v: string): Label =>
  Object.hasOwn(table, v) ? table[v]! : { text: clean(v), tone: "off" };

export const taskLabel = (s: string) => lookup(TASK, s);
export const approvalLabel = (s: string) => lookup(APPROVAL, s);
export const agentLabel = (s: string) => lookup(AGENT, s);
export const serviceLabel = (s: string) => lookup(SERVICE, s);

/** 可以取消的任務狀態 */
export const isOpenTask = (s: string) => s === "queued" || s === "claimed";
