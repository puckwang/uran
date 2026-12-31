// 待辦 (docs/web/inbox.md) 中不是核准、留言、待追認的項目：誘餌檔、環境容器待重建、配額、設定類提醒 (含需要 uran start)、agent 等待回答的提問與權限詢問、
// MR 上待送出的 bot draft note。
// 略過的項目存在這個瀏覽器 (localStorage)，24 小時後再出現；誘餌檔 (紅) 與設定遷移不能略過。

import { hashOn } from "./router";
import { hostKey } from "./hostScope";
import type { DecoyLock, PendingItem, QuotaView, TermsView } from "../api/types";
import { liveQuota, quotaLabel } from "./dashboard";
import { loadPref, prefStore } from "./prefs";
import type { Kind } from "./inbox";
import { clean } from "./text";

export interface Alert {
  key: string;
  tone: "bad" | "warn";
  /** 時間 (有的才顯示) */
  at: Date | null;
  text: string;
  /** 直接切到處理的頁面 */
  go: { label: string; to: string } | null;
  /** 誘餌檔：解除鎖 */
  ack?: string;
  /** 外部的說明頁 (使用者點了才開) */
  link?: { label: string; href: string };
  /** 設定遷移：在待辦直接套用 (先確認) */
  migrate?: true;
  /** 哪一台主機 (這台電腦的沒有) */
  host?: string;
  /** 不能略過 (處理後才消失) */
  sticky?: true;
  /** 類別 (lib/inbox)；沒有的為通知 */
  kind?: Kind;
}

/** 計算待辦需要的資料；`decoys` 為總覽資料 (打開待辦時才讀)，沒有時以 `pending` 的誘餌檔數量顯示 */
export interface AlertSource {
  pending: PendingItem[] | null;
  outdated: number;
  quota: QuotaView | null;
  /** `undefined`：還沒讀；`null`：鎖檔讀不到 */
  decoys?: DecoyLock[] | null;
  /** 誘餌檔停止的環境內的 Agent */
  agents?: { name: string; environment: string }[];
  /** 條款風險 (`GET /api/terms`) */
  terms?: TermsView | null;
}

/** 條款風險的說明頁 */
export const TERMS_URL = "https://code.claude.com/docs/en/legal-and-compliance";

/** 配額用到這個百分比時列入待辦 */
export const QUOTA_WARN = 80;
export const DISMISS_MS = 24 * 60 * 60 * 1000;
/** 略過的項目最多記幾筆 (舊的先丟) */
const MAX_DISMISSED = 100;

/** 任務的 id：正整數才連到任務面板 */
const taskId = (v: unknown): number | null => (typeof v === "number" && Number.isSafeInteger(v) && v > 0 ? v : null);

const ENCRYPT_HERE = "在終端機執行 uran encrypt on";

const PENDING: Record<string, (n: number, task: number | null) => { text: string; label: string | null; to: string }> = {
  // WebUI 沒有重建 image 的操作：到版本頁看建議與指令
  image_stale: (n) => ({ text: `系統套件或 Chromium 已安裝 ${n} 天`, label: "查看", to: "#/settings/version" }),
  claude_code_update: () => ({ text: "Claude Code 有新版本", label: "查看", to: "#/settings/version" }),
  uran_update: () => ({ text: "uran 有新版本", label: "查看", to: "#/settings/version" }),
  uran_restart: () => ({ text: "uran 已更新：重啟後才會換成新版", label: "套用", to: "#/system" }),
  network_disallowed: (n) => ({ text: `網路白名單有 ${n} 個現在不允許的網域`, label: "查看", to: "#/settings/network" }),
  migration: () => ({ text: "設定遷移等你套用", label: null, to: "#/settings/general" }),
  start_needed: () => ({ text: "有設定還沒套用", label: "套用", to: "#/system" }),
  secret_missing: () => ({ text: "GitLab 或 GitHub 的憑證未設定", label: "設定", to: "#/settings/secrets" }),
  // 自備憑證只能在終端機以 uran web cert 更換
  web_cert_expiring: (n) => ({ text: `WebUI 的自備憑證 ${n} 天內到期：在終端機以 uran web cert 更換`, label: null, to: "#/settings/general" }),
  web_cert_expired: () => ({ text: "WebUI 的自備憑證已過期：在終端機以 uran web cert 更換", label: null, to: "#/settings/general" }),
  not_encrypted: () => ({ text: `Secret 還沒加密：${ENCRYPT_HERE}`, label: null, to: "#/settings/secrets" }),
  proposals: (n) => ({ text: `${n} 個設定變更要在終端機確認`, label: "查看", to: "#/settings/general" }),
  // core 只回報數量，不知道是哪一個 Environment：清單上會標出來
  claude_review: (n) => ({ text: `${n} 個環境的 Claude 設定改好了，等你檢視`, label: "檢視", to: "#/environments" }),
  learn_review: () => ({ text: "套件學習已結束，待勾選加入", label: "勾選", to: "#/settings/packages" }),
  // 全部對話把等你回答的排在最前 (core 只回報數量，不知道是哪一段)
  chat_permit: (n) => ({ text: `${n} 個權限詢問等待回答`, label: "回答", to: "#/chats" }),
  notices: (n) => ({ text: `${n} 則通知要注意 (push 含秘密、Agent 改了自己的設定等)`, label: "查看", to: "#/approvals?show=notice" }),
  agent_notices: (n) => ({ text: `${n} 則 Agent 的通知`, label: "查看", to: "#/approvals?show=notice" }),
  // 連到最早的提問所屬的任務 (面板可回答)；沒有任務 id 時到任務清單
  questions: (n, task) => ({ text: `Agent 有 ${n} 個提問等待回答`, label: "回答", to: task !== null ? `#/tasks?id=${task}` : "#/tasks" }),
  // bot 在 MR 上的 draft note 等待送出 (任務取消或失敗也保留)：連到最早的 draft 所屬的任務 (面板可檢視、送出或刪除)
  drafts: (n, task) => ({ text: `MR 上有 ${n} 則 bot 的 draft note 待送出`, label: "查看", to: task !== null ? `#/tasks?id=${task}` : "#/tasks" }),
};

/** 要注意的通知 (秘密已推送、批次分派暫停等)：core 列最近 24 小時的；看過待辦頁的通知後略過 (lib 的 alertKey) */
const NOTICES = "notices";
/** Agent 以 `notify_user` 發的通知：同上 */
const AGENT_NOTICES = "agent_notices";

/** 通知以外的類別 */
const KIND: Record<string, Kind> = { questions: "ask", chat_permit: "review", drafts: "review", claude_review: "review", learn_review: "review", proposals: "review", migration: "review" };

const DECOY_TO = "#/audit/host?q=decoy";

/** 待辦項目 → 文字與連結 (不認得的種類以清洗後的原文顯示) */
export function pendingText(t: PendingItem): { text: string; to: string } {
  if (t.kind === "decoy") return { text: `${t.count} 個環境因誘餌檔被碰到而停止`, to: DECOY_TO };
  const p = PENDING[t.kind]?.(t.count, taskId(t.task_id));
  return p ? { text: p.text, to: p.to } : { text: clean(t.kind), to: "#/" };
}

/** 待辦的全部項目 (含已略過的)：嚴重的在前 */
export function allAlerts(s: AlertSource, now: number = Date.now()): Alert[] {
  const out: Alert[] = [];
  const decoy = s.pending?.find((p) => p.kind === "decoy" && p.count > 0);
  if (s.decoys === undefined) {
    if (decoy) out.push({ key: "decoy", tone: "bad", at: decoy.at_ms ? new Date(decoy.at_ms) : null, text: pendingText(decoy).text, go: { label: "查看", to: DECOY_TO } });
  } else if (s.decoys === null) {
    out.push({ key: "decoy:unreadable", tone: "bad", at: null, text: "誘餌檔的鎖檔讀不到：所有環境不會啟動", go: { label: "查看", to: DECOY_TO } });
  } else {
    for (const d of s.decoys) {
      const at = Date.parse(d.at);
      const stopped = (s.agents ?? []).filter((a) => a.environment === d.environment).map((a) => a.name);
      out.push({
        key: `decoy:${d.environment}:${d.at}`,
        tone: "bad",
        at: Number.isFinite(at) ? new Date(at) : null,
        text: `${d.environment} 讀取誘餌 (${d.path}，${d.events.join("、")})，已停止${stopped.length > 0 ? ` ${stopped.join("、")}` : "整個環境"}`,
        go: { label: "查看", to: DECOY_TO },
        ack: d.environment,
      });
    }
  }
  // 條款風險：停止處理 GitLab 任務 (A、D)；紅色，不能略過，條件解除後消失
  const t = s.terms;
  if (t && (t.level === "blocked" || t.level === "key_missing") && t.message) {
    const a = t.level === "blocked";
    out.push({
      key: `terms:${t.level}`,
      tone: "bad",
      at: null,
      text: t.message,
      go: a ? { label: "前往設定", to: "#/settings/queue" } : { label: "查看", to: "#/system" },
      ...(a ? { link: { label: "條款說明", href: TERMS_URL } } : {}),
    });
  }
  if (s.outdated > 0) out.push({ key: `outdated:${s.outdated}`, tone: "warn", at: null, text: `${s.outdated} 個環境容器的設定已變更，重建後才生效`, go: { label: "套用", to: "#/system" } });
  for (const [label, w] of [
    ["5 小時", s.quota?.five_hour],
    ["每週", s.quota?.seven_day],
  ] as const) {
    // 重置時間已過的用量是舊的 (未知)：不列
    if (w && liveQuota(w, Math.floor(now / 1000)) && w.used >= QUOTA_WARN) {
      // 重置時間取到小時 (回報的秒數略有浮動時，略過不會失效)
      out.push({ key: `quota:${label}:${Math.floor(w.resets_at / 3600)}`, tone: "warn", at: s.quota?.updated ? new Date(s.quota.updated * 1000) : null, text: `訂閱配額${label}已用 ${w.used}%，${quotaLabel(w, Math.floor(now / 1000))}`, go: null });
    }
  }
  for (const p of s.pending ?? []) {
    if (p.kind === "decoy" || p.count <= 0) continue;
    const x = PENDING[p.kind]?.(p.count, taskId(p.task_id));
    const key = alertKey(p);
    const at = p.at_ms ? new Date(p.at_ms) : null;
    // 設定遷移：放寬的設定等待追認，在待辦直接套用；不能略過
    if (p.kind === "migration") {
      out.push({ key, tone: "warn", at, text: x!.text, go: null, migrate: true, sticky: true, kind: KIND.migration });
      continue;
    }
    // 權限詢問 10 分鐘就逾時被拒絕：不能略過
    const sticky = p.kind === "chat_permit" ? ({ sticky: true } as const) : {};
    out.push({ key, tone: "warn", at, text: x?.text ?? clean(p.kind), go: x?.label ? { label: x.label, to: x.to } : null, ...sticky, ...(Object.hasOwn(KIND, p.kind) ? { kind: KIND[p.kind] } : {}) });
  }
  return out;
}

/** 其他主機的待辦：連到那一台。設定只能在那一台改，這裡只能看 */
export const onHostAlerts = (host: string, list: readonly Alert[]): Alert[] =>
  list.map(({ migrate, sticky, ...a }) => ({
    ...a,
    host,
    key: hostKey(host, a.key),
    // 遠端的主機由 manager 加密，以後才能自動解鎖
    text: a.text.replace(ENCRYPT_HERE, `在 manager 的終端機執行 uran encrypt on --host ${host}`),
    go: migrate ? { label: "查看", to: hashOn(host, "#/settings/general") } : a.go && { label: IN_SETTINGS.test(a.go.to) ? "查看" : a.go.label, to: hashOn(host, a.go.to) },
    // 設定遷移在這裡不能套用：可以略過
    ...(sticky && !migrate ? { sticky } : {}),
  }));
const IN_SETTINGS = /^#\/(settings|system|environments)\b/;

/**
 * 略過用的 key：種類、數量、最早一項的時間與任務 (新的一項出現時 key 不同，不會被舊的略過蓋掉)。
 * image 過舊：數量是天數 (每天變)，只用種類
 */
export function alertKey(p: PendingItem): string {
  if (p.kind === "image_stale") return p.kind;
  // 舊的通知逐則過期 (數量變少) 不算新的一項
  if (p.kind === NOTICES || p.kind === AGENT_NOTICES) return `${p.kind}:${p.at_ms ?? ""}`;
  const id = [p.task_id, p.at_ms].filter((v) => v !== undefined && v !== null).join(":");
  return id === "" ? `${p.kind}:${p.count}` : `${p.kind}:${p.count}:${id}`;
}

// ---------------------------------------------------------------- 略過

/** 可略過：誘餌檔與條款風險 (紅)、設定遷移不能略過 */
export const canSkip = (a: Pick<Alert, "tone" | "sticky">): boolean => a.tone !== "bad" && !a.sticky;

export type Dismissed = Record<string, number>;

const KEY = "uran.alerts.dismissed";
/** 舊版存在總覽版面裡 (`uran.dashboard` 的 `dismissed`)：第一次讀取時沿用 */
const OLD_KEY = "uran.dashboard";

/** 存的 JSON → 略過的項目；格式不對、過期、未來的時間丟掉 */
export function parseDismissed(raw: string | null, now: number = Date.now()): Dismissed {
  if (raw === null || raw.length > 20_000) return {};
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return {};
  }
  if (typeof v !== "object" || v === null || Array.isArray(v)) return {};
  const entries = Object.entries(v as Record<string, unknown>)
    .filter((e): e is [string, number] => e[0].length <= 200 && typeof e[1] === "number" && Number.isFinite(e[1]) && now - e[1] < DISMISS_MS && e[1] <= now)
    .sort((a, b) => b[1] - a[1])
    .slice(0, MAX_DISMISSED);
  return Object.fromEntries(entries);
}

function oldDismissed(): string {
  try {
    const o = JSON.parse(loadPref(OLD_KEY) ?? "null") as { dismissed?: unknown } | null;
    return JSON.stringify(o?.dismissed ?? {});
  } catch {
    return "{}";
  }
}

const store = prefStore<string>(KEY, (raw) => JSON.stringify(parseDismissed(raw ?? oldDismissed())));

export function isDismissed(d: Dismissed, key: string, now: number = Date.now()): boolean {
  const at = d[key];
  return at !== undefined && now - at < DISMISS_MS;
}

/** 略過 (`at` 為時間) 或還原 (`at` 為 null) */
export function setDismissed(d: Dismissed, key: string, at: number | null): Dismissed {
  const { [key]: _, ...rest } = d;
  return at === null ? rest : { ...rest, [key]: at };
}

/** 列入「要注意的通知」的種類 (與 core 的 `ALERT_NOTICES` 相同) */
const ALERT_KINDS: ReadonlySet<string> = new Set(["tool_scan", "secret", "secret_pushed", "key_shape", "dispatch", "dispatch_dropped", "schedule", "flow", "wake", "tuned", "flow_edit", "peers", "server"]);

/**
 * 這一種還沒讀的通知 (最近的 `count` 則) 都看過了：待辦的項目不再列。`notices` 新的在前；
 * `seen`：顯示出來或已關閉的，收合的不算
 */
export function noticesShown<T extends { created: string; kind: string }>(pending: readonly PendingItem[] | null, notices: readonly T[] | null, seen: (n: T) => boolean, kind: "notices" | "agent_notices" = NOTICES): string | null {
  const p = pending?.find((x) => x.kind === kind);
  if (!p?.at_ms || !notices) return null;
  const unread = notices.filter((n) => (kind === NOTICES ? ALERT_KINDS.has(n.kind) : n.kind === "agent")).slice(0, p.count);
  // 編號與時間的順序可能不同 (幾乎同時寫入)：比最晚的時間
  return Math.max(...unread.map((n) => Date.parse(n.created))) === p.at_ms && unread.every(seen) ? alertKey(p) : null;
}

export function useDismissed(): [Dismissed, (d: Dismissed) => void] {
  const [raw, set] = store.use();
  return [parseDismissed(raw), (d) => set(JSON.stringify(d))];
}
