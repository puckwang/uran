// 頂列 (固定深色；左邊為配額用量，右邊為核准、通知、主題、使用者選單 (設定、系統、稽核紀錄)、請求進度條) + 可收合的左側導覽 + 主內容。
// 左側導覽：上面為總覽、全部對話、任務、GitLab，下面為無限捲動的對話清單 (NavChats)。
// 頂列右側：新增對話 (＋)、配額 (兩個圓餅圖)、核准、通知、主題、使用者選單。
// 窄螢幕 (≤ 720px)：導覽預設隱藏，☰ 開成蓋在內容上的抽屜，點連結、背景或 Esc 關閉。

import { useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { activeRequests, subscribeActivity } from "../api/client";
import type { AgentView, PendingItem, QuotaView } from "../api/types";
import { DEFAULT_OPTIONS, liveQuota, loadLayout, quotaLabel, toneAt, type Options } from "../lib/dashboard";
import { shortTime } from "../lib/format";
import { GITLAB_QUERY } from "../lib/gitlab";
import { href, navPage, SIDE_APPROVALS, type Page, type Route } from "../lib/router";
import { disableNotify, enableNotify, usePendingAlerts, useNotifyPref } from "../lib/notify";
import { loadNavCollapsed, saveNavCollapsed } from "../lib/prefs";
import { clean } from "../lib/text";
import { THEMES, useTheme, type Theme } from "../lib/theme";
import { useConnection } from "../lib/stream";
import { useApi } from "../lib/useApi";
import { trackVisualViewport, useNarrow } from "../lib/viewport";
import { AgentIcons } from "./AgentAvatar";
import { Bell } from "./Bell";
import { Icon, type IconName } from "./Icon";
import { Menu } from "./Menu";
import { NavChats } from "./NavChats";
import { POLL, useOverview } from "./OverviewContext";
import { Spinner } from "./ui";

type NavItem = { page: Page; to: Route; icon: IconName; label: string };

const NAV: NavItem[] = [
  { page: "overview", to: { page: "overview" }, icon: "home", label: "總覽" },
  { page: "chats", to: { page: "chats", id: null }, icon: "chat", label: "全部對話" },
  { page: "tasks", to: { page: "tasks", id: null }, icon: "list", label: "任務" },
  { page: "gitlab", to: { page: "gitlab", query: GITLAB_QUERY }, icon: "gitlab", label: "GitLab" },
];
/** 使用者選單裡的頁面 */
const USER_PAGES: NavItem[] = [
  { page: "settings", to: { page: "settings", section: "general" }, icon: "gear", label: "設定" },
  { page: "usage", to: { page: "usage" }, icon: "chart", label: "用量分析" },
  { page: "system", to: { page: "system" }, icon: "server", label: "系統" },
  { page: "audit", to: { page: "audit", tab: "summary", q: "" }, icon: "doc", label: "稽核紀錄" },
];

/** 頁面名稱 (分頁標題、待核准通知用) */
const PAGE_NAMES: Partial<Record<Page, string>> = {
  overview: "總覽",
  newChat: "新增對話",
  chats: "對話",
  tasks: "任務",
  gitlab: "GitLab",
  approvals: "核准",
  settings: "設定",
  claudeFile: "設定",
  agents: "Agent",
  agent: "Agent",
  environments: "Environment",
  environment: "Environment",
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
  return { text: parts.join(" · "), tip: `${tips.join("\n")}\n訂閱配額，agent 回報，僅供參考`, tone: toneAt(max, o) };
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

function Quota() {
  const q = useApi<QuotaView>("/api/quota", POLL).data;
  const nowS = Math.floor(Date.now() / 1000);
  const o = loadLayout().opts;
  const v = quotaText(q, nowS, o);
  if (!v) return null;
  const five = liveQuota(q?.five_hour, nowS);
  const week = liveQuota(q?.seven_day, nowS);
  return (
    <a className="hdr-quota tip tipl" href={href({ page: "overview" })} data-tip={v.tip} aria-label={`訂閱配額 ${v.text}`}>
      {five && <Donut used={five.used} o={o} />}
      {week && <Donut used={week.used} o={o} />}
    </a>
  );
}

/** 頂列右邊的核准：待核准數 */
function ApprovalsButton({ pending, on, link }: { pending: number; on: boolean; link: string }) {
  return (
    <a className={on ? "hdr-btn hdr-appr on" : "hdr-btn hdr-appr"} href={link} aria-current={on ? "page" : undefined} aria-label={pending > 0 ? `核准，${pending} 筆待核准` : "核准"} title="核准">
      <Icon name="shield" />
      {pending > 0 && <span className="hdr-cnt">{pending > 99 ? "99+" : pending}</span>}
    </a>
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

function UserMenu({ name, onLogout }: { name: string; onLogout: () => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const avatar = (
    <span className="avatar" aria-hidden="true">
      {name.slice(0, 1).toUpperCase()}
    </span>
  );
  return (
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
            <a key={p.page} role="menuitem" className="menu-item" href={href(p.to)} onClick={() => close()}>
              <Icon name={p.icon} />
              {p.label}
            </a>
          ))}
          <div className="menu-sep" role="separator" />
          <NotifyItem />
          <button
            type="button"
            role="menuitem"
            className="menu-item"
            disabled={busy}
            aria-busy={busy || undefined}
            onClick={() => {
              if (busy) return;
              setBusy(true);
              void onLogout().finally(() => setBusy(false));
            }}
          >
            {busy ? <Spinner /> : <Icon name="logout" />}
            登出
          </button>
        </>
      )}
    </Menu>
  );
}

/** 待核准的瀏覽器通知 (開關)；瀏覽器不支援時不顯示 */
function NotifyItem() {
  const [pref] = useNotifyPref();
  if (typeof Notification === "undefined") return null;
  const on = pref === "on" && Notification.permission === "granted";
  return (
    <button
      type="button"
      role="menuitemcheckbox"
      aria-checked={on}
      className="menu-item"
      onClick={() => {
        if (on) disableNotify();
        else void enableNotify();
      }}
    >
      <Icon name={on ? "check" : "bell"} />
      核准通知
    </button>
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

/** 頁首的 live region：待核准數與等待回答的權限詢問數 (改變時由螢幕閱讀器讀出)；都沒有時為空 */
export function liveCounts(pending: number, waiting: number): string {
  return [pending > 0 ? `${pending} 筆待核准` : "", waiting > 0 ? `${waiting} 個權限詢問等待回答` : ""].filter(Boolean).join("，");
}

export function Shell({ route, user, onLogout, children }: { route: Route; user: string; onLogout: () => Promise<void>; children: ReactNode }) {
  const [collapsed, setCollapsed] = useState(loadNavCollapsed);
  const narrow = useNarrow();
  const [drawer, setDrawer] = useState(false);
  const { data } = useOverview();
  const pending = data?.status.approvals_pending ?? 0;
  // 等待回答的權限詢問 (與鈴鐺同一個即時更新的 topic)
  const waiting = useApi<PendingItem[]>("/api/pending", POLL).data?.find((p) => p.kind === "chat_permit")?.count ?? 0;
  const page = navPage(route);
  // 「全部對話」只在清單頁亮起 (單一對話由下方的對話清單標出)
  const current = route.page === "chats" && route.id !== null ? null : page;
  // 在單一對話中 (寬螢幕) 核准開在右分割，不離開對話；再按一次關閉
  const sideChat = route.page === "chats" && !narrow ? route.id : null;
  const sideApprovals = sideChat !== null && route.page === "chats" && route.side === SIDE_APPROVALS;
  const approvalsLink =
    sideChat === null ? href({ page: "approvals" }) : sideApprovals ? href({ page: "chats", id: sideChat }) : href({ page: "chats", id: sideChat, side: SIDE_APPROVALS });
  const icons = useAgentIcons();
  const pageName = PAGE_NAMES[route.page] ?? "";
  usePendingAlerts(data ? pending : null, pageName);
  const name = clean(user);
  // 換頁、變寬時關閉抽屜
  useEffect(() => setDrawer(false), [route, narrow]);
  useEffect(() => trackVisualViewport(), []);
  useEffect(() => {
    if (!drawer) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setDrawer(false);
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
  const link = (item: NavItem) => (
    <a key={item.page} href={href(item.to)} className={current === item.page ? "on" : undefined} aria-current={current === item.page ? "page" : undefined} aria-label={folded ? item.label : undefined} title={folded ? item.label : undefined} onClick={() => setDrawer(false)}>
      <Icon name={item.icon} size={folded ? 18 : 16} />
      <span className="nav-label">{item.label}</span>
    </a>
  );
  const chatId = route.page === "chats" ? route.id : null;

  return (
    <AgentIcons.Provider value={icons}>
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
        <a className={route.page === "newChat" ? "hdr-btn on" : "hdr-btn"} href={href({ page: "newChat", agent: null })} aria-label="新增對話" title="新增對話" aria-current={route.page === "newChat" ? "page" : undefined}>
          <Icon name="add" />
        </a>
        <Quota />
        <ApprovalsButton pending={pending} on={current === "approvals" || sideApprovals} link={approvalsLink} />
        <Bell />
        <ThemeMenu />
        <UserMenu name={name} onLogout={onLogout} />
        <TopProgress />
        <span className="sr-only" aria-live="polite">
          {liveCounts(pending, waiting)}
        </span>
      </header>
      <Offline />
      <div className={["wrap", folded ? "col" : "", narrow ? "drawer" : "", drawer ? "open" : ""].filter(Boolean).join(" ")}>
        <nav id="nav" className="nav" aria-label="主要" hidden={narrow && !drawer}>
          {NAV.map(link)}
          {!folded && <NavChats current={chatId} onPick={() => setDrawer(false)} />}
        </nav>
        {narrow && drawer && <button type="button" className="nav-back" aria-label="關閉導覽" tabIndex={-1} onClick={() => setDrawer(false)} />}
        <main id="main" className="main" tabIndex={-1} aria-label={pageName || "主要內容"}>
          {children}
        </main>
      </div>
    </div>
    </AgentIcons.Provider>
  );
}

/** Agent 頭像的圖示 (/api/agents；名稱 → 圖示) */
function useAgentIcons(): ReadonlyMap<string, string> {
  const list = useApi<AgentView[]>("/api/agents", { ...POLL, keep: true }).data;
  return useMemo(() => new Map((list ?? []).flatMap((a) => (a.icon ? [[a.name, a.icon] as const] : []))), [list]);
}
