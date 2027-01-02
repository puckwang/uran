// 頂列 (固定深色) + 可收合的左側導覽 + 主內容。
// 左側導覽：上面為總覽、全部對話、任務、GitLab，下面為無限捲動的對話清單 (NavChats)。
// 頂列右側：任務的狀態 (等待中、處理中、今天完成、今天失敗；窄螢幕併成一顆)、待辦、配額 (兩個圓餅圖)、主題、使用者選單 (設定、系統、稽核紀錄)；下緣為請求進度條。
// 窄螢幕 (≤ 720px)：導覽預設隱藏，☰ 開成蓋在內容上的抽屜，點連結、背景或 Esc 關閉。

import { useHref, hostKey, HostScope, ONLY_HERE, useMerged, usePick, useRemotes, useJoined, joinChats, useHost, type HostName } from "../lib/hosts";
import { useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { activeRequests, subscribeActivity } from "../api/client";
import type { AgentView, AutoStatusView, ChatList, Overview, PendingItem, QuotaView, ConfirmationView, CommentReviewView } from "../api/types";
import { TaskPhases, taskPhases } from "../lib/taskPhase";
import { autoCounts, sumCounts, type Counts } from "../lib/board";
import { DEFAULT_OPTIONS, liveQuota, loadLayout, quotaLabel, toneAt, type Options } from "../lib/dashboard";
import { shortTime } from "../lib/format";
import { GITLAB_QUERY } from "../lib/gitlab";
import { navPage, type Page, type Route } from "../lib/router";
import { compactLabel, inboxLink, sideApprovalsOpen, stateLabel, stateLink, TOP_STATES, type TopState } from "../lib/topbar";
import { useAgentNotices, usePendingAlerts } from "../lib/notify";
import { pageTitle, useDetail } from "../lib/pageTitle";
import { confirmWidth, loadNavCollapsed, navWidth, saveNavCollapsed } from "../lib/prefs";
import type { Hit } from "../lib/search";
import { clean } from "../lib/text";
import { THEMES, useTheme, type Theme } from "../lib/theme";
import { useConnection } from "../lib/stream";
import { unsavedCount } from "../lib/unsaved";
import { useApi } from "../lib/useApi";
import { PAGE_FEATURE, useFeatures } from "../lib/features";
import { trackVisualViewport, useCover, useNarrow } from "../lib/viewport";
import { AgentLooks } from "./AgentAvatar";
import { agentLook, type AgentLook } from "../lib/agentColor";
import { HostStatus } from "./HostStatus";
import { PickRouteProvider } from "./HostBar";
import { useFarFeature } from "./FeatureGate";
import { useAlerts } from "./Alerts";
import { ArtifactModals } from "./ArtifactModal";
import { ConfirmPanel } from "./ConfirmPanel";
import { FileDialogs } from "./FilePanel";
import { ReviewModal } from "./ReviewModal";
import { openGroups, Reviews } from "../lib/reviews";
import { mustChoose, useDbPair } from "../lib/dbPair";
import { openMemories, useMemories } from "../lib/memories";
import { byHost, useRestored } from "../lib/restored";
import { askingChats, inboxCounts, inboxLabel, todo, type KindCounts } from "../lib/inbox";
import { useArtifacts, waitingArtifacts } from "../lib/openArtifact";
import { closeConfirmations, Confirmations, countOpen, useConfirmPanel } from "../lib/confirmations";
import { Icon, type IconName } from "./Icon";
import { Menu } from "./Menu";
import { NavChats } from "./NavChats";
import { Search, SEARCH_KEY } from "./Search";
import { POLL, useOverview } from "./OverviewContext";
import { Splitter } from "./Splitter";
import { StaleBar } from "./StaleBar";
import { Confirm, Spinner } from "./ui";

/** 導覽與待追認最多多寬 (同 CSS 的 --nav-now、--cf-now) */
const navRoom = (wrap: HTMLElement) => {
  const confirm = wrap.classList.contains("cf-on") ? wrap.querySelector(".cf") : null;
  // 內容留 640px (對話才放得下右分割)；待追認開著時留 400px
  const rest = confirm ? confirm.clientWidth + 1 + 400 : 640;
  return Math.min(navWidth.range.max, Math.max(navWidth.range.min, wrap.clientWidth - rest));
};
const confirmRoom = (wrap: HTMLElement) => Math.max(confirmWidth.range.min, Math.floor(wrap.clientWidth * 0.34));

type NavItem = { page: Page; to: Route; icon: IconName; label: string };

/** 屬於某個功能的 (PAGE_FEATURE) 只在開著時顯示 */
const NAV: NavItem[] = [
  { page: "overview", to: { page: "overview" }, icon: "home", label: "總覽" },
  { page: "newChat", to: { page: "newChat", agent: null }, icon: "add", label: "新增對話" },
  { page: "lobby", to: { page: "lobby" }, icon: "lobby", label: "大廳" },
  { page: "chats", to: { page: "chats", id: null }, icon: "chat", label: "全部對話" },
  { page: "tasks", to: { page: "tasks", id: null }, icon: "list", label: "任務" },
  { page: "flows", to: { page: "flows", open: null }, icon: "flow", label: "流程" },
  { page: "schedules", to: { page: "schedules" }, icon: "clock", label: "排程" },
  { page: "artifacts", to: { page: "artifacts" }, icon: "palette", label: "Artifacts" },
  { page: "gitlab", to: { page: "gitlab", query: GITLAB_QUERY }, icon: "gitlab", label: "GitLab" },
];
/** 使用者選單裡的頁面 */
const USER_PAGES: NavItem[] = [
  { page: "audit", to: { page: "audit", tab: "summary", q: "" }, icon: "doc", label: "稽核紀錄" },
  { page: "usage", to: { page: "usage" }, icon: "chart", label: "用量分析" },
  { page: "system", to: { page: "system" }, icon: "server", label: "系統" },
  { page: "settings", to: { page: "settings", section: "general" }, icon: "gear", label: "設定" },
];

/** 只在搜尋列出的頁面：頂列的待辦，設定選單裡的 Agent 與環境 */
const INBOX: NavItem = { page: "approvals", to: { page: "approvals" }, icon: "bell", label: "待辦" };
const MANAGE: NavItem[] = [
  { page: "agents", to: { page: "agents" }, icon: "bot", label: "管理 Agent" },
  { page: "environments", to: { page: "environments" }, icon: "box", label: "管理環境" },
];

/** 頁面名稱 (分頁標題、待核准通知用) */
export const PAGE_NAMES: Partial<Record<Page, string>> = {
  overview: "總覽",
  newChat: "新增對話",
  lobby: "大廳",
  chats: "對話",
  tasks: "任務",
  flows: "流程",
  schedules: "排程",
  artifacts: "Artifacts",
  gitlab: "GitLab",
  approvals: "待辦",
  settings: "設定",
  claudeFile: "設定",
  agents: "管理 Agent",
  agent: "Agent",
  environments: "管理環境",
  environment: "環境",
  system: "系統",
  usage: "用量分析",
  audit: "稽核紀錄",
};

/**
 * 頂列的配額用量：5 小時與 7 天 (agent 回報；沒有回報時不顯示)。色調的門檻同總覽 (齒輪的設定)，tone 依較高的一個；
 * tip 為 hover 顯示的 5h、7d、已用與重置時間
 */
export function quotaText(q: QuotaView | null | undefined, nowS: number, o: Pick<Options, "warn" | "bad"> = DEFAULT_OPTIONS): { text: string; tip: string; tone: Tone3 } | null {
  const five = liveQuota(q?.five_hour, nowS);
  const week = liveQuota(q?.seven_day, nowS);
  if (!five && !week) return null;
  const max = Math.max(five?.used ?? 0, week?.used ?? 0);
  const parts = [five ? `5h ${five.used}%` : "", week ? `7d ${week.used}%` : ""].filter(Boolean);
  const line = (label: string, w: { used: number; resets_at: number }) => `${label}：已用 ${w.used}%，${quotaLabel(w, nowS)} (${shortTime(w.resets_at * 1000, nowS * 1000)})`;
  const tips = [five ? line("5h", five) : "", week ? line("7d", week) : ""].filter(Boolean);
  return { text: parts.join(" · "), tip: `${tips.join("\n")}\n訂閱配額，agent 回報`, tone: toneAt(max, o) };
}

type Tone3 = "ok" | "warn" | "bad";

/** 一個配額窗口的圓餅圖：中間為百分比，顏色為級數 (窗口與重置時間在 hover 的提示) */
function Donut({ used, o }: { used: number; o: Pick<Options, "warn" | "bad"> }) {
  const pct = Math.max(0, Math.min(100, Math.round(used)));
  const r = 13;
  const c = 2 * Math.PI * r;
  return (
    <span className={`donut ${toneAt(pct, o)}`}>
      <svg width="32" height="32" viewBox="0 0 32 32" aria-hidden="true" focusable="false">
        <circle className="donut-bg" cx="16" cy="16" r={r} />
        <circle className="donut-fg" cx="16" cy="16" r={r} strokeDasharray={`${(c * pct) / 100} ${c}`} transform="rotate(-90 16 16)" />
        <text x="16" y="16" textAnchor="middle" dominantBaseline="central">
          {pct}
          <tspan className="donut-pc">%</tspan>
        </text>
      </svg>
    </span>
  );
}

/** 頂列的配額：5h、7d 各一個圓餅圖，大小同旁邊的圖示按鈕，各自有 hover 提示 (quotaText 的對應行) */
function Quota() {
  const href = useHref();
  const q = useApi<QuotaView>("/api/quota", POLL).data;
  const nowS = Math.floor(Date.now() / 1000);
  const o = loadLayout().opts;
  const v = quotaText(q, nowS, o);
  if (!v) return null;
  const wins = [
    { key: "5h", w: liveQuota(q?.five_hour, nowS) },
    { key: "7d", w: liveQuota(q?.seven_day, nowS) },
  ];
  const lines = v.tip.split("\n");
  const host = useHost();
  const note = `${lines[lines.length - 1]}${host === null ? "" : `\n${host} 的`}`;
  return (
    <>
      {wins.map(({ key, w }) =>
        w ? (
          <a key={key} className="hdr-btn hdr-quota tip tipl" href={href({ page: "overview" })} data-tip={`${lines.find((l) => l.startsWith(`${key}：`)) ?? ""}\n${note}`} aria-label={`訂閱配額 ${key} ${w.used}%`}>
            <Donut used={w.used} o={o} />
          </a>
        ) : null,
      )}
    </>
  );
}

/** 一個狀態的數字 (超過 99 寫 99+) */
const num = (n: number) => (n > 99 ? "99+" : String(n));

/** 一個狀態的按鈕：圓點、名稱、數字 */
function StateLink({ s, n }: { s: TopState; n: number }) {
  return (
    <a
      className={n === 0 ? "hdr-st zero" : "hdr-st"}
      href={stateLink(s.key)}
      aria-label={stateLabel(s, n)}
      title={s.label}
    >
      <i className={`bd-dot ${s.tone}`} aria-hidden="true" />
      <span className="hdr-st-l">{s.short}</span>
      <span className="num">{num(n)}</span>
    </a>
  );
}

/** 頂列右側的狀態：寬螢幕四個按鈕，窄螢幕併成一顆 (處理中的數量，點了展開選單) */
function States({ counts, narrow }: { counts: Counts; narrow: boolean }) {
  if (narrow) {
    return (
      <Menu
        label={compactLabel(counts)}
        title="狀態"
        buttonClass="hdr-st hdr-st-all"
        button={
          <>
            <i className="bd-dot run" aria-hidden="true" />
            <span className="num">{num(counts.running)}</span>
          </>
        }
      >
        {({ close }) =>
          TOP_STATES.map((s) => (
            <a key={s.key} role="menuitem" className="menu-item" href={stateLink(s.key)} onClick={() => close(false)}>
              <i className={`bd-dot ${s.tone}`} aria-hidden="true" />
              {s.label}
              <span className="sp" />
              <b className="num">{counts[s.key]}</b>
            </a>
          ))
        }
      </Menu>
    );
  }
  return (
    <ul className="hdr-sts" aria-label="狀態">
      {TOP_STATES.map((s) => (
        <li key={s.key}>
          <StateLink s={s} n={counts[s.key]} />
        </li>
      ))}
    </ul>
  );
}

/** 待辦：有要審核的時醒目；只有提問或通知時不寫數字，以圓點表示 */
function InboxLink({ counts, link, on }: { counts: KindCounts; link: string; on: boolean }) {
  const n = todo(counts);
  const rest = counts.ask + counts.notice;
  const label = inboxLabel(counts);
  return (
    <>
      <a className={["hdr-st hdr-inbox", counts.review > 0 ? "hot" : "", n + rest === 0 ? "zero" : "", on ? "on" : ""].filter(Boolean).join(" ")} href={link} aria-current={on ? "page" : undefined} aria-label={label} title={label}>
        <Icon name="bell" size={16} />
        <span className="hdr-st-l">待辦</span>
        {n > 0 ? <span className="num">{num(n)}</span> : rest > 0 && <i className="hdr-new" aria-hidden="true" />}
      </a>
      {/* 數量改變時讀出 (連結的名稱改變不會被讀出) */}
      <span className="sr-only" aria-live="polite">
        {n + rest > 0 ? label : ""}
      </span>
    </>
  );
}

const THEME_ICON: Record<Theme, IconName> = { system: "contrast", light: "sun", dark: "moon" };

function ThemeMenu() {
  const [theme, setTheme] = useTheme();
  return (
    <Menu label="主題" title="主題" buttonClass="hdr-btn" button={<Icon name={THEME_ICON[theme]} />}>
      {({ close }) =>
        THEMES.map((t) => (
          <button
            key={t.value}
            type="button"
            role="menuitemradio"
            aria-checked={t.value === theme}
            className="menu-item"
            onClick={() => {
              setTheme(t.value);
              close();
            }}
          >
            <Icon name={THEME_ICON[t.value]} />
            {t.label}
          </button>
        ))
      }
    </Menu>
  );
}

function UserMenu({ name, host, onLogout }: { name: string; host: string | null; onLogout: () => Promise<void> }) {
  const href = useHref();
  const [busy, setBusy] = useState(false);
  /** 有未儲存的修改時先確認：確認中的項數 */
  const [leaving, setLeaving] = useState<number | null>(null);
  const logout = () => {
    if (busy) return;
    setBusy(true);
    void onLogout().finally(() => setBusy(false));
  };
  const avatar = (
    <span className="avatar" aria-hidden="true">
      {name.slice(0, 1).toUpperCase()}
    </span>
  );
  return (
    <>
    <Menu
      label="使用者選單"
      title={name}
      buttonClass="hdr-user"
      button={
        <>
          {avatar}
          <Icon name="down" size={14} />
        </>
      }
    >
      {({ close }) => (
        <>
          <div className="menu-head">
            {avatar}
            <span className="menu-user">{name}</span>
          </div>
          <div className="menu-sep" role="separator" />
          {USER_PAGES.map((p) => (
            <a key={p.page} role="menuitem" className="menu-item" href={href({ ...p.to, host })} onClick={() => close()}>
              <Icon name={p.icon} />
              {p.label}
            </a>
          ))}
          <div className="menu-sep" role="separator" />
          <button
            type="button"
            role="menuitem"
            className="menu-item"
            disabled={busy}
            aria-busy={busy || undefined}
            onClick={() => {
              const n = unsavedCount();
              if (n === 0) return logout();
              close();
              setLeaving(n);
            }}
          >
            {busy ? <Spinner /> : <Icon name="logout" />}
            登出
          </button>
        </>
      )}
    </Menu>
    <Confirm
      message={leaving === null ? null : `放棄 ${leaving} 項未儲存的變更？`}
      title="登出"
      confirmLabel="放棄變更並登出"
      danger
      onCancel={() => setLeaving(null)}
      onConfirm={() => {
        setLeaving(null);
        logout();
      }}
    />
    </>
  );
}

/** 頂列下緣的細進度條：有使用者觸發的請求進行中時出現 (背景輪詢不算) */
function TopProgress() {
  const active = useSyncExternalStore(subscribeActivity, activeRequests, activeRequests) > 0;
  return <div className={active ? "toprog on" : "toprog"} role="progressbar" aria-label="載入中" aria-hidden={!active} />;
}

/** 與 uran 失去連線 (即時更新的串流連不上)：頁首的提示與重試倒數 */
function Offline() {
  const conn = useConnection();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!conn.offline) return;
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, [conn.offline]);
  if (!conn.offline) return null;
  const sec = conn.retryAt === null ? 0 : Math.max(0, Math.ceil((conn.retryAt - now) / 1000));
  return (
    <div className="offline" role="status">
      <Icon name="alert" size={14} />
      {sec > 0 ? `與 uran 失去連線，${sec} 秒後重試` : "與 uran 失去連線，重試中"}
    </div>
  );
}

export function Shell({ route, user, onLogout, children }: { route: Route; user: string; onLogout: () => Promise<void>; children: ReactNode }) {
  const href = useHref();
  const [collapsed, setCollapsed] = useState(loadNavCollapsed);
  const narrow = useNarrow();
  const cover = useCover();
  const [drawer, setDrawer] = useState(false);
  const { data } = useOverview();
  // 頂列的數字含所有主機
  const others = useRemotes<Overview>("/api/overview");
  const pendingBy = new Map<string, number | null>([["", data?.status.approvals_pending ?? null], ...others.map((r) => [r.host ?? "", r.data?.status.approvals_pending ?? null] as const)]);
  const pending = [...pendingBy.values()].reduce<number>((a, n) => a + (n ?? 0), 0);
  // 等待回答的權限詢問 (與待辦同一個即時更新的 topic)
  const waiting = (useMerged<PendingItem>("/api/pending", POLL).data ?? []).reduce((n, p) => n + (p.kind === "chat_permit" ? p.count : 0), 0);
  // 頂列的狀態：等待中、處理中、今天完成與失敗由 Auto 狀態 (與總覽同一個即時更新的 topic)
  const auto = useApi<AutoStatusView>("/api/auto", POLL).data;
  const autos = useRemotes<AutoStatusView>("/api/auto");
  const counts = useMemo(() => (auto ? sumCounts([auto, ...autos.flatMap((r) => r.data ?? [])].map((a) => autoCounts(a, 0)), pending) : null), [auto, autos, pending]);
  const page = navPage(route);
  // 「全部對話」只在清單頁亮起 (單一對話由下方的對話清單標出)
  const current = route.page === "chats" && route.id !== null ? null : page;
  // 在單一對話中 (寬螢幕) 待辦開在右分割，不離開對話；再按一次關閉
  const sideApprovals = sideApprovalsOpen(route, narrow);
  const features = useFeatures();
  const looks = useAgentLooks();
  const pageName = PAGE_NAMES[route.page] ?? "";
  const detail = useDetail();
  usePendingAlerts(pendingBy, pageTitle(detail, pageName), waiting);
  useAgentNotices(route);
  const name = clean(user);
  // 換頁、變寬時關閉抽屜
  useEffect(() => setDrawer(false), [route, narrow]);
  useEffect(() => trackVisualViewport(), []);
  useEffect(() => {
    if (!drawer) return;
    const onKey = (e: KeyboardEvent) => {
      // 抽屜內的選單、改名對話框先處理 (同 Blade)
      if (e.key === "Escape" && !e.defaultPrevented && !document.querySelector("dialog[open]")) setDrawer(false);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [drawer]);

  const toggle = () => {
    if (narrow) {
      setDrawer((d) => !d);
      return;
    }
    setCollapsed((c) => {
      saveNavCollapsed(!c);
      return !c;
    });
  };
  // 窄螢幕不用收合 (抽屜一律顯示名稱)
  const folded = collapsed && !narrow;
  // 選了一台主機時，各台分開的頁也開那一台的
  const [pick] = usePick();
  const pickHost = pick === "" || pick === ONLY_HERE ? null : pick;
  const farFeature = useFarFeature();
  /** 功能這台關著時，在開著它的主機；都關著時為 undefined */
  const shownOn = (p: Page): HostName | undefined => {
    const f = PAGE_FEATURE[p];
    return f === undefined || features.on(f) ? pickHost : (farFeature(f) ?? undefined);
  };
  const link = (item: NavItem) => (
    <a key={item.page} href={href({ ...item.to, host: shownOn(item.page) ?? null })} className={current === item.page ? "on" : undefined} aria-current={current === item.page ? "page" : undefined} aria-label={folded ? item.label : undefined} title={folded ? item.label : undefined} onClick={() => setDrawer(false)}>
      <Icon name={item.icon} size={folded ? 18 : 16} />
      <span className="nav-label">{item.label}</span>
    </a>
  );
  const searchPages = [...NAV.filter((p) => shownOn(p.page) !== undefined), INBOX, ...USER_PAGES, ...MANAGE].map((p): Hit => ({ kind: "page", key: `page ${p.page}`, title: p.label, sub: "", route: { ...p.to, host: shownOn(p.page) ?? null }, icon: p.icon }));
  const chatId = route.page === "chats" ? route.id : null;
  // 追認的側欄：各處 (對話清單、對話、核准) 共用這一份資料
  const cf = useMerged<ConfirmationView>("/api/confirmations", { ...POLL, keep: true });
  const confirms = useMemo(() => ({ list: cf.data, error: cf.error, reload: cf.reload, unread: cf.unread }), [cf.data, cf.error, cf.reload, cf.unread]);
  const cfOpen = useConfirmPanel().open;
  const rv = useMerged<CommentReviewView>("/api/reviews", { ...POLL, keep: true });
  const reviews = useMemo(() => ({ list: rv.data, reload: rv.reload }), [rv.data, rv.reload]);
  const restored = useRestored().data;
  const memories = useMemories().data;
  const chooseDb = mustChoose(useDbPair().data);
  const alerts = useAlerts(false);
  const chats = useJoined<ChatList>("/api/chats?status=all", joinChats, { ...POLL, keep: true }).data;
  const choosing = waitingArtifacts(useArtifacts().data).length;
  const phases = useMemo(() => taskPhases([{ host: null, data: auto }, ...autos], chats?.chats ?? []), [auto, autos, chats]);
  const inbox = useMemo(
    () => inboxCounts({ approvals: pending, reviews: openGroups(rv.data).length, restored: byHost(restored).length, memories: openMemories(memories), databases: chooseDb ? 1 : 0, confirms: countOpen(cf.data), asking: askingChats(chats?.chats ?? []).length, artifacts: choosing }, alerts.items),
    [pending, choosing, alerts.items, rv.data, restored, memories, chooseDb, cf.data, chats],
  );
  // 蓋滿畫面時：換頁就關閉 (同一段對話只收起右分割的不算：打開側欄時會收起它)
  const at = chatId === null ? href(route) : chatId;
  useEffect(() => {
    if (cover) closeConfirmations();
  }, [at, cover]);
  // 到同一段對話的某一段也算
  const seek = route.page === "chats" ? (route.at ?? null) : null;
  useEffect(() => {
    if (cover && seek !== null) closeConfirmations();
  }, [seek, cover]);

  return (
    <AgentLooks.Provider value={looks}>
    <Confirmations.Provider value={confirms}>
    <Reviews.Provider value={reviews}>
    <TaskPhases.Provider value={phases}>
    <FileDialogs>
    <ArtifactModals>
    <div className="app">
      <a
        className="skip"
        href="#main"
        onClick={(e) => {
          // hash 是路由：不改網址，只移動焦點
          e.preventDefault();
          document.getElementById("main")?.focus();
        }}
      >
        跳到主要內容
      </a>
      <header className="hdr">
        <button
          type="button"
          className="navtog"
          aria-label={narrow ? (drawer ? "關閉導覽" : "開啟導覽") : collapsed ? "展開導覽" : "收合導覽"}
          aria-expanded={narrow ? drawer : !collapsed}
          aria-controls="nav"
          onClick={toggle}
        >
          <Icon name="menu" size={18} />
        </button>
        <a className="brand" href="#/">
          <img src="/uran-logo.svg" width={32} height={32} alt="" />
          <span className="brand-t">uran</span>
        </a>
        {/* 目前頁的名稱 (窄螢幕才顯示；頁面的 h1 才是標題，螢幕閱讀器不重複讀) */}
        {pageName && (
          <span className="hdr-page" aria-hidden="true">
            {pageName}
          </span>
        )}
        <span className="hdr-sp" />
        {(features.ready ? !features.off(SEARCH_KEY) : features.error !== null) && (
          <>
            <Search pages={searchPages} flows={shownOn("flows") !== undefined} host={pickHost} />
            <span className="hdr-sp" />
          </>
        )}
        <HostStatus narrow={narrow} />
        {counts && <States counts={counts} narrow={narrow} />}
        <InboxLink counts={inbox} link={inboxLink(route, narrow)} on={current === "approvals" || sideApprovals} />
        <span className="hdr-vsep" aria-hidden="true" />
        <HostScope host={pickHost}>
          <Quota />
        </HostScope>
        <ThemeMenu />
        <UserMenu name={name} host={pickHost} onLogout={onLogout} />
        <TopProgress />
      </header>
      <Offline />
      <StaleBar />
      <div className={["wrap", folded ? "col" : "", narrow ? "drawer" : "", drawer ? "open" : "", cfOpen ? (cover ? "cf-over" : "cf-on") : ""].filter(Boolean).join(" ")}>
        <nav id="nav" className="nav" aria-label="主要" hidden={narrow && !drawer} inert={cover && !narrow && cfOpen}>
          {NAV.filter(({ page: p }) => shownOn(p) !== undefined).map(link)}
          {!folded && <NavChats current={route.page === "remoteChat" ? route.id : chatId} onPick={() => setDrawer(false)} />}
        </nav>
        {!narrow && !folded && <Splitter store={navWidth} name="--nav-w" grow={1} room={navRoom} label="導覽的寬度" controls="nav" className="nav-sep" />}
        {narrow && drawer && <button type="button" className="nav-back" aria-label="關閉導覽" tabIndex={-1} onClick={() => setDrawer(false)} />}
        <main id="main" className="main" tabIndex={-1} inert={cover && cfOpen} aria-label={pageName || "主要內容"}>
          <PickRouteProvider value={route}>{children}</PickRouteProvider>
        </main>
        {cfOpen && !cover && <Splitter store={confirmWidth} name="--cf-w" grow={-1} room={confirmRoom} label="追認的寬度" className="cf-sep" />}
        {cfOpen && <ConfirmPanel current={chatId} cover={cover} />}
      </div>
      <ReviewModal />
    </div>
    </ArtifactModals>
    </FileDialogs>
    </TaskPhases.Provider>
    </Reviews.Provider>
    </Confirmations.Provider>
    </AgentLooks.Provider>
  );
}

/** Agent 頭像的設定 (/api/agents；名稱 → 設定) */
function useAgentLooks(): ReadonlyMap<string, AgentLook> {
  const list = useMerged<AgentView>("/api/agents", { ...POLL, keep: true }).data;
  return useMemo(() => new Map((list ?? []).map((a) => [hostKey(a.host, a.name), agentLook(a)] as const)), [list]);
}
