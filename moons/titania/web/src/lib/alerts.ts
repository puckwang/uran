// 待處理 (頂列的鈴鐺)：誘餌檔、Environment 容器待重建、配額、設定類提醒 (含需要 uran start)、agent 等待回答的提問。
// 略過的項目存在這個瀏覽器 (localStorage)，24 小時後再出現；誘餌檔 (紅) 不能略過。

import type { DecoyLock, PendingItem, QuotaView, TermsView } from "../api/types";
import { liveQuota, quotaLabel } from "./dashboard";
import { loadPref, prefStore } from "./prefs";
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
}

/** 計算待處理需要的資料；`decoys` 為總覽資料 (打開鈴鐺時才讀)，沒有時以 `pending` 的誘餌檔數量顯示 */
export interface AlertSource {
  pending: PendingItem[] | null;
  outdated: number;
  quota: QuotaView | null;
  /** `undefined`：還沒讀；`null`：鎖檔讀不到 */
  decoys?: DecoyLock[] | null;
  /** 誘餌檔停止的 Environment 內的 Agent */
  agents?: { name: string; environment: string }[];
  /** 條款風險 (`GET /api/terms`) */
  terms?: TermsView | null;
}

/** 條款風險的說明頁 */
export const TERMS_URL = "https://code.claude.com/docs/en/legal-and-compliance";

/** 配額用到這個百分比時列入待處理 */
export const QUOTA_WARN = 80;
export const DISMISS_MS = 24 * 60 * 60 * 1000;
/** 略過的項目最多記幾筆 (舊的先丟) */
const MAX_DISMISSED = 100;

/** 任務的 id：正整數才連到任務面板 */
const taskId = (v: unknown): number | null => (typeof v === "number" && Number.isSafeInteger(v) && v > 0 ? v : null);

const PENDING: Record<string, (n: number, task: number | null) => { text: string; label: string | null; to: string }> = {
  image_stale: (n) => ({ text: `Agent image 已建置 ${n} 天`, label: "重建", to: "#/settings/version" }),
  network_disallowed: (n) => ({ text: `網路白名單有 ${n} 個現在不允許的網域`, label: "查看", to: "#/settings/network" }),
  migration: () => ({ text: "設定遷移待確認", label: "確認", to: "#/settings/general" }),
  start_needed: () => ({ text: "設定已變更：需要在終端機執行 uran start 才會生效", label: null, to: "#/settings/general" }),
  secret_missing: () => ({ text: "GitLab bot token 未設定", label: "設定", to: "#/settings/secrets" }),
  proposals: (n) => ({ text: `${n} 個設定變更待確認`, label: "確認", to: "#/settings/general" }),
  learn_review: () => ({ text: "套件學習已結束，待勾選加入", label: "勾選", to: "#/settings/packages" }),
  // 連到最早的提問所屬的任務 (面板可回答)；沒有任務 id 時到任務清單
  questions: (n, task) => ({ text: `Agent 有 ${n} 個提問等待回答`, label: "回答", to: task !== null ? `#/tasks?id=${task}` : "#/tasks" }),
};

const DECOY_TO = "#/audit/host?q=decoy";

/** 待處理項目 → 文字與連結 (不認得的種類以清洗後的原文顯示) */
export function pendingText(t: PendingItem): { text: string; to: string } {
  if (t.kind === "decoy") return { text: `${t.count} 個 Environment 因誘餌檔被碰到而停止`, to: DECOY_TO };
  const p = PENDING[t.kind]?.(t.count, taskId(t.task_id));
  return p ? { text: p.text, to: p.to } : { text: clean(t.kind), to: "#/" };
}

/** 待處理的全部項目 (含已略過的)：嚴重的在前 */
export function allAlerts(s: AlertSource, now: number = Date.now()): Alert[] {
  const out: Alert[] = [];
  const decoy = s.pending?.find((p) => p.kind === "decoy" && p.count > 0);
  if (s.decoys === undefined) {
    if (decoy) out.push({ key: "decoy", tone: "bad", at: decoy.at_ms ? new Date(decoy.at_ms) : null, text: pendingText(decoy).text, go: { label: "查看", to: DECOY_TO } });
  } else if (s.decoys === null) {
    out.push({ key: "decoy:unreadable", tone: "bad", at: null, text: "誘餌檔的鎖檔讀不到：所有 Environment 不會啟動", go: { label: "查看", to: DECOY_TO } });
  } else {
    for (const d of s.decoys) {
      const at = Date.parse(d.at);
      const stopped = (s.agents ?? []).filter((a) => a.environment === d.environment).map((a) => a.name);
      out.push({
        key: `decoy:${d.environment}:${d.at}`,
        tone: "bad",
        at: Number.isFinite(at) ? new Date(at) : null,
        text: `${d.environment} 讀取誘餌 (${d.path}，${d.events.join("、")})，已停止${stopped.length > 0 ? ` ${stopped.join("、")}` : "整個 Environment"}`,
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
      go: a ? { label: "前往設定", to: "#/settings/gitlab" } : { label: "查看", to: "#/system" },
      ...(a ? { link: { label: "條款說明", href: TERMS_URL } } : {}),
    });
  }
  if (s.outdated > 0) out.push({ key: `outdated:${s.outdated}`, tone: "warn", at: null, text: `${s.outdated} 個 Environment 容器的設定已變更，重建後才生效`, go: { label: "套用", to: "#/system" } });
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
    // image 過舊：數量是天數 (每天變)，略過的 key 只用種類
    const key = p.kind === "image_stale" ? p.kind : `${p.kind}:${p.count}`;
    out.push({ key, tone: "warn", at: p.at_ms ? new Date(p.at_ms) : null, text: x?.text ?? clean(p.kind), go: x?.label ? { label: x.label, to: x.to } : null });
  }
  return out;
}

// ---------------------------------------------------------------- 略過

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

export function useDismissed(): [Dismissed, (d: Dismissed) => void] {
  const [raw, set] = store.use();
  return [parseDismissed(raw), (d) => set(JSON.stringify(d))];
}
