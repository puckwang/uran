// 總覽的各 widget 內容。`full` 為側邊欄的完整版 (不限列數)。
// 一般資料用淺灰藍，只有異常用紅、黃；說明放在標題的 ⓘ，不放內文。畫面只用 SVG 屬性與 class (CSP 不允許 style 屬性)。

import { useMemo, useState, type ReactNode } from "react";
import { api } from "../api/client";
import type {
  AgentMeta,
  SecurityEvent,
  GitlabEvent,
  ApprovalView,
  AuditPage,
  AuditRecord,
  AuditSummary,
  DashboardAgent,
  DashboardRange,
  DashboardView,
  EnvironmentView,
  LearnView,
  ForwardView,
  LogSource,
  LogEntry,
  LogView,
  MirrorView,
  NetworkEntry,
  Overview,
  PendingItem,
  QuotaView,
  RecordPage,
  SystemPoint,
  SystemView,
  UsageView,
} from "../api/types";
import { Icon, type IconName } from "../components/Icon";
import { POLL } from "../components/OverviewContext";
import { Btn, Confirm, Dot, Dropdown, Ii, LoadBar, SearchBox, Tip, Txt, type Tone } from "../components/ui";
import { actionLabel, firstLines } from "../lib/approvals";
import {
  compact,
  dismiss,
  failureRate,
  FAILURE_WARN,
  groupUsage,
  histogram,
  hostRows,
  isDismissed,
  quotaLabel,
  logLevel,
  mergeLogs,
  repoState,
  envService,
  shade,
  systemPercents,
  stack,
  systemHealth,
  toneAt,
  waitedMinutes,
  type HostRow,
  type Layout,
  type Options,
  type Part,
  type WidgetId,
  type AgentSort,
  type LogLevel,
} from "../lib/dashboard";
import { ago, secondsUntil } from "../lib/board";
import { go } from "../lib/router";
import { formatClock, formatMs, parseIso, shortTime } from "../lib/format";
import { loadPref, savePref } from "../lib/prefs";
import { agentLabel } from "../lib/labels";
import { clean } from "../lib/text";
import { cpuShare, formatBytes, formatCpu, formatDuration, percentOf } from "../lib/usage";
import { useApi, type useAction } from "../lib/useApi";
import { allowFor, IDN_WARNING } from "./Audit";
import type { BoardState } from "./BoardWidgets";

/** 側邊欄的對象：widget 的完整內容、Agent、Environment，或清單的一列 (欄位與值) */
export type BladeTarget =
  | { kind: "widget"; id: WidgetId }
  | { kind: "agent"; name: string }
  | { kind: "env"; name: string }
  | { kind: "row"; title: string; fields: readonly (readonly [string, string])[]; to?: string }
  | { kind: "status"; key: "waiting" | "running" | "approvals" | "done" | "failed" };

/** 各 widget 共用的資料 */
export interface Shared {
  range: DashboardRange;
  layout: Layout;
  setLayout: (l: Layout) => void;
  board: BoardState;
  dash: DashboardView | null;
  reloadDash: () => void;
  sys: SystemView | null;
  usage: UsageView | null;
  pending: PendingItem[] | null;
  reloadPending: () => void;
  quota: QuotaView | null;
  overview: Overview | null;
  action: ReturnType<typeof useAction>;
  /** 開側邊欄；`from` 為點擊的元素 (在側邊欄內時疊上去可返回；在 widget 內時記下來源 widget 的名稱) */
  open: (t: BladeTarget, from?: EventTarget | null) => void;
  /** 讀取失敗的資料 (說明，例如「待處理」)；沒有時為空 */
  errors: string[];
}

export const RANGE_LABEL: Record<DashboardRange, string> = { "1h": "1 小時", "24h": "24 小時", "7d": "7 天" };
/** 只讀一次 (手動重新整理) 的資料：要啟動報表容器 */
const HEAVY = { poll: false } as const;

const setOpt = (s: Shared, patch: Partial<Options>) => s.setLayout({ ...s.layout, opts: { ...s.layout.opts, ...patch } });

/** 開啟側邊欄的文字按鈕 (Agent、Environment 的名稱) */
function Open({ s, to, children }: { s: Shared; to: BladeTarget; children: ReactNode }) {
  return (
    <button type="button" className="linkish" onClick={(e) => s.open(to, e.currentTarget)}>
      {children}
    </button>
  );
}

/** 列內的按鈕、連結、輸入 (它們的點擊與 Enter 不開側邊欄) */
const fromControl = (t: EventTarget, row: EventTarget) => t instanceof Element && t !== row && t.closest("button, a, input, select, textarea, [role=button]") !== null;

/** 清單的一列：點擊或 Enter 在側邊欄看全部欄位 (列內的按鈕照常動作) */
export function rowProps(s: Shared, to: BladeTarget) {
  return {
    className: "ov-row",
    tabIndex: 0,
    onClick: (e: { target: EventTarget; currentTarget: EventTarget }) => {
      if (!fromControl(e.target, e.currentTarget)) s.open(to, e.currentTarget);
    },
    onKeyDown: (e: { key: string; target: EventTarget; currentTarget: EventTarget; preventDefault: () => void }) => {
      if (e.key === "Enter" && e.target === e.currentTarget) {
        e.preventDefault();
        s.open(to, e.currentTarget);
      }
    },
  };
}

/** 清單上方的篩選列：搜尋、下拉、筆數 (篩選後 / 全部) */
function ListBar({ q, setQ, label, count, total, error, children }: { q: string; setQ: (v: string) => void; label: string; count: number; total?: number; error?: string | null; children?: ReactNode }) {
  return (
    <div className="ov-lf">
      <SearchBox value={q} onChange={setQ} placeholder="搜尋" label={label} />
      {children}
      {error && <Tip tone="bad" text={error} />}
      <span className="dim num">{total !== undefined && total !== count ? `${count} / ${total} 筆` : `${count} 筆`}</span>
    </div>
  );
}

/** 清單沒有列時的一列：有資料但篩選後沒有為「沒有符合的項目」 */
function EmptyRow({ cols, total, none }: { cols: number; total: number; none: string }) {
  return (
    <tr>
      <td colSpan={cols} className="dim">
        {total > 0 ? "沒有符合的項目" : none}
      </td>
    </tr>
  );
}

const has = (q: string, ...fields: string[]) => q === "" || fields.some((f) => f.toLowerCase().includes(q.toLowerCase()));
const options = <V extends string>(all: string, values: readonly V[], label: (v: V) => string = (v) => v) => [{ value: "" as V | "", label: all }, ...values.map((v) => ({ value: v as V | "", label: label(v) }))];
const uniq = (xs: readonly string[]) => [...new Set(xs.filter((x) => x !== ""))].sort();

// ---------------------------------------------------------------- 待處理

interface Alert {
  key: string;
  tone: "bad" | "warn";
  /** 時間 (有的才顯示) */
  at: Date | null;
  text: string;
  /** 直接切到處理的頁面 */
  go: { label: string; to: string } | null;
  /** 在側邊欄開啟 (例如 Review 進度) */
  open?: { label: string; to: BladeTarget };
  /** 誘餌檔：解除鎖 */
  ack?: string;
}

const PENDING: Record<string, (n: number) => { text: string; label: string; to: string }> = {
  image_stale: (n) => ({ text: `Agent image 已建置 ${n} 天`, label: "重建", to: "#/settings/version" }),
  network_disallowed: (n) => ({ text: `網路白名單有 ${n} 個現在不允許的網域`, label: "查看", to: "#/settings/network" }),
  migration: () => ({ text: "設定遷移待確認", label: "確認", to: "#/settings/general" }),
  secret_missing: () => ({ text: "GitLab bot token 未設定", label: "設定", to: "#/settings/secrets" }),
  proposals: (n) => ({ text: `${n} 個設定變更待確認`, label: "確認", to: "#/settings/general" }),
  learn_review: () => ({ text: "套件學習已結束，待勾選加入", label: "勾選", to: "#/settings/packages" }),
};

/** 待處理項目 → 文字與連結 (不認得的種類以清洗後的原文顯示) */
export function pendingText(t: PendingItem): { text: string; to: string } {
  if (t.kind === "decoy") return { text: `${t.count} 個 Environment 因誘餌檔被碰到而停止`, to: "#/audit/host?q=decoy" };
  const p = PENDING[t.kind]?.(t.count);
  return p ? { text: p.text, to: p.to } : { text: clean(t.kind), to: "#/" };
}

/** 配額用到這個百分比時列入待處理 */
export const QUOTA_WARN = 80;

/** 待處理項目 (略過的不算)：誘餌檔、配額、設定類提醒 */
/** 待處理的全部項目 (含已略過的)；`alertsOf` 只回傳沒有略過的 */
export function allAlerts(s: Shared, now: number = Date.now()): Alert[] {
  const out: Alert[] = [];
  for (const d of s.dash?.decoys ?? []) {
    const at = Date.parse(d.at);
    const stopped = (s.dash?.agent_meta ?? []).filter((a) => a.environment === d.environment).map((a) => a.name);
    out.push({
      key: `decoy:${d.environment}:${d.at}`,
      tone: "bad",
      at: Number.isFinite(at) ? new Date(at) : null,
      text: `${d.environment} 讀取誘餌 (${d.path}，${d.events.join("、")})，已停止${stopped.length > 0 ? ` ${stopped.join("、")}` : "整個 Environment"}`,
      go: { label: "查看", to: "#/audit/host?q=decoy" },
      ack: d.environment,
    });
  }
  if (s.dash && s.dash.decoys === null) out.push({ key: "decoy:unreadable", tone: "bad", at: null, text: "誘餌檔的鎖檔讀不到：所有 Environment 不會啟動", go: { label: "查看", to: "#/audit/host?q=decoy" } });
  const outdated = s.sys?.outdated?.length ?? 0;
  if (outdated > 0) out.push({ key: `outdated:${outdated}`, tone: "warn", at: null, text: `${outdated} 個 Environment 容器的設定已變更，重建後才生效`, go: { label: "套用", to: "#/system" } });
  for (const [label, w] of [
    ["5 小時", s.quota?.five_hour],
    ["每週", s.quota?.seven_day],
  ] as const) {
    if (w && w.used >= QUOTA_WARN) {
      // 重置時間取到小時 (回報的秒數略有浮動時，略過不會失效)
      out.push({ key: `quota:${label}:${Math.floor(w.resets_at / 3600)}`, tone: "warn", at: s.quota?.updated ? new Date(s.quota.updated * 1000) : null, text: `訂閱配額${label}已用 ${w.used}%，${quotaLabel(w, Math.floor(now / 1000))}`, go: null });
    }
  }
  for (const p of s.pending ?? []) {
    if (p.kind === "decoy") continue;
    const x = PENDING[p.kind]?.(p.count);
    // image 過舊：數量是天數 (每天變)，略過的 key 只用種類
    const key = p.kind === "image_stale" ? p.kind : `${p.kind}:${p.count}`;
    out.push({ key, tone: "warn", at: p.at_ms ? new Date(p.at_ms) : null, text: x?.text ?? clean(p.kind), go: x ? { label: x.label, to: x.to } : null });
  }
  // review checklist 還有未標記的項目
  const open = (s.dash?.reviews ?? []).filter((r) => r.items > 0 && r.tagged < r.items).length;
  if (open > 0) out.push({ key: `review:${open}`, tone: "warn", at: null, text: `${open} 份 review checklist 還有未標記的項目`, go: null, open: { label: "查看", to: { kind: "widget", id: "review" } } });
  return out;
}

export function alertsOf(s: Shared, now: number = Date.now()): Alert[] {
  return allAlerts(s, now).filter((a) => !isDismissed(s.layout, a.key, now));
}

export function AlertsBody({ s, full = false }: { s: Shared; full?: boolean }) {
  const [acking, setAcking] = useState<string | null>(null);
  const now = Date.now();
  const all = allAlerts(s, now);
  const items = all.filter((a) => !isDismissed(s.layout, a.key, now));
  // 側邊欄：略過的也列出 (淡色，可還原)；全部都略過時 widget 內也列 (否則沒有入口還原)
  const dismissedAll = all.filter((a) => isDismissed(s.layout, a.key, now));
  const skipped = full || items.length === 0 ? dismissedAll : [];
  // 資料還沒到齊時不說「沒有」；讀不到時以 ! 說明
  const ready = s.dash !== null && s.sys !== null && s.pending !== null;
  if (s.errors.length > 0 && items.length === 0) return <Tip tone="bad" text={`讀不到：${s.errors.join("、")}`} />;
  if (!ready && items.length === 0) return <span className="skel skel-line" aria-hidden="true" />;
  if (items.length === 0 && skipped.length === 0) return <p className="dim">沒有待處理的事</p>;
  return (
    <>
      <ul className={full ? "ov-pending full" : "ov-pending"}>
        {items.map((a) => (
          <li key={a.key}>
            <span className={`sev ${a.tone}`} role="img" aria-label={a.tone === "bad" ? "嚴重" : "注意"}>
              !
            </span>
            <span className="dim num ov-time" title={a.at ? formatMs(a.at.getTime()) : undefined}>
              {a.at ? shortTime(a.at.getTime(), now) : ""}
            </span>
            <span className="ov-pending-t" title={clean(a.text)}>
              <Txt value={a.text} />
            </span>
            {a.go && (
              <a className="apb" href={a.go.to}>
                {a.go.label}
              </a>
            )}
            {a.open && (
              <button type="button" className="apb" onClick={() => s.open(a.open!.to)}>
                {a.open.label}
              </button>
            )}
            {a.ack && (
              <button type="button" className="apb no" disabled={s.action.busy} onClick={() => setAcking(a.ack!)}>
                解除
              </button>
            )}
            {/* 誘餌檔 (紅) 的告警不能略過 */}
            {a.tone !== "bad" ? (
              <button type="button" className="ax" aria-label={`略過：${clean(a.text)}`} title="略過 24 小時" onClick={() => s.setLayout(dismiss(s.layout, a.key))}>
                ×
              </button>
            ) : (
              <span className="ax" aria-hidden="true" />
            )}
          </li>
        ))}
        {skipped.map((a) => (
          <li key={a.key} className="skipped">
            <span className="sev off" role="img" aria-label="已略過">
              !
            </span>
            <span className="dim num ov-time" />
            <span className="ov-pending-t dim">
              <Txt value={a.text} />
            </span>
            <button type="button" className="apb" onClick={() => s.setLayout({ ...s.layout, dismissed: Object.fromEntries(Object.entries(s.layout.dismissed).filter(([k]) => k !== a.key)) })}>
              還原
            </button>
            <span className="ax" aria-hidden="true" />
          </li>
        ))}
      </ul>
      <Confirm
        message={acking === null ? null : `解除 ${acking} 的鎖？下一個 session 會再啟動這個 Environment。請先在稽核紀錄確認是誰碰了誘餌檔。`}
        title="解除誘餌檔的鎖"
        confirmLabel="解除"
        danger
        onCancel={() => setAcking(null)}
        onConfirm={() => {
          const env = acking!;
          setAcking(null);
          void s.action.run(() => api("/api/decoy/ack", { method: "POST", body: { name: env } }), `已解除 ${env} 的鎖`).then(() => {
            s.reloadDash();
            s.reloadPending();
          });
        }}
      />
    </>
  );
}

// ---------------------------------------------------------------- 系統

/** 折線 (趨勢)：0–1000 的千分比，沒有取樣的格斷開 */
function Spark({ values, label, threshold }: { values: readonly (number | null)[]; label: string; threshold?: number }) {
  const n = values.length;
  if (n < 2 || values.every((v) => v === null)) return <span className="dim">還沒有取樣</span>;
  const segs: string[] = [];
  let cur: string[] = [];
  values.forEach((v, i) => {
    if (v === null) {
      if (cur.length > 0) segs.push(cur.join(" "));
      cur = [];
    } else cur.push(`${((i / (n - 1)) * 100).toFixed(2)},${(30 - (Math.min(1000, v) / 1000) * 28 - 1).toFixed(2)}`);
  });
  if (cur.length > 0) segs.push(cur.join(" "));
  return (
    <svg className="ov-spark" viewBox="0 0 100 30" preserveAspectRatio="none" role="img" aria-label={threshold === undefined ? label : `${label} (虛線為 ${threshold}%)`}>
      {threshold !== undefined && <line className="ov-thr" x1={0} x2={100} y1={30 - (threshold / 100) * 28 - 1} y2={30 - (threshold / 100) * 28 - 1} />}
      {segs.map((p, i) => (
        <polyline key={i} points={p} />
      ))}
    </svg>
  );
}

/** 一條堆疊長條：標題、百分比 (超過門檻時標色並加 !)、右側說明；滑過看趨勢與各段 */
function MeterRow({ name, percent, note, parts, total, tone, trend, range, threshold }: { name: string; percent: number | null; note: string; parts: readonly Part[]; total: number; tone: Tone; trend: readonly (number | null)[] | null; range: string; threshold?: number }) {
  const segs = stack(parts, total);
  const p = percent === null ? "—" : `${Math.round(percent)}%`;
  return (
    <div className="ov-meter hovercard-host" tabIndex={0} aria-label={`${name} ${p}，${note}`}>
      <div className="ov-meter-h">
        <b>{name}</b>
        <span className={tone === "bad" ? "num c-bad" : tone === "warn" ? "num c-warn" : "num"}>{p}</span>
        {tone !== "ok" && <Tip tone={tone === "bad" ? "bad" : "warn"} text={`${name} 超過${tone === "bad" ? "警示" : "提醒"}門檻 (系統的齒輪可調)`} />}
        <span className="sp" />
        <span className="dim num">{note}</span>
      </div>
      <svg className="ov-stk" viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true">
        <rect className="track" x={0} y={0} width={100} height={10} />
        {segs.map((g, i) => (g.w > 0 ? <rect key={i} className={g.cls} x={g.x} y={0} width={g.w} height={10} /> : null))}
      </svg>
      <div className="hovercard" role="tooltip">
        <b>
          {name} · {range}
        </b>
        {/* 沒有取樣的量 (另一個磁碟) 不畫趨勢 */}
        {trend !== null && <Spark values={trend} label={`${name} 的趨勢`} threshold={threshold} />}
        {segs
          .filter((g) => g.w > 0)
          .map((g, i) => (
            <span key={i} className="ov-lg">
              <i className={`sq ${g.cls}`} aria-hidden="true" />
              <Txt value={g.label} />
              <span className="sp" />
              <span className="num">{Math.round(g.w)}%</span>
            </span>
          ))}
      </div>
    </div>
  );
}

const point = (k: keyof SystemPoint) => (p: SystemPoint | null) => p?.[k] ?? null;

const CLOSED_KEY = "uran.sysClosed";
/** 收合的 Environment (存的 JSON；格式不對時為空) */
function loadClosedEnvs(): string[] {
  try {
    const v: unknown = JSON.parse(loadPref(CLOSED_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string" && x.length <= 100).slice(0, 50) : [];
  } catch {
    return [];
  }
}

export function SystemBody({ s }: { s: Shared }) {
  // 收合的 Environment 存在這個瀏覽器
  const [closed, setClosedState] = useState<ReadonlySet<string>>(() => new Set(loadClosedEnvs()));
  const setClosed = (f: (p: ReadonlySet<string>) => ReadonlySet<string>) =>
    setClosedState((p) => {
      const n = f(p);
      savePref(CLOSED_KEY, JSON.stringify([...n].slice(0, 50)));
      return n;
    });
  const sys = s.sys;
  const o = s.layout.opts;
  const environments = useMemo(() => (s.dash?.env_ips ?? []).map((e) => e.environment), [s.dash]);
  const g = useMemo(() => groupUsage(sys?.containers ?? [], s.usage?.agents ?? [], s.dash?.agent_meta ?? [], environments.length > 0 ? environments : ["default"]), [sys, s.usage, s.dash, environments]);
  if (!sys) return s.errors.includes("系統") ? <Tip tone="bad" text="讀不到系統的用量 (容器引擎沒有回應)" /> : <span className="skel skel-line" aria-hidden="true" />;
  const cpus = sys.cpus ?? 0;
  // CPU% × 10 的合計 / (CPU 數 × 1000) = 占全部 CPU 的比例
  const cpuTotal = cpus * 1000;
  const cpuParts: Part[] = [];
  const ramParts: Part[] = [];
  const swapParts: Part[] = [];
  g.envs.forEach((e, ei) => {
    e.agents.forEach((a, ai) => {
      cpuParts.push({ cls: shade(ei, ai), label: `${e.environment} / ${a.name}`, value: a.cpu_x10 });
      ramParts.push({ cls: shade(ei, ai), label: `${e.environment} / ${a.name}`, value: a.mem });
      swapParts.push({ cls: shade(ei, ai), label: `${e.environment} / ${a.name}`, value: a.swap });
    });
    if (e.cpu_x10 !== null) {
      cpuParts.push({ cls: shade(ei, null), label: `${e.environment} 容器本身`, value: e.self.cpu_x10 });
      ramParts.push({ cls: shade(ei, null), label: `${e.environment} 容器本身`, value: e.self.mem });
      swapParts.push({ cls: shade(ei, null), label: `${e.environment} 容器本身`, value: e.self.swap ?? 0 });
    }
  });
  // Swap 的其他 = 整台已用 − Environment 的容器 (uran 其他容器與系統分不開)
  const swapEnvs = swapParts.reduce((a, p) => a + p.value, 0);
  swapParts.push({ cls: "k-sys", label: "其他", value: Math.max(0, (sys.swap_used ?? 0) - swapEnvs) });
  cpuParts.push({ cls: "k-uran", label: "uran 其他容器", value: g.others.cpu_x10 });
  ramParts.push({ cls: "k-uran", label: "uran 其他容器", value: g.others.mem });
  const containersCpu = cpuParts.reduce((a, p) => a + p.value, 0);
  const containersRam = ramParts.reduce((a, p) => a + p.value, 0);
  // 系統 = 整台的用量 − 所有容器 (容器引擎的 VM 或主機上 uran 以外的程式)；讀不到整台的用量時不列
  const sysCpu = sys.host_cpu_x10 != null ? Math.max(0, sys.host_cpu_x10 - containersCpu) : null;
  const sysRam = sys.mem_available != null && sys.mem_total ? Math.max(0, sys.mem_total - sys.mem_available - containersRam) : null;
  if (sysCpu !== null) cpuParts.push({ cls: "k-sys", label: "系統", value: sysCpu });
  if (sysRam !== null) ramParts.push({ cls: "k-sys", label: "系統", value: sysRam });
  const cpuUsed = containersCpu + (sysCpu ?? 0);
  const ramUsed = containersRam + (sysRam ?? 0);
  const cpu = cpus > 0 ? Math.min(100, (cpuUsed / cpuTotal) * 100) : null;
  const ram = percentOf(ramUsed, sys.mem_total);
  const disk = percentOf(sys.disk_used ?? null, sys.disk_total ?? null);
  // workspace 在另一個磁碟：分兩條 (資料目錄、workspace)
  const wsDisk = sys.ws_disk_total ? percentOf(sys.ws_disk_used ?? null, sys.ws_disk_total) : null;
  const split = sys.ws_disk_total != null;
  const swap = percentOf(sys.swap_used, sys.swap_total);
  const trend = s.dash?.system ?? [];
  const range = RANGE_LABEL[s.range];
  const toggle = (env: string) => setClosed((p) => new Set(p.has(env) ? [...p].filter((x) => x !== env) : [...p, env]));
  const pct = (cpu_x10: number) => (cpus > 0 ? `${Math.round((cpu_x10 / cpuTotal) * 100)}%` : "—");
  return (
    <>
      <MeterRow name="CPU" percent={cpu} note={cpu !== null ? `${Math.round(cpu)}% / ${cpus} 核` : "—"} parts={cpuParts} total={cpuTotal} tone={toneAt(cpu, o)} trend={trend.map(point("cpu"))} range={range} threshold={o.bad} />
      <MeterRow name="RAM" percent={ram} note={sys.mem_total ? `${formatBytes(ramUsed)} / ${formatBytes(sys.mem_total)}` : "—"} parts={ramParts} total={sys.mem_total ?? 0} tone={toneAt(ram, o)} trend={trend.map(point("ram"))} range={range} threshold={o.bad} />
      <MeterRow
        name="HDD"
        percent={disk}
        note={sys.disk_total ? `${formatBytes(sys.disk_used ?? 0)} / ${split ? "資料目錄" : "主機"} ${formatBytes(sys.disk_total)}` : "—"}
        parts={[{ cls: "k-hdd", label: split ? "資料目錄的磁碟" : "主機", value: sys.disk_used ?? 0 }]}
        total={sys.disk_total ?? 0}
        tone={toneAt(disk, o)}
        trend={trend.map(point("disk"))}
        range={range}
        threshold={o.bad}
      />
      {split && (
        <MeterRow
          name="HDD"
          percent={wsDisk}
          note={`${formatBytes(sys.ws_disk_used ?? 0)} / workspace ${formatBytes(sys.ws_disk_total ?? 0)}`}
          parts={[{ cls: "k-hdd", label: "workspace 的磁碟", value: sys.ws_disk_used ?? 0 }]}
          total={sys.ws_disk_total ?? 0}
          tone={toneAt(wsDisk, o)}
          trend={null}
          range={range}
        />
      )}
      <MeterRow
        name="Swap"
        percent={swap}
        note={sys.swap_total ? `${formatBytes(sys.swap_used ?? 0)} / ${formatBytes(sys.swap_total)}` : "—"}
        parts={swapParts}
        total={sys.swap_total ?? 0}
        tone={toneAt(swap, o)}
        trend={trend.map(point("swap"))}
        threshold={o.bad}
        range={range}
      />
      <table className="mini auto ov-envs">
        <thead>
          <tr>
            <th className="grow" />
            <th className="num">CPU</th>
            <th className="num">RAM</th>
            <th className="num">
              Swap <Tip tone="info" text="Agent 為其程序的 VmSwap 合計；容器本身 = 容器 − 各 Agent" />
            </th>
          </tr>
        </thead>
        <tbody>
          {g.envs.map((e, ei) => {
            const open = !closed.has(e.environment);
            const outdated = sys.outdated?.some((x) => x.environment === e.environment);
            return [
              <tr key={e.environment} className="grp">
                <td>
                  <button type="button" className="ov-tg" aria-expanded={open} aria-label={`${open ? "收合" : "展開"} ${clean(e.environment)}`} onClick={() => toggle(e.environment)}>
                    <Icon name={open ? "down" : "next"} size={12} />
                  </button>
                  <i className={`sq ${shade(ei, 0)}`} aria-hidden="true" />
                  <Open s={s} to={{ kind: "env", name: e.environment }}>
                    <Txt value={e.environment} />
                  </Open>
                  {e.cpu_x10 === null && (
                    <>
                      {" "}
                      <Tip tone="info" text="容器沒在執行" />
                    </>
                  )}
                  {outdated && (
                    <>
                      {" "}
                      <Tip text="設定已改變，容器待重建 (系統頁的「套用」)" />
                    </>
                  )}
                </td>
                <td className="num">{e.cpu_x10 === null ? "—" : pct(e.cpu_x10)}</td>
                <td className="num">{e.mem === null ? "—" : formatBytes(e.mem)}</td>
                <td className="num">{e.swap === null ? "—" : formatBytes(e.swap)}</td>
              </tr>,
              ...(open
                ? [
                    ...e.agents.map((a, ai) => (
                      <tr key={`${e.environment}/${a.name}`} className="sub">
                        <td>
                          <i className={`sq ${shade(ei, ai)}`} aria-hidden="true" />
                          <Open s={s} to={{ kind: "agent", name: a.name }}>
                            <Txt value={a.name} />
                          </Open>
                        </td>
                        <td className="num">{pct(a.cpu_x10)}</td>
                        <td className="num">{formatBytes(a.mem)}</td>
                        <td className="num">{e.swap === null ? "—" : formatBytes(a.swap)}</td>
                      </tr>
                    )),
                    ...(e.cpu_x10 !== null
                      ? [
                          <tr key={`${e.environment}/self`} className="sub">
                            <td className="dim">
                              <i className={`sq ${shade(ei, null)}`} aria-hidden="true" />
                              容器本身
                            </td>
                            <td className="num">{pct(e.self.cpu_x10)}</td>
                            <td className="num">{formatBytes(e.self.mem)}</td>
                            <td className="num">{e.self.swap === null ? "—" : formatBytes(e.self.swap)}</td>
                          </tr>,
                        ]
                      : []),
                  ]
                : e.cpu_x10 !== null
                  ? [
                      // 收合時只列子項的顏色對應
                      <tr key={`${e.environment}/legend`} className="lgr">
                        <td colSpan={4}>
                          {e.agents.map((a, ai) => (
                            <span key={a.name}>
                              <i className={`sq ${shade(ei, ai)}`} aria-hidden="true" />
                              <Txt value={a.name} />
                            </span>
                          ))}
                          <span>
                            <i className={`sq ${shade(ei, null)}`} aria-hidden="true" />
                            容器本身
                          </span>
                        </td>
                      </tr>,
                    ]
                  : []),
            ];
          })}
          <tr className="grp">
            <td>
              <span className="ov-tg" aria-hidden="true" />
              <i className="sq k-uran" aria-hidden="true" />
              <a className="ov-plain" href="#/system">uran 其他容器</a>
            </td>
            <td className="num">{pct(g.others.cpu_x10)}</td>
            <td className="num">{formatBytes(g.others.mem)}</td>
            <td className="num dim">—</td>
          </tr>
          <tr className="grp">
            <td>
              <span className="ov-tg" aria-hidden="true" />
              <i className="sq k-sys" aria-hidden="true" />
              系統{" "}
              <Tip tone="info" text="容器引擎的 VM (或主機) 上 uran 容器以外的用量" />
            </td>
            <td className="num">{sysCpu === null ? "—" : pct(sysCpu)}</td>
            <td className="num">{sysRam === null ? "—" : formatBytes(sysRam)}</td>
            <td className="num dim">—</td>
          </tr>
          <tr className="grp free">
            <td>
              <span className="ov-tg" aria-hidden="true" />
              <i className="sq k-free" aria-hidden="true" />
              可用
            </td>
            <td className="num">{cpu === null ? "—" : `${Math.max(0, 100 - Math.round(cpu))}%`}</td>
            <td className="num">{sys.mem_total ? formatBytes(Math.max(0, sys.mem_total - ramUsed)) : "—"}</td>
            <td className="num">{sys.swap_total ? formatBytes(Math.max(0, sys.swap_total - (sys.swap_used ?? 0))) : "—"}</td>
          </tr>
        </tbody>
      </table>
    </>
  );
}

/** 整數設定欄位 (齒輪)：只在合格時套用 */
/** 整數設定：輸入中保留文字，離開或 Enter 時才檢查；不合格時還原並以 ! 說明範圍 */
function IntField({ label, value, min, max, onChange, hint }: { label: string; value: number; min: number; max: number; onChange: (v: number) => void; hint?: string }) {
  const [text, setText] = useState<string | null>(null);
  const [bad, setBad] = useState(false);
  const commit = () => {
    if (text === null) return;
    const v = Number(text);
    if (text.trim() !== "" && Number.isInteger(v) && v >= min && v <= max) {
      setBad(false);
      if (v !== value) onChange(v);
    } else {
      setBad(true);
    }
    setText(null);
  };
  return (
    <label className="ov-opt">
      <span>{label}</span>
      <input
        type="number"
        min={min}
        max={max}
        step={1}
        value={text ?? String(value)}
        aria-invalid={bad || undefined}
        onChange={(e) => {
          setBad(false);
          setText(e.currentTarget.value);
        }}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
        }}
      />
      {bad && <Tip text={`請輸入 ${min}–${max} 的整數`} />}
      {hint && <span className="dim ov-hint">{hint}</span>}
    </label>
  );
}

export function SystemSettings({ s }: { s: Shared }) {
  const o = s.layout.opts;
  return (
    <div className="ov-opts">
      <IntField label="提醒門檻 (%)" value={o.warn} min={1} max={o.bad - 1} onChange={(warn) => setOpt(s, { warn })} />
      <IntField label="警示門檻 (%)" value={o.bad} min={o.warn + 1} max={100} onChange={(bad) => setOpt(s, { bad })} />
    </div>
  );
}

// ---------------------------------------------------------------- 任務

/** 長條上方的一排等寬格子：滑過時顯示該格的 tooltip (SVG 的 rect 不能用 CSS 的 tooltip)；
 *  左半的 tooltip 靠左、右半的靠右 (不超出 widget) */
function BarTips({ tips }: { tips: readonly string[] }) {
  return (
    <div className="ov-bartips">
      {tips.map((t, i) => (
        <span key={i} className={i < tips.length / 2 ? "tip l" : "tip r"} data-tip={t} />
      ))}
    </div>
  );
}

/** 密集長條：每格由下而上為完成 (淺灰藍)、失敗 (紅)、送出的核准請求 (黃) */
function TrendBars({ d }: { d: DashboardView }) {
  const n = d.trend.length;
  const max = Math.max(1, ...d.trend.map((b) => b.done + b.failed + b.approvals));
  const w = 100 / Math.max(1, n);
  const tips = d.trend.map((b, i) => {
    const parts = [`完成 ${b.done}`, `失敗 ${b.failed}`, ...(b.approvals > 0 ? [`核准請求 ${b.approvals}`] : [])];
    return `${shortTime(d.from_ms + i * d.bucket_ms)} 起：${parts.join("、")}`;
  });
  return (
    <div className="ov-bars">
      <svg className="ov-trend" viewBox="0 0 100 40" preserveAspectRatio="none" role="img" aria-label="任務趨勢：完成、失敗、核准請求">
      {d.trend.map((b, i) => {
        if (b.done + b.failed + b.approvals === 0) return null;
        const h = (v: number) => (v / max) * 38;
        let y = 40;
        const seg = (v: number, cls: string) => {
          if (v === 0) return null;
          y -= h(v);
          return <rect className={cls} x={i * w + w * 0.1} y={y} width={w * 0.8} height={h(v)} />;
        };
        return (
          <g key={i}>
            {seg(b.done, "c-data-f")}
            {seg(b.failed, "c-bad-f")}
            {seg(b.approvals, "c-warn-f")}
          </g>
        );
      })}
      <line className="ov-base" x1={0} y1={39.8} x2={100} y2={39.8} />
    </svg>
    <BarTips tips={tips} />
    </div>
  );
}

function ApprovalRow({ a, s, now }: { a: ApprovalView; s: Shared; now: number }) {
  const waited = waitedMinutes(a.created, now);
  const late = waited !== null && waited >= s.layout.opts.overdueMin;
  const summary = firstLines(clean(a.summary), 1).head;
  // 期限到了就不能再核准或拒絕 (伺服器也會拒絕)
  const left = secondsUntil(a.expires, now);
  const expired = left !== null && left <= 0;
  const openTask = (e: { target: EventTarget }) => {
    if (e.target instanceof Element && e.target.closest("button")) return;
    if (a.task_id !== null && a.task_id !== undefined) go({ page: "overview", task: a.task_id });
  };
  return (
    <li className="ov-row" tabIndex={0} onClick={openTask} onKeyDown={(e) => e.key === "Enter" && e.target === e.currentTarget && openTask(e)}>
      <span className="ov-model">
        <Txt value={actionLabel(a.action)} />
      </span>
      <span className="apt tip" tabIndex={0} data-tip={`${clean(a.agent)} · ${summary}`}>
        <b>
          <Txt value={a.agent} />
        </b>{" "}
        <span className="dim">
          <Txt value={summary} />
        </span>
      </span>
      {waited !== null && <span className={late ? "num c-bad nw" : "num dim nw"}>{waited < 1 ? "剛剛" : `等 ${formatDuration(waited * 60)}`}</span>}
      <button type="button" className="apb ok" disabled={s.board.act.busy || expired} aria-label={`核准 ${clean(a.agent)} 的 ${clean(actionLabel(a.action))}`} onClick={() => s.board.act.onDecide(a, "approve")}>
        核准
      </button>
      <button type="button" className="apb no" disabled={s.board.act.busy || expired} aria-label={`拒絕 ${clean(a.agent)} 的 ${clean(actionLabel(a.action))}`} onClick={() => s.board.act.onDecide(a, "deny")}>
        拒絕
      </button>
    </li>
  );
}

export function TrendBody({ s, full }: { s: Shared; full: boolean }) {
  const d = s.dash;
  if (!d) return <span className="skel skel-line" aria-hidden="true" />;
  const done = d.trend.reduce((a, b) => a + b.done, 0);
  const failed = d.trend.reduce((a, b) => a + b.failed, 0);
  const rate = failureRate(done, failed);
  const loaded = s.board.approvals !== null && s.board.approvals !== undefined;
  const pending = s.board.approvals ?? [];
  const now = Date.now();
  return (
    <>
      <div className="ov-sum">
        <span>
          完成 <b className="num">{done}</b>
        </span>
        <span>
          失敗 <b className={failed > 0 ? "num c-bad" : "num"}>{failed}</b>
          {rate !== null && rate >= FAILURE_WARN && (
            <>
              {" "}
              <Tip tone="bad" text={`失敗率 ${rate}%`} />
            </>
          )}
        </span>
        <span>
          待核准 <b className={pending.length > 0 ? "num c-warn" : "num"}>{loaded ? pending.length : "—"}</b>
        </span>
        <span className="sp" />
        <span className="dim tip" tabIndex={0} data-tip={`核准已處理 ${d.approvals.decided}、送出 ${d.approvals.requested}、過期 ${d.approvals.expired}`}>
          {d.approvals.avg_response_s !== null ? `核准平均 ${formatDuration(d.approvals.avg_response_s)}` : `核准 ${d.approvals.decided} 筆`}
        </span>
      </div>
      <TrendBars d={d} />
      <div className="ov-axis dim">
        <span>{RANGE_LABEL[s.range]}前</span>
        <span>每格 {formatDuration(d.bucket_ms / 1000)}</span>
        <span>現在</span>
      </div>
      {pending.length > 0 && (
        <ul className="ov-aplist">
          {(full ? pending : pending.slice(0, 4)).map((a) => (
            <ApprovalRow key={a.id} a={a} s={s} now={now} />
          ))}
          {!full && pending.length > 4 && (
            <li>
              <button type="button" className="linkish" onClick={() => s.open({ kind: "widget", id: "trend" })}>
                另有 {pending.length - 4} 筆待核准
              </button>
            </li>
          )}
        </ul>
      )}
    </>
  );
}

export function TrendSettings({ s }: { s: Shared }) {
  return (
    <div className="ov-opts">
      <IntField label="等超過幾分鐘標示逾期" value={s.layout.opts.overdueMin} min={1} max={1440} onChange={(overdueMin) => setOpt(s, { overdueMin })} />
    </div>
  );
}

// ---------------------------------------------------------------- 安全事件

const SECURITY_KIND: Record<string, string> = { decoy: "讀取誘餌", watch_failed: "誘餌監看失敗", login_failed: "登入失敗", secret: "秘密掃描" };
const SECURITY_ACTION: Record<string, string> = { stopped: "停止", stop_failed: "停止失敗", unwatched: "未監看", refused: "拒絕", blocked: "擋下" };

/** 安全事件的處置文字：停止時列出 Environment 中被停的 Agent */
function securityAction(e: SecurityEvent, agents: readonly AgentMeta[]): string {
  const base = SECURITY_ACTION[e.action] ?? clean(e.action);
  if (e.action === "stopped" && e.environment) {
    const names = agents.filter((a) => a.environment === e.environment).map((a) => clean(a.name));
    return names.length > 0 ? `${base} ${names.join("、")}` : `${base} ${clean(e.environment)}`;
  }
  return base;
}

export function SecurityBody({ s, full }: { s: Shared; full: boolean }) {
  const [q, setQ] = useState("");
  const [kind, setKind] = useState("");
  const all = s.dash?.security ?? [];
  const agents = s.dash?.agent_meta ?? [];
  const now = Date.now();
  const view = all.map((e) => ({
    e,
    action: securityAction(e, agents),
    // 登入失敗的次數接在帳號後面
    target: e.kind === "login_failed" && e.detail !== "" && e.detail !== undefined ? `${e.target} ×${e.detail}` : e.target,
    time: shortTime(e.ts_ms, now),
  }));
  const rows = view.filter((r) => (kind === "" || r.e.kind === kind) && has(q, r.target, r.action, r.time, SECURITY_KIND[r.e.kind] ?? r.e.kind));
  return (
    <>
      <ListBar q={q} setQ={setQ} label="搜尋安全事件" count={rows.length} total={all.length}>
        <Dropdown label="類型" value={kind} options={options("全部", uniq(all.map((e) => e.kind)), (k) => SECURITY_KIND[k] ?? k)} onChange={setKind} />
      </ListBar>
      <div className={full ? "ov-scroll full" : "ov-scroll"}>
        <table className="mini ov-fit">
          <thead>
            <tr>
              <th className="col-time">時間</th>
              <th className="col-kind">類型</th>
              <th className="ov-grow">對象</th>
              <th className="col-kind">處置</th>
            </tr>
          </thead>
          <tbody>
            {rows.map(({ e, action, target, time }, i) => {
              const bad = e.kind === "decoy" || e.action === "stop_failed";
              return (
                <tr
                  key={`${e.ts_ms}-${i}`}
                  {...rowProps(s, {
                    kind: "row",
                    title: SECURITY_KIND[e.kind] ?? e.kind,
                    fields: [
                      ["時間", formatMs(e.ts_ms)],
                      ["類型", SECURITY_KIND[e.kind] ?? e.kind],
                      ["對象", target],
                      ["處置", action],
                      ...(e.kind === "watch_failed" && e.detail ? ([["原因", e.detail]] as const) : []),
                    ],
                    to: "#/audit/host",
                  })}
                >
                  <td className="dim col-time" title={formatMs(e.ts_ms)}>
                    {time}
                  </td>
                  <td className={e.kind === "decoy" ? "c-bad" : undefined}>{SECURITY_KIND[e.kind] ?? <Txt value={e.kind} />}</td>
                  <td className="mono ellipsis ov-grow" title={clean(target)}>
                    <Txt value={target} />
                  </td>
                  <td className={bad && e.action === "stop_failed" ? "c-bad nw" : "dim nw"}>
                    <Txt value={action} />
                    {e.kind === "watch_failed" && (
                      <>
                        {" "}
                        <Tip text={e.detail ? `誘餌監看失敗：${clean(e.detail)}` : "誘餌監看失敗"} />
                      </>
                    )}
                    {e.action === "stop_failed" && (
                      <>
                        {" "}
                        <Tip tone="bad" text="誘餌被碰到，但停止容器失敗：請到系統頁確認並手動停止" />
                      </>
                    )}
                  </td>
                </tr>
              );
            })}
            {s.dash && rows.length === 0 && <EmptyRow cols={4} total={all.length} none="最近 7 天沒有安全事件" />}
          </tbody>
        </table>
      </div>
      {all.length >= 100 && <p className="dim ov-note">最新 100 筆</p>}
    </>
  );
}

// ---------------------------------------------------------------- Agent

/** 整數百分比 (讀不到為 —) */
const pctInt = (p: number | null) => (p === null ? "—" : `${Math.round(p)}%`);

/** 活動條：每格一個矩形；有活動 (淺灰藍)、等待核准 (黃)、tool 失敗 (紅) */
function Strip({ a, label }: { a: DashboardAgent; label: string }) {
  const n = a.strip.length || 1;
  const w = 100 / n;
  const CLS = ["", "c-data-f", "c-warn-f", "c-bad-f"] as const;
  return (
    <svg className="ov-strip" viewBox="0 0 100 10" preserveAspectRatio="none" role="img" aria-label={label}>
      <rect className="track" x={0} y={0} width={100} height={10} />
      {a.strip.map((v, i) => (v > 0 && v < 4 ? <rect key={i} className={CLS[v]} x={i * w} y={0} width={w} height={10} /> : null))}
    </svg>
  );
}

/** 細長條 (相對於同一欄的最大值)；`bad` 為其中紅色的部分 */
function MiniBar({ value, bad = 0, max }: { value: number; bad?: number; max: number }) {
  const scale = max > 0 ? 100 / max : 0;
  return (
    <svg className="ov-mb" viewBox="0 0 100 4" preserveAspectRatio="none" aria-hidden="true">
      <rect className="track" x={0} y={0} width={100} height={4} />
      <rect className="c-data-f" x={0} y={0} width={Math.max(0, value - bad) * scale} height={4} />
      {bad > 0 && <rect className="c-bad-f" x={Math.max(0, value - bad) * scale} y={0} width={bad * scale} height={4} />}
    </svg>
  );
}

export function AgentsBody({ s, full }: { s: Shared; full: boolean }) {
  // 排序存在版面偏好 (widget 與側邊欄共用，重新整理後保留)
  const sort = { key: s.layout.opts.agentSort, dir: s.layout.opts.agentDir };
  const setSort = (f: (p: typeof sort) => typeof sort) => {
    const n = f(sort);
    setOpt(s, { agentSort: n.key, agentDir: n.dir });
  };
  const nowMs = Date.now();
  const activity = new Map((s.dash?.agents ?? []).map((a) => [a.name, a]));
  const meta = new Map((s.dash?.agent_meta ?? []).map((m) => [m.name, m]));
  const empty = (name: string): DashboardAgent => ({ name, run_ms: 0, done: 0, failed: 0, tools: 0, tool_failures: 0, input_tokens: 0, output_tokens: 0, strip: [] });
  const rows = (s.overview?.agents ?? []).map((a) => ({ view: a, act: activity.get(a.name) ?? empty(a.name), meta: meta.get(a.name), use: s.usage?.agents.find((u) => u.name === a.name) }));
  const val = (r: (typeof rows)[number]): number | string =>
    ({
      name: r.view.name,
      environment: r.view.environment,
      model: r.meta?.model ?? "",
      auto: r.view.auto_until_ms !== null && r.view.auto_until_ms > nowMs ? 1 : 0,
      run: r.act.run_ms,
      tasks: r.act.done + r.act.failed,
      tools: r.act.tools,
      tokens: r.act.input_tokens + r.act.output_tokens,
      usage: r.use?.cpu_x10 ?? -1,
      repos: r.meta?.repos ?? 0,
    })[sort.key];
  rows.sort((x, y) => {
    const a = val(x);
    const b = val(y);
    return (a < b ? -1 : a > b ? 1 : 0) * sort.dir || x.view.name.localeCompare(y.view.name);
  });
  const maxRun = Math.max(1, ...rows.map((r) => r.act.run_ms));
  const maxTasks = Math.max(1, ...rows.map((r) => r.act.done + r.act.failed));
  const limit = full ? rows.length : s.layout.opts.agentRows;
  const head = (key: AgentSort, label: string, cls?: string) => (
    <th className={cls} aria-sort={sort.key === key ? (sort.dir < 0 ? "descending" : "ascending") : undefined}>
      <button type="button" className="ov-sort" onClick={() => setSort((p) => ({ key, dir: p.key === key ? ((-p.dir) as 1 | -1) : -1 }))}>
        {label}
        {sort.key === key ? (sort.dir < 0 ? " ↓" : " ↑") : ""}
      </button>
    </th>
  );
  const now = Date.now();
  return (
    <>
      <div className="ov-scroll wide">
        <table className="mini auto ov-agents-t">
          <thead>
            <tr>
              {head("name", "Agent")}
              {head("environment", "Environment")}
              {head("model", "模型")}
              {head("auto", "auto")}
              {head("run", "執行時間")}
              {head("tasks", "任務")}
              {head("tools", "tool")}
              {head("tokens", "token 入 / 出")}
              {head("usage", "CPU · RAM")}
              {head("repos", "repo", "num")}
              <th className="ov-col-strip">
                <span className="ov-lgs tip" aria-label="圖例" tabIndex={0} data-tip={`每格的時間依時間範圍而定：${RANGE_LABEL[s.range]}前 → 現在`}>
                  <span>
                    <i className="sq c-data-b" aria-hidden="true" />
                    有活動
                  </span>
                  <span>
                    <i className="sq c-warn-b" aria-hidden="true" />
                    等待核准
                  </span>
                  <span>
                    <i className="sq c-bad-b" aria-hidden="true" />
                    tool 失敗
                  </span>
                </span>
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.slice(0, limit).map(({ view: a, act, meta: m, use }) => {
              const auto = a.auto_until_ms !== null && a.auto_until_ms > now;
              const autoTip = auto ? `Auto 開啟中，並行 ${a.sessions}/${m?.concurrency ?? 1}，到 ${shortTime(a.auto_until_ms!)}` : `Auto 未開啟 (並行上限 ${m?.concurrency ?? 1})`;
              return (
                <tr key={a.name} {...rowProps(s, { kind: "agent", name: a.name })} className={a.configured ? "ov-row" : "ov-row dim"}>
                  <td>
                    <span className="ov-state" title={agentLabel(a.state).text}>
                      <Dot tone={agentLabel(a.state).tone} />
                      <span className="sr-only">{agentLabel(a.state).text}</span>
                    </span>
                    <Open s={s} to={{ kind: "agent", name: a.name }}>
                      <b>
                        <Txt value={a.name} />
                      </b>
                    </Open>
                  </td>
                  <td>
                    <Open s={s} to={{ kind: "env", name: a.environment }}>
                      <Txt value={a.environment} />
                    </Open>
                  </td>
                  <td>{m?.model ? <span className="ov-model">{clean(m.model)}</span> : <span className="dim">預設</span>}</td>
                  <td>
                    <span className={auto ? "tip ov-auto c-run" : "tip ov-auto off"} tabIndex={0} role="img" aria-label={autoTip} data-tip={autoTip}>
                      <Icon name="play" size={12} />
                    </span>
                  </td>
                  <td className="ov-barcell">
                    <MiniBar value={act.run_ms} max={maxRun} />
                    <span className="num">{formatDuration(act.run_ms / 1000)}</span>
                  </td>
                  <td className="ov-barcell">
                    <span title={`完成 ${act.done}、失敗 ${act.failed}`}>
                      <MiniBar value={act.done + act.failed} bad={act.failed} max={maxTasks} />
                    </span>
                    <span className="num">
                      {act.done}
                      {act.failed > 0 && <span className="c-bad"> / {act.failed}</span>}
                    </span>
                  </td>
                  <td className="ov-n">
                    {compact(act.tools)}
                    {act.tool_failures > 0 && (
                      <span className="c-bad tip" tabIndex={0} role="img" aria-label={`${act.tool_failures} 次失敗`} data-tip={`${act.tool_failures} 次失敗`}>
                        {" "}
                        / {compact(act.tool_failures)}
                      </span>
                    )}
                  </td>
                  <td className="ov-n">
                    {compact(act.input_tokens)} / {compact(act.output_tokens)}
                  </td>
                  <td className="ov-n">{use ? `${pctInt(cpuShare(use.cpu_x10, s.sys?.cpus))} · ${formatBytes(use.mem)}` : <span className="dim">—</span>}</td>
                  <td className="num">{m?.repos ?? 0}</td>
                  <td className="ov-col-strip">
                    <Strip a={act} label={`${clean(a.name)} 的活動`} />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {rows.length > limit && (
        <Btn className="sm ov-more" onClick={() => s.open({ kind: "widget", id: "agents" })}>
          還有 {rows.length - limit} 個 Agent →
        </Btn>
      )}
    </>
  );
}

/** 處理序列的齒輪：卡片寬度、等待中的任務 */
export function QueueSettings({ s }: { s: Shared }) {
  return (
    <div className="ov-opts">
      {s.board.cardWidth}
      <Dropdown
        label="等待中的任務"
        value={s.layout.opts.waitMode}
        options={[
          { value: "mini", label: "縮小" },
          { value: "card", label: "完整卡片" },
          { value: "hide", label: "不顯示" },
        ]}
        onChange={(waitMode) => setOpt(s, { waitMode })}
      />
    </div>
  );
}

/** 完成序列的齒輪：卡片寬度、第一列以外的顯示方式 */
export function RecentSettings({ s }: { s: Shared }) {
  return (
    <div className="ov-opts">
      {s.board.doneWidth}
      <Dropdown
        label="其餘"
        value={s.layout.opts.recentMode}
        options={[
          { value: "list", label: "一行一筆" },
          { value: "mini", label: "縮小" },
          { value: "card", label: "卡片" },
        ]}
        onChange={(recentMode) => setOpt(s, { recentMode })}
      />
    </div>
  );
}

export function AgentsSettings({ s }: { s: Shared }) {
  return (
    <div className="ov-opts">
      <IntField label="最多顯示幾個 Agent" value={s.layout.opts.agentRows} min={3} max={30} onChange={(agentRows) => setOpt(s, { agentRows })} hint="超過的在側邊欄查看。" />
    </div>
  );
}

// ---------------------------------------------------------------- Repo

/** 推送狀態 (core 只讀 .git 的 ref，不執行 git) */
export function ReposBody({ s, full }: { s: Shared; full: boolean }) {
  const mirrors = useApi<MirrorView[]>("/api/mirrors", POLL);
  const [q, setQ] = useState("");
  const [kind, setKind] = useState("");
  const [agent, setAgent] = useState("");
  const all = [
    ...(mirrors.data ?? []).map((m) => ({ key: `m${m.project_id}`, name: m.project || `#${m.project_id}`, kind: "mirror", agent: "", bytes: m.bytes as number | null, at: m.fetched_ms, state: null as { text: string; warn: boolean; tip?: string } | null })),
    ...(s.dash?.repos ?? []).map((r, i) => ({ key: `r${i}`, name: r.path, kind: "repo", agent: r.agent, bytes: r.bytes, at: r.updated_ms ?? (r.created_ms > 0 ? r.created_ms : null), state: repoState(r) })),
  ];
  const rows = all.filter((r) => (kind === "" || r.kind === kind) && (agent === "" || r.agent === agent) && has(q, r.name, r.agent, r.kind, r.state?.text ?? ""));
  const now = Date.now();
  return (
    <>
      <ListBar q={q} setQ={setQ} label="搜尋 repo" count={rows.length} total={all.length}>
        <Dropdown label="種類" value={kind} options={options("全部", ["mirror", "repo"])} onChange={setKind} />
        <Dropdown label="Agent" value={agent} options={options("全部", uniq(all.map((r) => r.agent)))} onChange={setAgent} />
      </ListBar>
      <div className={full ? "ov-scroll full" : "ov-scroll tall"}>
        <table className="mini ov-fit">
          <thead>
            <tr>
              <th>Repo</th>
              <th className="col-time">種類</th>
              <th className="col-kind">Agent</th>
              <th className="num col-kind">大小</th>
              <th className="num">最後更新</th>
              <th>狀態</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <tr
                key={r.key}
                {...rowProps(s, {
                  kind: "row",
                  title: r.name,
                  fields: [
                    ["Repo", r.name],
                    ["種類", r.kind],
                    ["Agent", r.agent || "—"],
                    ["大小", r.bytes === null ? "—" : formatBytes(r.bytes)],
                    ["最後更新", r.at === null ? "—" : formatMs(r.at)],
                    ...(r.state ? ([["狀態", r.state.text]] as const) : []),
                  ],
                  to: "#/agents",
                })}
              >
                <td className="mono ellipsis ov-grow" title={clean(r.name)}>
                  <Txt value={r.name} />
                </td>
                <td className="dim">{r.kind}</td>
                <td>
                  {r.agent === "" ? (
                    <span className="dim">—</span>
                  ) : (
                    <Open s={s} to={{ kind: "agent", name: r.agent }}>
                      <Txt value={r.agent} />
                    </Open>
                  )}
                </td>
                <td className="num">{r.bytes === null ? <span className="dim">—</span> : formatBytes(r.bytes)}</td>
                <td className="dim num" title={r.at === null ? undefined : formatMs(r.at)}>
                  {r.at === null ? "—" : ago(Math.max(0, Math.floor((now - r.at) / 1000)))}
                </td>
                <td className={r.state?.warn ? "c-warn nw" : "dim nw"}>
                  {r.state?.text ?? "—"}
                  {r.state?.tip && (
                    <>
                      {" "}
                      <Tip tone="info" text={r.state.tip} />
                    </>
                  )}
                </td>
              </tr>
            ))}
            {mirrors.data && s.dash && rows.length === 0 && <EmptyRow cols={6} total={all.length} none="沒有 repo" />}
          </tbody>
        </table>
      </div>
    </>
  );
}

// ---------------------------------------------------------------- Review 進度、Supervisor

export function ReviewBody({ s, full }: { s: Shared; full: boolean }) {
  const list = s.dash?.reviews ?? [];
  if (s.dash && list.length === 0) return <p className="dim">沒有 review checklist</p>;
  return (
    <div className={full ? "ov-scroll full" : "ov-scroll"}>
      <table className="mini ov-fit">
        <thead>
          <tr>
            <th>Checklist</th>
            <th>Agent</th>
            <th>進度</th>
            <th>標籤</th>
          </tr>
        </thead>
        <tbody>
          {list.map((r, i) => {
            const done = r.items > 0 && r.tagged >= r.items;
            // 標籤：數量多的在前
            const tags =
              Object.entries(r.tags)
                .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
                .map(([t, n]) => `${t} ${n}`)
                .join("、") || "—";
            return (
              <tr
                key={`${r.agent}-${r.name}-${i}`}
                {...rowProps(s, {
                  kind: "row",
                  title: r.name,
                  fields: [
                    ["Checklist", r.name],
                    ["Repo", r.repo],
                    ["Agent", r.agent],
                    ["進度", `${r.tagged}/${r.items}`],
                    ["標籤", tags],
                  ],
                  to: "#/tasks",
                })}
              >
                <td className="mono ellipsis" title={clean(`${r.repo} · ${r.name}`)}>
                  <span className="dim">
                    <Txt value={r.repo} />
                  </span>{" "}
                  <Txt value={r.name} />
                </td>
                <td>
                  <Open s={s} to={{ kind: "agent", name: r.agent }}>
                    <Txt value={r.agent} />
                  </Open>
                </td>
                <td className="ov-barcell ov-prog">
                  <MiniBar value={r.tagged} max={Math.max(1, r.items)} />
                  <span className="num">
                    {done && <Icon name="check" size={12} />}
                    {done ? " " : ""}
                    {r.tagged}/{r.items}
                  </span>
                </td>
                <td className="dim ellipsis ov-grow">
                  <Txt value={tags} />
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

export function SupervisorBody({ s, full }: { s: Shared; full: boolean }) {
  const list = s.dash?.guidance ?? [];
  if (s.dash && list.length === 0) return <p className="dim">{RANGE_LABEL[s.range]}內沒有指導</p>;
  return (
    <div className={full ? "ov-scroll full" : "ov-scroll"}>
      <table className="mini ov-fit">
        <thead>
          <tr>
            <th>Supervisor</th>
            <th>對象</th>
            <th>最近的指導</th>
            <th className="col-time">時間</th>
          </tr>
        </thead>
        <tbody>
          {list.map((g, i) => (
            <tr
              key={`${g.created_ms}-${i}`}
              {...rowProps(s, {
                kind: "row",
                title: `${g.from} → ${g.to}`,
                fields: [
                  ["Supervisor", g.from],
                  ["對象", g.to],
                  ["指導", g.text],
                  ["送達", g.delivered ? "已送達" : "還沒送達"],
                  ["時間", formatMs(g.created_ms)],
                ],
                to: "#/agents",
              })}
            >
              <td>
                <Open s={s} to={{ kind: "agent", name: g.from }}>
                  <b>
                    <Txt value={g.from} />
                  </b>
                </Open>
              </td>
              <td>
                <Open s={s} to={{ kind: "agent", name: g.to }}>
                  <Txt value={g.to} />
                </Open>
              </td>
              <td className={full ? "ov-grow" : "ellipsis ov-grow"} title={clean(g.text)}>
                {/* 未送達的標示放在文字前 (文字被截斷時仍看得到) */}
                {!g.delivered && (
                  <>
                    <Tip tone="info" text="還沒送達：被監督的 Agent 下一次使用 tool 時送達" />{" "}
                  </>
                )}
                <Txt value={g.text} />
              </td>
              <td className="dim col-time" title={formatMs(g.created_ms)}>
                {shortTime(g.created_ms)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

// ---------------------------------------------------------------- GitLab

const GITLAB_KIND: Record<string, { label: string; icon: IconName }> = {
  issue: { label: "Issue", icon: "issue" },
  mr: { label: "MR", icon: "mr" },
  push: { label: "Push", icon: "push" },
  pull: { label: "Pull", icon: "pull" },
  other: { label: "其他", icon: "doc" },
};
const GITLAB_RESULT: Record<string, string> = { ok: "完成", pending: "待核准", error: "被拒或失敗" };
/** GitLab tool 的中文名稱 (認不得的照原樣) */
const GITLAB_OP: Record<string, string> = {
  push: "push",
  clone: "clone",
  checkout: "checkout",
  fetch_discussion: "讀取討論",
  read_threads: "讀取討論",
  read_issue: "讀取 Issue",
  issue_update: "更新 Issue",
  read_mr: "讀取 MR",
  create_mr: "建立 MR",
  mr_update: "更新 MR",
  review: "review",
  comment: "留言",
  resolve_thread: "解決討論",
  mr_versions: "讀取 MR 版本",
  read_reports: "讀取報告",
  request_related_mrs: "相關 MR",
  link_repo: "連結 repo",
  search_code: "搜尋程式碼",
};

/** 專案加上 MR (`!`) 或 Issue (`#`) 的編號：依任務的來源 (push、clone 等也帶任務的編號)；來源不明時不加 */
function gitlabRef(e: GitlabEvent): string {
  if (!e.project) return "—";
  const src = e.source || (e.kind === "mr" || e.kind === "issue" ? e.kind : "");
  if (e.iid == null || (src !== "mr" && src !== "issue")) return e.project;
  return `${e.project}${src === "mr" ? "!" : "#"}${e.iid}`;
}

export function GitlabBody({ s, full }: { s: Shared; full: boolean }) {
  const [q, setQ] = useState("");
  const [kind, setKind] = useState("");
  const [agent, setAgent] = useState("");
  const all = s.dash?.gitlab ?? [];
  const now = Date.now();
  const view = all.map((e) => {
    const op = GITLAB_OP[e.op] ?? clean(e.op);
    // 解決討論的 detail 是討論的 id (雜湊)，不顯示
    const what = e.detail && e.op !== "resolve_thread" ? `${op} (${clean(e.detail)})` : op;
    return { e, ref: gitlabRef(e), what, result: `${what} ${GITLAB_RESULT[e.result] ?? ""}`.trim(), time: shortTime(e.ts_ms, now) };
  });
  const rows = view.filter((r) => (kind === "" || r.e.kind === kind) && (agent === "" || r.e.agent === agent) && has(q, r.ref, r.e.agent, r.result, r.time, GITLAB_KIND[r.e.kind]?.label ?? "其他"));
  // 數量：core 在清單截斷前計 (舊的 core 沒有時用清單)
  const counts = s.dash?.gitlab_counts ?? {
    issue: all.filter((e) => e.kind === "issue").length,
    mr: all.filter((e) => e.kind === "mr").length,
    push: all.filter((e) => e.kind === "push").length,
    pull: all.filter((e) => e.kind === "pull").length,
    other: all.filter((e) => !["issue", "mr", "push", "pull"].includes(e.kind)).length,
  };
  const polled = s.dash?.gitlab_polled_ms ?? null;
  return (
    <>
      <div className="ov-sum">
        {(["issue", "mr", "push", "pull"] as const).map((k) => (
          <span key={k}>
            <Ii name={GITLAB_KIND[k]!.icon} label={GITLAB_KIND[k]!.label} /> {GITLAB_KIND[k]!.label} <b className="num">{counts[k]}</b>
          </span>
        ))}
        {counts.other > 0 && (
          <span>
            其他 <b className="num">{counts.other}</b>
          </span>
        )}
        <span className="sp" />
        <span className="dim" title="oberon 最後一次呼叫 GitLab API (輪詢或代 agent 操作)">
          {polled === null ? "沒有 API 呼叫紀錄" : `API ${formatDuration(Math.max(0, (now - polled) / 1000))}前`}
        </span>
      </div>
      <ListBar q={q} setQ={setQ} label="搜尋 GitLab 操作" count={rows.length} total={all.length}>
        <Dropdown label="類型" value={kind} options={options("全部", uniq(all.map((e) => e.kind)), (k) => GITLAB_KIND[k]?.label ?? "其他")} onChange={setKind} />
        <Dropdown label="Agent" value={agent} options={options("全部", uniq(all.map((e) => e.agent)))} onChange={setAgent} />
      </ListBar>
      <div className={full ? "ov-scroll full" : "ov-scroll"}>
        <table className="mini ov-fit">
          <thead>
            <tr>
              <th className="col-time">時間</th>
              <th className="col-icon">類型</th>
              <th>專案</th>
              <th className="col-kind">Agent</th>
              <th className="ov-grow">結果</th>
            </tr>
          </thead>
          <tbody>
            {rows.map(({ e, ref, result, time }, i) => (
              <tr
                key={`${e.ts_ms}-${i}`}
                {...rowProps(s, {
                  kind: "row",
                  title: `${GITLAB_KIND[e.kind]?.label ?? "其他"} · ${GITLAB_OP[e.op] ?? e.op}`,
                  fields: [
                    ["時間", formatMs(e.ts_ms)],
                    ["類型", GITLAB_KIND[e.kind]?.label ?? "其他"],
                    ["操作", e.op],
                    ["專案", ref],
                    ["Agent", e.agent],
                    ["結果", GITLAB_RESULT[e.result] ?? e.result],
                    ...(e.detail ? ([["動作", e.detail]] as const) : []),
                    ...(e.reason ? ([["原因", e.reason]] as const) : []),
                  ],
                  to: "#/audit/host",
                })}
              >
                <td className="dim col-time" title={formatMs(e.ts_ms)}>
                  {time}
                </td>
                <td>
                  <Ii name={GITLAB_KIND[e.kind]?.icon ?? "doc"} label={GITLAB_KIND[e.kind]?.label ?? "其他"} />
                </td>
                <td className="mono nw" title={clean(ref)}>
                  <span className="ov-clip">
                    <Txt value={ref} />
                  </span>
                </td>
                <td>
                  <Open s={s} to={{ kind: "agent", name: e.agent }}>
                    <Txt value={e.agent} />
                  </Open>
                </td>
                <td className={e.result === "error" ? "c-bad ellipsis ov-grow" : e.result === "pending" ? "c-warn ellipsis ov-grow" : "dim ellipsis ov-grow"}>
                  {e.result === "error" && (
                    <>
                      <Tip tone="bad" text={e.reason ? clean(e.reason) : "被拒或失敗"} />{" "}
                    </>
                  )}
                  <Txt value={result} />
                </td>
              </tr>
            ))}
            {s.dash && rows.length === 0 && <EmptyRow cols={5} total={all.length} none={`${RANGE_LABEL[s.range]}內沒有 GitLab 操作`} />}
          </tbody>
        </table>
      </div>
    </>
  );
}

// ---------------------------------------------------------------- 網路

/** 密集直方圖 (淺灰藍；`bad` 為其中被拒的部分，紅) */
/** 密集直方圖 (淺灰藍；`bad` 為其中被拒的部分，紅色疊在上面)；`tip(i)` 為每格的 tooltip */
function Histogram({ all, bad, label, tip }: { all: readonly number[]; bad: readonly number[]; label: string; tip: (i: number) => string }) {
  const n = all.length;
  const max = Math.max(1, ...all);
  const w = 100 / Math.max(1, n);
  return (
    <div className="ov-bars">
      <svg className="ov-hist" viewBox="0 0 100 20" preserveAspectRatio="none" role="img" aria-label={label}>
        {all.map((v, i) => {
          if (v === 0) return null;
          const h = (v / max) * 19;
          const hb = ((bad[i] ?? 0) / max) * 19;
          return (
            <g key={i}>
              <rect className="c-data-f" x={i * w + w * 0.1} y={20 - h + hb} width={w * 0.8} height={h - hb} />
              {hb > 0 && <rect className="c-bad-f" x={i * w + w * 0.1} y={20 - h} width={w * 0.8} height={hb} />}
            </g>
          );
        })}
        <line className="ov-base" x1={0} y1={19.9} x2={100} y2={19.9} />
      </svg>
      <BarTips tips={all.map((_, i) => tip(i))} />
    </div>
  );
}

export function NetworkBody({ s, full }: { s: Shared; full: boolean }) {
  // 網站紀錄與摘要要啟動報表容器：只在開啟時讀一次，按重新讀取再讀
  const records = useApi<RecordPage>("/api/audit/records?kind=hosts&days=1&q=&agent=&page=1&size=100", HEAVY);
  const summary = useApi<AuditSummary>("/api/audit/summary?days=1", HEAVY);
  const network = useApi<NetworkEntry[]>("/api/settings/network", HEAVY);
  const [ask, setAsk] = useState<{ what: string; send: () => Promise<unknown>; warn?: boolean } | null>(null);
  const [q, setQ] = useState("");
  const [env, setEnv] = useState("");
  const [result, setResult] = useState("");
  const entries: AuditRecord[] = records.data?.entries ?? [];
  const all = useMemo(() => hostRows(entries, s.dash?.env_ips ?? []), [entries, s.dash]);
  const rows = all.filter((r) => (env === "" || r.environment === env) && (result === "" || (result === "blocked") === r.blocked) && has(q, r.name));
  const now = Date.now();
  const from = now - 86_400_000;
  const hist = useMemo(
    () => ({
      from,
      now,
      all: histogram(
        entries.map((e) => e.ts),
        from,
        now,
        48,
      ),
      bad: histogram(
        entries.filter((e) => e.outcome === "blocked").map((e) => e.ts),
        from,
        now,
        48,
      ),
    }),
    // 資料更新時才重算 (now 只影響右端)
    [entries],
  );
  // 一鍵允許用組內最新一筆，網域與顯示一樣用小寫
  const allow = (r: HostRow) => allowFor("hosts", { ...entries[r.last]!, name: entries[r.last]!.name.toLowerCase() }, { network: network.data, packages: null });
  const sum = summary.data;
  return (
    <>
      <div className="ov-sum">
        <span>
          允許 <b className="num">{sum ? compact(Math.max(0, sum.egress - sum.egress_blocked)) : "—"}</b>
        </span>
        <span>
          拒絕 <b className={sum && sum.egress_blocked > 0 ? "num c-bad" : "num"}>{sum ? compact(sum.egress_blocked) : "—"}</b>
        </span>
        <span>
          套件請求 <b className="num">{sum ? compact(sum.package_requests) : "—"}</b>
        </span>
        <span className="sp" />
        {records.error && <Tip tone="bad" text={`網站紀錄讀不到：${records.error}`} />}
        <button
          type="button"
          className="w-tb"
          aria-label="重新讀取網站紀錄"
          title="重新讀取 (要啟動報表容器，不自動更新)"
          onClick={() => {
            records.reload();
            summary.reload();
            network.reload();
          }}
        >
          <Icon name="refresh" size={14} />
        </button>
      </div>
      <LoadBar on={records.refreshing || records.loading} />
      <Histogram
        all={hist.all}
        bad={hist.bad}
        label="最近 24 小時的連線數 (最新 100 筆)"
        tip={(i) => `${shortTime(hist.from + i * 1_800_000, hist.now)} 起：允許 ${(hist.all[i] ?? 0) - (hist.bad[i] ?? 0)}、拒絕 ${hist.bad[i] ?? 0}`}
      />
      <ListBar q={q} setQ={setQ} label="搜尋網域" count={rows.length} total={all.length}>
        <Dropdown label="Environment" value={env} options={options("全部", uniq(all.map((r) => r.environment)))} onChange={setEnv} />
        <Dropdown
          label="結果"
          value={result}
          options={[
            { value: "", label: "全部" },
            { value: "blocked", label: "拒絕" },
            { value: "allowed", label: "允許" },
          ]}
          onChange={setResult}
        />
      </ListBar>
      <div className={full ? "ov-scroll full" : "ov-scroll"}>
        <table className="mini ov-fit">
          <thead>
            <tr>
              <th>網域</th>
              <th className="col-kind">Environment</th>
              <th className="num col-time">次數</th>
              <th className="col-time">結果</th>
              <th className="col-time" />
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => {
              const a = r.blocked ? allow(r) : null;
              return (
                <tr
                  key={`${r.name}|${r.environment}|${r.blocked}`}
                  {...rowProps(s, {
                    kind: "row",
                    title: r.name,
                    fields: [
                      ["網域", r.name],
                      ["Environment", r.environment || "—"],
                      ["次數", String(r.count)],
                      ["結果", r.blocked ? "拒絕" : "允許"],
                    ],
                    to: "#/audit/hosts",
                  })}
                >
                  <td className="mono ellipsis ov-grow" title={clean(r.name)}>
                    <Txt value={r.name} />
                  </td>
                  <td>
                    {r.environment === "" ? (
                      <span className="dim">—</span>
                    ) : (
                      <Open s={s} to={{ kind: "env", name: r.environment }}>
                        <Txt value={r.environment} />
                      </Open>
                    )}
                  </td>
                  <td className="num">{r.count}</td>
                  <td className={r.blocked ? "c-bad" : "dim"}>{r.blocked ? "拒絕" : "允許"}</td>
                  <td>
                    {a === "done" ? (
                      <span className="dim">已允許</span>
                    ) : a !== null && typeof a === "object" ? (
                      <Btn className="sm" disabled={s.action.busy} onClick={() => setAsk(a)}>
                        允許
                      </Btn>
                    ) : typeof a === "string" ? (
                      <Tip tone="info" text={`不能一鍵允許：${a}`} />
                    ) : null}
                  </td>
                </tr>
              );
            })}
            {records.data && rows.length === 0 && <EmptyRow cols={5} total={all.length} none="沒有網站紀錄" />}
          </tbody>
        </table>
      </div>
      <Confirm
        // 仿冒的網域：警示放最上面 (紅框)，問句與影響範圍在下面
        message={ask === null ? null : ask.warn ? IDN_WARNING : ask.what}
        danger={ask?.warn ?? false}
        notes={ask === null ? [] : [...(ask.warn ? [ask.what.replace(IDN_WARNING, "")] : []), "加入後所有 Environment 都能連線，並寫一筆稽核。"]}
        title="加入網路白名單"
        confirmLabel="允許"
        onCancel={() => setAsk(null)}
        onConfirm={() => {
          const a = ask!;
          setAsk(null);
          void s.action.run(a.send, "已加入白名單").then(() => network.reload());
        }}
      />
    </>
  );
}

// ---------------------------------------------------------------- Logs

const LOG_SOURCES: readonly LogSource[] = ["egress", "portia", "miranda", "oberon", "titania", "agent", "auto", "daemon"];

/** 各服務的 log：選「全部」時每個服務各取一次 (服務數固定，hook 的數量不變)；讀不到的服務另外回傳 */
function useLogs(source: LogSource | "", lines: number): { rows: { svc: LogSource; e: LogEntry }[]; failed: string[] } {
  const url = (x: LogSource) => (source === "" || source === x ? `/api/logs?service=${x}&lines=${lines}` : null);
  const all = [
    useApi<LogView>(url("egress"), POLL),
    useApi<LogView>(url("portia"), POLL),
    useApi<LogView>(url("miranda"), POLL),
    useApi<LogView>(url("oberon"), POLL),
    useApi<LogView>(url("titania"), POLL),
    useApi<LogView>(url("agent"), POLL),
    useApi<LogView>(url("auto"), POLL),
    useApi<LogView>(url("daemon"), POLL),
  ];
  return {
    rows: mergeLogs(LOG_SOURCES.map((svc, i) => ({ svc, entries: all[i]!.data?.entries ?? [] }))),
    // 只算目前選的服務 (沒在讀的服務留著舊的錯誤不算)
    failed: LOG_SOURCES.filter((svc, i) => (source === "" || source === svc) && all[i]!.error),
  };
}

export function LogsBody({ s, full }: { s: Shared; full: boolean }) {
  const [source, setSource] = useState<LogSource | "">("");
  const { rows: entries, failed } = useLogs(source, full ? 500 : 100);
  const [q, setQ] = useState("");
  const [level, setLevel] = useState<LogLevel | "">("");
  const rows = entries.map(({ svc, e }) => ({ ...e, svc, level: logLevel(e.message) })).filter((e) => (level === "" || e.level === level) && has(q, e.message, e.svc));
  return (
    <>
      <ListBar q={q} setQ={setQ} label="搜尋 log" count={rows.length} total={entries.length} error={failed.length > 0 ? `讀不到 log：${failed.join("、")}` : null}>
        <Dropdown label="服務" value={source} options={options("全部", [...LOG_SOURCES])} onChange={setSource} />
        <Dropdown
          label="等級"
          value={level}
          options={[
            { value: "", label: "全部" },
            { value: "error", label: "error" },
            { value: "warn", label: "warn" },
            { value: "info", label: "info" },
          ]}
          onChange={setLevel}
        />
      </ListBar>
      <div className={full ? "ov-scroll full" : "ov-scroll"}>
        <table className="mini mono ov-fit">
          <thead>
            <tr>
              <th className="col-time">時間</th>
              <th>服務</th>
              <th className="col-time">等級</th>
              <th>訊息</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((e, i) => (
              <tr
                key={i}
                {...rowProps(s, {
                  kind: "row",
                  title: `${e.svc} log`,
                  fields: [
                    ["時間", e.ts_ms === null ? "—" : formatMs(e.ts_ms)],
                    ["服務", e.svc],
                    ["來源", e.source],
                    ["等級", e.level],
                    ["訊息", e.message],
                  ],
                  to: "#/system",
                })}
              >
                <td className="dim col-time">{e.ts_ms === null ? "—" : shortTime(e.ts_ms, Date.now(), true)}</td>
                <td>{e.svc}</td>
                <td className={e.level === "error" ? "c-bad" : e.level === "warn" ? "c-warn" : "dim"}>{e.level}</td>
                <td className={full ? "ov-wrap ov-grow" : "ellipsis ov-grow"} title={full ? undefined : clean(e.message)}>
                  <Txt value={e.message} />
                </td>
              </tr>
            ))}
            {rows.length === 0 && <EmptyRow cols={4} total={entries.length} none="沒有 log" />}
          </tbody>
        </table>
      </div>
    </>
  );
}

// ---------------------------------------------------------------- 預設隱藏的 widget

/** 配額的一列 (widget 與頂端列共用)：細條與百分比，滑過看重置時間 */
/** 配額的重置時刻 (`HH:mm`，其他天加日期) */
const resetAt = (w: { resets_at: number } | null) => (w ? shortTime(w.resets_at * 1000) : "—");

export function QuotaRow({ label, w, nowS, o }: { label: string; w: { used: number; resets_at: number } | null; nowS: number; o: Options }) {
  const v = w?.used ?? null;
  // 門檻與系統 widget 相同 (齒輪的設定)；一般為淺灰藍
  const tone = toneAt(v, o);
  const tip = w ? `${label}已用 ${v}%，${resetAt(w)} 重置 (${quotaLabel(w, nowS)}；agent 回報，僅供參考)` : `${label}：沒有回報`;
  return (
    <span className={`ov-q tip ch-${tone}`} tabIndex={0} role="img" aria-label={tip} data-tip={tip}>
      <span className="ov-q-l">{label}</span>
      <svg className="ov-q-m" viewBox="0 0 100 6" preserveAspectRatio="none" aria-hidden="true">
        <rect className="ch-track" x={0} y={0} width={100} height={6} rx={1.5} />
        {v !== null && v > 0 && <rect className="ch-fill" x={0} y={0} width={v} height={6} rx={1.5} />}
      </svg>
      <b className={tone === "bad" ? "num c-bad" : tone === "warn" ? "num c-warn" : "num"}>{v === null ? "—" : `${v}%`}</b>
    </span>
  );
}

export function QuotaBody({ s }: { s: Shared }) {
  const q = s.quota;
  const nowS = Math.floor(Date.now() / 1000);
  if (q && !q.five_hour && !q.seven_day) return <p className="dim">還沒有回報</p>;
  return (
    <div className="ov-qg">
      <QuotaRow label="5 小時" w={q?.five_hour ?? null} nowS={nowS} o={s.layout.opts} />
      <span className="dim tip" tabIndex={0} data-tip={quotaLabel(q?.five_hour ?? null, nowS)}>
        {resetAt(q?.five_hour ?? null)} 重置
      </span>
      <QuotaRow label="每週" w={q?.seven_day ?? null} nowS={nowS} o={s.layout.opts} />
      <span className="dim tip" tabIndex={0} data-tip={quotaLabel(q?.seven_day ?? null, nowS)}>
        {resetAt(q?.seven_day ?? null)} 重置
      </span>
    </div>
  );
}

export function EnvsBody({ s, full }: { s: Shared; full: boolean }) {
  const envs = useApi<EnvironmentView[]>("/api/environments", POLL);
  const list = envs.data ?? [];
  const cpus = s.sys?.cpus ?? 0;
  const containers = s.sys?.containers ?? [];
  const maxMem = Math.max(1, ...containers.map((c) => c.mem_used ?? 0));
  if (envs.error) return <Tip tone="bad" text={`讀不到 Environment：${envs.error}`} />;
  if (envs.data && list.length === 0) return <p className="dim">沒有 Environment</p>;
  return (
    <div className={full ? "ov-scroll full" : undefined}>
      <table className="mini ov-fit">
        <thead>
          <tr>
            <th className="ov-grow">名稱</th>
            <th>Agent</th>
            <th>CPU</th>
            <th>RAM</th>
            <th className="num">Swap</th>
          </tr>
        </thead>
        <tbody>
          {list.map((e) => {
            const c = containers.find((x) => x.name === envService(e.name));
            // 與側邊欄相同的來源 (總覽的 Agent)
            const agents = (s.overview?.agents ?? []).filter((a) => a.environment === e.name).map((a) => a.name);
            const cpu = cpus > 0 && c?.cpu_x10 != null ? c.cpu_x10 / (cpus * 10) : null;
            return (
              <tr key={e.name} {...rowProps(s, { kind: "env", name: e.name })}>
                <td className="ov-grow">
                  <span className="ov-state" title={e.container}>
                    <Dot tone={e.container === "running" ? "ok" : "off"} />
                    <span className="sr-only">{e.container}</span>
                  </span>
                  <Open s={s} to={{ kind: "env", name: e.name }}>
                    <Txt value={e.name} />
                  </Open>
                  {e.container !== "running" && e.container !== "stopped" && (
                    <>
                      {" "}
                      <Tip tone="info" text={`容器的狀態：${clean(e.container)}`} />
                    </>
                  )}
                </td>
                <td className="dim ellipsis">
                  <Txt value={agents.join("、") || "—"} />
                </td>
                <td className="ov-barcell">
                  <MiniBar value={cpu ?? 0} max={100} />
                  <span className="num">{cpu === null ? "—" : `${Math.round(cpu)}%`}</span>
                </td>
                <td className="ov-barcell">
                  <MiniBar value={c?.mem_used ?? 0} max={maxMem} />
                  <span className="num">{c?.mem_used == null ? "—" : formatBytes(c.mem_used)}</span>
                </td>
                <td className="num">{c?.swap_used == null ? "—" : formatBytes(c.swap_used)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

/** Portia (套件)：最近 24 小時的請求與拒絕 (稽核摘要，要啟動報表容器，只在開啟時讀一次)、學習模式待勾選 */
export function PortiaBody() {
  const summary = useApi<AuditSummary>("/api/audit/summary?days=1", HEAVY);
  const learn = useApi<LearnView>("/api/learn", POLL);
  const sum = summary.data;
  return (
    <div className="ov-sum">
      <span>
        請求 <b className="num">{sum ? compact(sum.package_requests) : "—"}</b>
      </span>
      <span>
        拒絕 <b className={sum && sum.package_denied > 0 ? "num c-bad" : "num"}>{sum ? compact(sum.package_denied) : "—"}</b>
      </span>
      {learn.data?.state === "review" && (
        <a href="#/settings/packages">
          待勾選 <Tip text="套件學習已結束，到設定勾選要加入白名單的套件" />
        </a>
      )}
      <span className="sp" />
      <button type="button" className="w-tb" aria-label="重新讀取套件摘要" title="重新讀取 (要啟動報表容器，不自動更新)" onClick={() => summary.reload()}>
        <Icon name="refresh" size={14} />
      </button>
    </div>
  );
}

export function ForwardBody({ s }: { s: Shared }) {
  const f = useApi<ForwardView[]>("/api/forwards", POLL);
  const list = f.data ?? [];
  const now = Date.now();
  if (f.error) return <Tip tone="bad" text={`讀不到轉送：${f.error}`} />;
  if (f.data && list.length === 0) return <p className="dim">沒有轉送</p>;
  return (
    <ul className="ov-list">
      {list.map((x) => (
        <li key={`${x.environment}-${x.port}`}>
          <Open s={s} to={{ kind: "env", name: x.environment }}>
            <Txt value={x.environment} />
          </Open>
          <span className="mono">
            :{x.port} → 127.0.0.1:{x.port}
          </span>
          {!x.active && <Tip text="沒有在轉送：容器沒在執行或 port 被占用 (每 30 秒重試)" />}
          <span className="sp" />
          <span className="dim" title={x.until_ms === null ? undefined : formatMs(x.until_ms)}>
            {x.permanent ? "永久" : x.until_ms === null ? "" : `剩 ${formatDuration(Math.max(0, (x.until_ms - now) / 1000))}`}
          </span>
        </li>
      ))}
    </ul>
  );
}

/** 主機稽核：最近的事件 (widget 為總覽的最近 8 筆；側邊欄為最近 1 天 50 筆)，可搜尋、依事件篩選 */
export function AuditBody({ s, full }: { s: Shared; full: boolean }) {
  const host = useApi<AuditPage>(full ? "/api/audit/host?days=1&q=&category=main&origin=all&event=&page=1&size=50" : null, POLL);
  const [q, setQ] = useState("");
  const [event, setEvent] = useState("");
  const all = full ? (host.data?.entries ?? []) : (s.overview?.events ?? []).slice(0, 8);
  const now = Date.now();
  const view = all.map((e) => ({ e, time: parseIso(e.ts) }));
  const rows = view.filter(({ e }) => (event === "" || e.event === event) && has(q, e.event, e.summary));
  if (full && host.error) return <Tip tone="bad" text={`讀不到主機稽核：${host.error}`} />;
  if (full && !host.data) return <span className="skel skel-line" aria-hidden="true" />;
  return (
    <>
      <ListBar q={q} setQ={setQ} label="搜尋稽核" count={rows.length} total={all.length}>
        <Dropdown label="事件" value={event} options={options("全部", uniq(all.map((e) => e.event)))} onChange={setEvent} />
      </ListBar>
      <div className={full ? "ov-scroll full" : "ov-scroll"}>
        <table className="mini mono ov-fit">
          <thead>
            <tr>
              <th className="col-time">時間</th>
              <th>事件</th>
              <th className="ov-grow">內容</th>
            </tr>
          </thead>
          <tbody>
            {rows.map(({ e, time }, i) => (
              <tr
                key={`${e.ts}-${i}`}
                {...rowProps(s, {
                  kind: "row",
                  title: e.event,
                  fields: [
                    ["時間", time === null ? e.ts : formatMs(time)],
                    ["事件", e.event],
                    ["內容", e.summary],
                  ],
                  to: "#/audit/host",
                })}
              >
                <td className="dim col-time">{time === null ? formatClock(e.ts) : shortTime(time, now)}</td>
                <td>
                  <Txt value={e.event} />
                </td>
                <td className={full ? "dim ov-wrap ov-grow" : "dim ellipsis ov-grow"}>
                  <Txt value={e.summary} />
                </td>
              </tr>
            ))}
            {rows.length === 0 && <EmptyRow cols={3} total={all.length} none="沒有事件" />}
          </tbody>
        </table>
      </div>
    </>
  );
}

// ---------------------------------------------------------------- 側邊欄：Agent、Environment

/** Agent 的摘要 (側邊欄)：狀態、設定、範圍內的活動；更詳細的在 Agent 頁 */
export function AgentBlade({ s, name }: { s: Shared; name: string }) {
  const a = s.overview?.agents.find((x) => x.name === name);
  const m = s.dash?.agent_meta.find((x) => x.name === name);
  const act = s.dash?.agents.find((x) => x.name === name);
  const use = s.usage?.agents.find((x) => x.name === name);
  if (!a) return <p className="dim">沒有這個 Agent 的資料</p>;
  const auto = a.auto_until_ms !== null && a.auto_until_ms > Date.now();
  const tasks = s.board.tickets.filter((t) => t.agent === name);
  const ticketState = (t: (typeof tasks)[number]) => (t.stuck ? "卡住" : t.approvals.length > 0 ? "待核准" : t.wait ? "等待中" : "處理中");
  const guide = (s.dash?.guidance ?? []).find((g) => g.to === name);
  return (
    <>
      {(
        <section className="ov-bsec">
          <h3 className="ov-h3">
            活動 ({RANGE_LABEL[s.range]})
            <span className="ov-lgs" aria-label="圖例">
              <span>
                <i className="sq c-data-b" aria-hidden="true" />
                有活動
              </span>
              <span>
                <i className="sq c-warn-b" aria-hidden="true" />
                等待核准
              </span>
              <span>
                <i className="sq c-bad-b" aria-hidden="true" />
                tool 失敗
              </span>
            </span>
          </h3>
          {/* 範圍內沒有活動也畫空的活動條 */}
          <Strip a={act ?? { name, run_ms: 0, done: 0, failed: 0, tools: 0, tool_failures: 0, input_tokens: 0, output_tokens: 0, strip: [] }} label={`${clean(name)} 的活動`} />
          <div className="ov-axis dim">
            <span>{RANGE_LABEL[s.range]}前</span>
            <span>現在</span>
          </div>
        </section>
      )}
      <dl className="ov-dl">
        <dt>狀態</dt>
        <dd>
          <Dot tone={agentLabel(a.state).tone}>{agentLabel(a.state).text}</Dot>
        </dd>
        <dt>Environment</dt>
        <dd>
          <Open s={s} to={{ kind: "env", name: a.environment }}>
            <Txt value={a.environment} />
          </Open>
        </dd>
        <dt>模型</dt>
        <dd>{m?.model ? clean(m.model) : "預設"}</dd>
        <dt>Auto</dt>
        <dd>{auto ? `開啟中，到 ${shortTime(a.auto_until_ms!)}，並行 ${a.sessions}/${m?.concurrency ?? 1}` : `未開啟 (並行上限 ${m?.concurrency ?? 1})`}</dd>
        <dt>session</dt>
        <dd className="num">{a.sessions}</dd>
        <dt>目前的任務</dt>
        <dd>
          {tasks.length === 0 ? (
            "—"
          ) : (
            <ul className="ov-tasks">
              {tasks.map((t) => (
                <li key={t.key}>
                  <span className={t.stuck ? "c-bad" : t.approvals.length > 0 ? "c-warn" : "dim"}>{ticketState(t)}</span>{" "}
                  {t.taskId === null ? (
                    <Txt value={t.title ?? ""} />
                  ) : (
                    <a href={`#/?task=${t.taskId}`}>
                      #{t.taskId} {t.title ? <Txt value={t.title} /> : null}
                    </a>
                  )}
                </li>
              ))}
            </ul>
          )}
        </dd>
        <dt>CPU · RAM</dt>
        <dd className="num">{use ? `${formatCpu(use.cpu_x10, s.sys?.cpus)} · ${formatBytes(use.mem)}` : "—"}</dd>
        <dt>repo</dt>
        <dd className="num">{m?.repos ?? 0}</dd>
      </dl>
      <h3 className="ov-h3">{RANGE_LABEL[s.range]}內</h3>
      <dl className="ov-dl">
        <dt>執行時間</dt>
        <dd className="num">{formatDuration((act?.run_ms ?? 0) / 1000)}</dd>
        <dt>任務</dt>
        <dd className="num">
          完成 {act?.done ?? 0}、失敗 {act?.failed ?? 0}
        </dd>
        <dt>tool</dt>
        <dd className="num">
          {act?.tools ?? 0} 次、失敗 {act?.tool_failures ?? 0}
        </dd>
        <dt>token</dt>
        <dd className="num">
          {compact(act?.input_tokens ?? 0)} / {compact(act?.output_tokens ?? 0)}
        </dd>
      </dl>
      {guide && (
        <>
          <h3 className="ov-h3">Supervisor</h3>
          <p>
            <Open s={s} to={{ kind: "agent", name: guide.from }}>
              <b>
                <Txt value={guide.from} />
              </b>
            </Open>
            <span className="dim"> {shortTime(guide.created_ms)} </span>
            {!guide.delivered && (
              <>
                <Tip tone="info" text="還沒送達" />{" "}
              </>
            )}
            <Txt value={guide.text} />
          </p>
        </>
      )}
      {a.configured && (
        <p>
          <a className="btn" href={`#/agents/${encodeURIComponent(name)}`}>
            開啟 Agent 頁 <Icon name="next" size={12} />
          </a>
        </p>
      )}
    </>
  );
}

/** 頂端列的一個狀態 (側邊欄)：該狀態的任務；點任務在任務面板開啟 */
export function StatusBlade({ s, k }: { s: Shared; k: "waiting" | "running" | "approvals" | "done" | "failed" }) {
  const tickets = s.board.tickets.filter((t) =>
    k === "waiting" ? t.wait && t.approvals.length === 0 && !t.stuck : k === "approvals" ? t.approvals.length > 0 : k === "running" ? !t.wait && t.approvals.length === 0 && !t.stuck : false,
  );
  const done = s.board.done.filter((d) => (k === "done" ? !d.failed : k === "failed" ? d.failed : false));
  const empty = tickets.length === 0 && done.length === 0;
  const task = (id: number | null, title: string | null) =>
    id === null ? (
      <Txt value={title ?? "—"} />
    ) : (
      <a href={`#/?task=${id}`}>
        #{id} {title ? <Txt value={title} /> : null}
      </a>
    );
  return (
    <>
      {empty && <p className="dim">沒有任務</p>}
      <ul className="ov-tasks">
        {tickets.map((t) => (
          <li key={t.key}>
            {task(t.taskId, t.title)} <span className="dim">{t.agent === null ? "未分派" : clean(t.agent)}</span>
            {t.stuck && (
              <>
                {" "}
                <Tip tone="bad" text="卡住：任務 claim 中，但這個 Agent 沒有執行中的 session" />
              </>
            )}
          </li>
        ))}
        {done.map((d) => (
          <li key={`${d.run.task_id}-${d.run.started_ms}`}>
            {task(d.run.task_id, d.run.task_title)} <span className="dim">{clean(d.run.agent)} · {ago(d.ago)}</span>
          </li>
        ))}
      </ul>
      {(k === "done" || k === "failed") && (
        <p className="dim ov-note">
          最近 12 筆 <Tip tone="info" text={`最近結束的 12 筆；數字為${RANGE_LABEL[s.range]}內的合計`} />
        </p>
      )}
    </>
  );
}

/** Environment 的摘要 (側邊欄)：容器、其中的 Agent 與用量 */
export function EnvBlade({ s, name }: { s: Shared; name: string }) {
  const c = s.sys?.containers.find((x) => x.name === (name === "default" ? "agent" : `agent-env-${name}`));
  const agents = (s.overview?.agents ?? []).filter((a) => a.environment === name);
  const lock = s.dash?.decoys?.find((d) => d.environment === name);
  return (
    <>
      <dl className="ov-dl">
        <dt>容器</dt>
        <dd>{lock ? <span className="c-bad">誘餌檔被碰到，已停止並鎖住</span> : c ? <Dot tone={c.state === "running" ? "ok" : "off"}>{clean(c.state)}</Dot> : "未建立"}</dd>
        <dt>CPU</dt>
        <dd className="num">{c ? formatCpu(c.cpu_x10, s.sys?.cpus) : "—"}</dd>
        <dt>RAM</dt>
        <dd className="num">{c?.mem_used != null ? `${formatBytes(c.mem_used)}${c.mem_limit ? ` / ${formatBytes(c.mem_limit)}` : ""}` : "—"}</dd>
        <dt>固定 IP</dt>
        <dd className="mono">{s.dash?.env_ips.find((e) => e.environment === name)?.ip ?? "—"}</dd>
      </dl>
      <h3 className="ov-h3">Agent</h3>
      {agents.length === 0 ? (
        <p className="dim">沒有 Agent</p>
      ) : (
        <ul className="ov-list">
          {agents.map((a) => (
            <li key={a.name}>
              <Dot tone={agentLabel(a.state).tone}>
                <Open s={s} to={{ kind: "agent", name: a.name }}>
                  <Txt value={a.name} />
                </Open>
              </Dot>
              <span className="sp" />
              <span className="dim">{agentLabel(a.state).text}</span>
            </li>
          ))}
        </ul>
      )}
      <p>
        <a className="btn" href={`#/environments/${encodeURIComponent(name)}`}>
          開啟 Environment 頁 <Icon name="next" size={12} />
        </a>
      </p>
    </>
  );
}

/** 清單一列的詳細 (側邊欄) */
export function RowBlade({ fields }: { fields: readonly (readonly [string, string])[] }) {
  return (
    <dl className="ov-dl">
      {fields.map(([k, v]) => [
        <dt key={`k-${k}`}>{k}</dt>,
        <dd key={`v-${k}`} className="ov-wrap">
          <Txt value={v} />
        </dd>,
      ])}
    </dl>
  );
}

/** 系統 widget 標題右側的狀態：有服務停止或用量超過門檻時才顯示 */
export function SystemAside({ s }: { s: Shared }) {
  const sys = s.sys;
  const services = s.overview?.status.services ?? [];
  if (!sys || services.length === 0) return null;
  // 與長條相同的百分比 (整台；含容器以外)
  const p = systemPercents(sys);
  const h = systemHealth(
    services.filter((x) => x.state === "stopped").length,
    [p.cpu, p.ram, p.swap, p.disk, p.wsDisk],
    s.layout.opts,
  );
  return h.tone === "ok" ? null : <Tip tone={h.tone} text={h.text} />;
}
