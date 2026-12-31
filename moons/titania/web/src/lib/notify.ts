// 瀏覽器通知與分頁標題 `(N) uran`：待核准 (只寫筆數) 與 Agent 以 `notify_user` 發的 (可以不顯示內容)。兩種各自開關

import { apiOn, hostKey, tagged, useHosts, useRemotes, type HostName, type OnHost } from "./hosts";
import { useEffect, useRef, useState } from "react";

import type { NoticeView, Overview } from "../api/types";
import { href as localLink, type Route } from "./router";
import { loadPref, prefStore, savePref } from "./prefs";
import { noticeText, tunedSetting } from "./coreText";
import { clean } from "./text";
import { useApi } from "./useApi";

export const BASE_TITLE = "uran";

/** 分頁隱藏 (串流關閉) 且開著通知時，以背景請求讀待核准數的間隔 */
export const HIDDEN_POLL_MS = 60_000;

/** 分頁標題：待核准數、目前頁名 */
export function titleFor(pending: number, page = ""): string {
  const base = page === "" ? BASE_TITLE : `${page} · ${BASE_TITLE}`;
  return pending > 0 ? `(${pending > 99 ? "99+" : pending}) ${base}` : base;
}

/** 要不要發通知：筆數增加 (第一次讀到的不算) */
export function shouldNotify(before: number | null, now: number): boolean {
  return before !== null && now > before;
}

/** 通知的文字：只有筆數 */
export function notifyText(pending: number): string {
  return `${pending} 筆待核准`;
}

/** 別的分頁改了也立即生效：關掉後，已開著的分頁不會再發 */
const onOff = (key: string, initial: "on" | "off") => prefStore<"on" | "off">(key, (raw) => (raw === "on" || raw === "off" ? raw : initial), true);
/** 哪一種通知 */
export type NotifyKind = "approvals" | "agent";
const PREFS = { approvals: onOff("uran.notify", "off"), agent: onOff("uran.notify.agent", "off") };
/** Agent 的通知顯示內容 (關閉時只寫哪個 Agent) */
const textPref = onOff("uran.notify.agent.text", "on");

export function useNotifyPref(kind: NotifyKind) {
  return PREFS[kind].use();
}

export function useNotifyText() {
  return textPref.use();
}

/** 瀏覽器支援且已允許 */
export function canNotify(): boolean {
  return typeof Notification !== "undefined" && Notification.permission === "granted";
}

/** 開啟通知的結果：已開啟、瀏覽器沒有允許、允許了但不能由網頁發通知 (Android 的 Chrome) */
export type NotifyResult = "on" | "refused" | "unsupported";

/** 開啟通知：要求權限後先發一則「已開啟」；沒有允許或發不出來時維持關閉 */
export async function enableNotify(kind: NotifyKind): Promise<NotifyResult> {
  if (typeof Notification === "undefined") return "unsupported";
  const p = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
  const result = p !== "granted" ? "refused" : notify(kind === "agent" ? "已開啟 Agent 通知" : "已開啟核准通知") ? "on" : "unsupported";
  PREFS[kind].set(result === "on" ? "on" : "off");
  return result;
}

export function disableNotify(kind: NotifyKind): void {
  PREFS[kind].set("off");
}

/** 發通知，點了回到這個分頁並開啟 `to` (null 為不換頁)；瀏覽器不支援時為 null */
function notify(body: string, title = BASE_TITLE, tag = "uran-approvals", to: string | null = "#/approvals"): Notification | null {
  try {
    const n = new Notification(title, { body, tag });
    n.onclick = () => {
      window.focus();
      if (to !== null) window.location.hash = to;
      n.close();
    };
    return n;
  } catch {
    return null;
  }
}

/** 登入到期時要做的：頁面可能留著 (有未儲存的修改)，不會卸載 */
const signedOutResets = new Set<() => void>();

let signedOutNote: Notification | null = null;

/** 重新登入了：收掉「已登出」(留著的話，下次到期只會無聲取代) */
export function clearSignedOutNote(): void {
  signedOutNote?.close();
  signedOutNote = null;
}

/** 登入到期時，隱藏的分頁說一聲：之後收不到通知，不說你會以為沒有事 */
export function notifySignedOut(): void {
  for (const reset of signedOutResets) reset();
  if (document.visibilityState !== "hidden" || !canNotify()) return;
  if (PREFS.approvals.get() === "on" || PREFS.agent.get() === "on") signedOutNote = notify("已登出，重新登入前收不到通知", BASE_TITLE, "uran-signed-out", null);
}

/** 分頁隱藏時每 [`HIDDEN_POLL_MS`] 執行一次 `tick`；回到前景時停止並執行 `shown` */
function pollHidden(tick: () => void, shown: () => void): () => void {
  let timer: number | null = null;
  const stop = () => {
    if (timer !== null) window.clearInterval(timer);
    timer = null;
  };
  const onVis = () => {
    stop();
    if (document.visibilityState === "hidden") timer = window.setInterval(tick, HIDDEN_POLL_MS);
    else shown();
  };
  document.addEventListener("visibilitychange", onVis);
  onVis();
  return () => {
    document.removeEventListener("visibilitychange", onVis);
    stop();
  };
}

// ---------------------------------------------------------------- Agent 的通知

type AgentNotice = Pick<NoticeView, "id" | "created" | "agent" | "kind" | "text" | "chat" | "chat_title" | "untrusted">;

/** 編號與時間一起記：資料庫由備份還原後編號會重複 */
const noticeKey = (n: OnHost<Pick<NoticeView, "id" | "created">>) => `${hostKey(n.host, n.id)}@${n.created}`;

/** Agent 改完設定的通知 (「讓 Agent 修改」等你檢視、`tune_self`)：uran 寫的文字，跟著「核准通知」的開關 */
const SETTINGS_KINDS: ReadonlySet<string> = new Set(["claude_review", "tuned"]);

/** 這則通知由哪個開關決定要不要發；其他種類不發 (只列在待辦) */
export const noticeSwitch = (kind: string): NotifyKind | null => (kind === "agent" ? "agent" : SETTINGS_KINDS.has(kind) ? "approvals" : null);

/** `known` 之後新的、會發的通知，舊的在前；`known` 為 null (第一次讀到) 時沒有新的：舊的只列在待辦，不補發 */
export function freshNotices<T extends AgentNotice>(known: ReadonlySet<string> | null, list: readonly T[]): T[] {
  return known === null ? [] : list.filter((n) => noticeSwitch(n.kind) !== null && !known.has(noticeKey(n))).reverse();
}

/**
 * 通知的標題與內容。標題一律由 Agent 名稱開頭，看得出不是 uran 自己發的；
 * 關掉「顯示內容」或處理過不受信任的內容時，不含 Agent 寫的任何文字 (對話標題也是它寫的)
 */
export function agentNotifyText(n: OnHost<AgentNotice>, showText: boolean): { title: string; body: string } {
  const agent = `Agent ${clean(n.agent)}${n.host ? ` (${n.host})` : ""}`;
  if (!showText || n.untrusted) return { title: agent, body: "有一則通知，到 uran 看內容" };
  return { title: n.chat_title ? `${agent} · ${clean(n.chat_title)}` : agent, body: clean(n.text) };
}

/** 改完設定的通知的內容。`tuned` 不寫值：模型名稱只限字元與長度，Agent 可以拿來寫字；前後值在待辦頁看 */
export const settingsNotifyText = (n: OnHost<Pick<NoticeView, "kind" | "agent" | "text">>): string => (n.host ? `${n.host}：` : "") + clean(n.kind === "tuned" ? `Agent ${n.agent} 改了自己的${tunedSetting(n.text)}` : noticeText(n.text, n.kind));

/** 等你檢視的 Environment (`claude_review` 的通知)；其他為 null */
const reviewEnv = (n: Pick<NoticeView, "kind" | "text">): string | null => (n.kind === "claude_review" ? (/^the Claude settings of environment ([a-z0-9][a-z0-9-]*) are/.exec(n.text)?.[1] ?? null) : null);

/** 點了開啟的頁面：那段對話、大廳、要檢視的 Environment 或改了設定的 Agent；其他 (終端機的 session) 到待辦頁的通知 */
export function noticeTo(n: OnHost<Pick<NoticeView, "kind" | "text" | "agent" | "chat">>, href: (route: Route) => string = localLink): string {
  const env = reviewEnv(n);
  const host = n.host;
  if (env !== null) return href({ page: "environment", name: env, section: "claude", host });
  if (n.kind === "lobby") return href({ page: "lobby", host });
  if (n.kind === "tuned") return href({ page: "agent", name: n.agent, host });
  return n.chat ? href({ page: "chats", id: n.chat, host }) : "#/approvals?show=notice";
}

/** 正在看這則通知的頁面：不必再跳出 */
export function watching(route: Route, n: OnHost<Pick<NoticeView, "kind" | "text" | "chat">>): boolean {
  const env = reviewEnv(n);
  return env !== null ? route.page === "environment" && route.name === env && (route.host ?? null) === (n.host ?? null) : viewingChat(route, n.chat);
}

/** 網址上在側欄開啟的 Thread 被別的分頁換掉，看不到 */
let sideCovered = false;
export const coverSide = (covered: boolean): void => void (sideCovered = covered);

/** 正在看的對話 (在側欄開啟的 Thread 也算) */
export const viewingChat = (route: Route, chat: string | undefined): boolean => chat !== undefined && route.page === "chats" && (route.id === chat || (route.side === chat && !sideCovered));

/** 發之前等一下：讓正在看那段對話的分頁先記下。前景分頁共用串流，幾乎同時收到；背景分頁自己定時讀，可能比串流 (3 秒一次) 早 */
const watchWaitMs = () => (document.visibilityState === "hidden" ? 5_000 : 1_000);

const CLAIMED_KEY = "uran.notify.agent.shown";
const CLAIMED_MAX = 100;

/** 這個瀏覽器的分頁中第一個處理這則通知的為 true (其他分頁不再發) */
export function claimNotice(n: OnHost<Pick<NoticeView, "id" | "created">>): boolean {
  let seen: string[] = [];
  try {
    const v: unknown = JSON.parse(loadPref(CLAIMED_KEY) ?? "[]");
    if (Array.isArray(v)) seen = v.filter((x): x is string => typeof x === "string");
  } catch {
    // 格式不對：重新開始記
  }
  const key = noticeKey(n);
  if (seen.includes(key)) return false;
  savePref(CLAIMED_KEY, JSON.stringify([...seen, key].slice(-CLAIMED_MAX)));
  return true;
}

/** Agent 發的與改完設定的通知：前景由即時更新、隱藏時每分鐘讀一次；正在看那一頁時不發 */
export function useAgentNotices(route: Route) {
  const hosts = useHosts();
  const [agent] = useNotifyPref("agent");
  const [approvals] = useNotifyPref("approvals");
  const on = agent === "on" || approvals === "on";
  const list = useApi<NoticeView[]>(on ? "/api/notices" : null, { poll: true }).data;
  const remotes = useRemotes<NoticeView[]>(on ? "/api/notices" : null);
  const at = useRef(route);
  at.current = route;
  // 各台分開：後來才連上的，第一次讀到的也不補發
  const known = useRef(new Map<string, Set<string>>());
  const waiting = useRef(new Set<number>());
  const observe = useRef((data: readonly NoticeView[], host: HostName = null) => {
    const rows = tagged(host, data);
    const before = known.current.get(host ?? "") ?? null;
    const fresh = freshNotices(before, rows);
    known.current.set(host ?? "", new Set([...(before ?? []), ...rows.map(noticeKey)]));
    for (const n of fresh) {
      if (document.visibilityState === "visible" && document.hasFocus() && watching(at.current, n)) {
        // 正在看：先記下，其他分頁也不發
        claimNotice(n);
        continue;
      }
      const timer = window.setTimeout(() => {
        waiting.current.delete(timer);
        const by = noticeSwitch(n.kind);
        if (by === null || PREFS[by].get() !== "on" || !canNotify() || !claimNotice(n)) return;
        const { title, body } = by === "agent" ? agentNotifyText(n, textPref.get() === "on") : { title: BASE_TITLE, body: settingsNotifyText(n) };
        notify(body, title, `uran-agent-${hostKey(n.host, n.id)}`, noticeTo(n));
      }, watchWaitMs());
      waiting.current.add(timer);
    }
  });
  // 登出或到期：還沒發的不再發；重新登入後，期間的只列在清單
  useEffect(() => {
    const reset = () => {
      for (const t of waiting.current) window.clearTimeout(t);
      waiting.current.clear();
      known.current.clear();
    };
    signedOutResets.add(reset);
    return () => {
      signedOutResets.delete(reset);
      reset();
    };
  }, []);
  useEffect(() => {
    if (!on) known.current.clear();
    else if (list !== null) observe.current(list);
  }, [on, list]);
  useEffect(() => {
    for (const r of remotes) if (r.data !== null) observe.current(r.data, r.host);
  }, [remotes]);
  useEffect(() => {
    if (!on) return;
    const tick = () => {
      for (const host of [null, ...hosts.map((h) => h.name)])
        apiOn(host)<NoticeView[]>("/api/notices", { poll: true })
          .then((rows) => observe.current(rows, host))
          .catch(() => {});
    };
    return pollHidden(tick, () => {});
  }, [on, hosts]);
}

/**
 * 標題與通知 (筆數增加時才通知)。
 * 分頁隱藏時即時更新的串流關閉：開著通知時改以背景請求 (`X-Uran-Poll`，不延長 session) 每分鐘讀一次待核准數。
 */
/**
 * `pending`：這台電腦與各主機 (名稱) 的待核准數，還沒讀到的為 null；
 * `waiting`：等你回答的權限詢問數，只加進分頁標題的數字 (通知只看待核准)
 */
export function usePendingAlerts(pending: ReadonlyMap<string, number | null>, page = "", waiting = 0) {
  const [pref] = useNotifyPref("approvals");
  // 各台分開記：後來才連上的主機不算增加
  const last = useRef(new Map<string, number>());
  const shown = useRef<number | null>(null);
  // 分頁隱藏時背景讀到的待核准數 (回到前景後改用即時更新的)
  const [polled, setPolled] = useState<ReadonlyMap<string, number>>(new Map());
  const names = [...pending.keys()].join("\n");
  const now = [...pending].map(([k, n]) => polled.get(k) ?? n);
  const count = now.every((n) => n === null) ? null : sum(now);
  const observe = useRef((seen: ReadonlyMap<string, number | null>, on: boolean) => {
    let more = false;
    for (const [k, n] of seen) {
      if (n === null) continue;
      more ||= shouldNotify(last.current.get(k) ?? null, n);
      last.current.set(k, n);
    }
    if (on && more && canNotify()) notify(notifyText(sum([...last.current.values()])));
  });
  useEffect(() => {
    if (count !== null) shown.current = count;
    if (shown.current !== null) document.title = titleFor(shown.current + waiting, page);
  }, [count, page, waiting]);
  const key = JSON.stringify([...pending]);
  useEffect(() => {
    // 移除的主機不再算
    for (const k of last.current.keys()) if (!pending.has(k)) last.current.delete(k);
    observe.current(pending, pref === "on");
  }, [key, pref]);
  useEffect(() => {
    if (pref !== "on" || typeof document === "undefined") return;
    const tick = () => {
      for (const k of names.split("\n"))
        apiOn(k === "" ? null : k)<Overview>("/api/overview", { poll: true })
          .then((o) => {
            const n = o.status.approvals_pending;
            observe.current(new Map([[k, n]]), true);
            if (document.visibilityState === "hidden") setPolled((p) => new Map(p).set(k, n));
          })
          .catch(() => {});
    };
    return pollHidden(tick, () => setPolled(new Map()));
  }, [pref, names]);
  useEffect(() => () => void (document.title = BASE_TITLE), []);
}

const sum = (list: readonly (number | null)[]): number => list.reduce<number>((a, n) => a + (n ?? 0), 0);
