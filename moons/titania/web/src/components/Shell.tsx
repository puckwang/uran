// 頂列 (固定深色；主題、使用者選單、請求進度條) + 可收合的左側導覽 + 主內容。
// 窄螢幕 (≤ 720px)：導覽預設隱藏，☰ 開成蓋在內容上的抽屜，點連結、背景或 Esc 關閉。

import { useEffect, useState, useSyncExternalStore, type ReactNode } from "react";
import { activeRequests, subscribeActivity } from "../api/client";
import type { PendingItem } from "../api/types";
import { GITLAB_QUERY } from "../lib/gitlab";
import { href, navPage, type Page, type Route } from "../lib/router";
import { disableNotify, enableNotify, usePendingAlerts, useNotifyPref } from "../lib/notify";
import { loadNavCollapsed, saveNavCollapsed } from "../lib/prefs";
import { clean } from "../lib/text";
import { THEMES, useTheme, type Theme } from "../lib/theme";
import { useConnection } from "../lib/stream";
import { useApi } from "../lib/useApi";
import { trackVisualViewport, useNarrow } from "../lib/viewport";
import { Bell } from "./Bell";
import { Icon, type IconName } from "./Icon";
import { Menu } from "./Menu";
import { POLL, useOverview } from "./OverviewContext";
import { Spinner } from "./ui";

type NavItem = { page: Page; to: Route; icon: IconName; label: string };

const NAV: NavItem[] = [
  { page: "overview", to: { page: "overview" }, icon: "home", label: "總覽" },
  { page: "agents", to: { page: "agents" }, icon: "bot", label: "Agent" },
  { page: "chats", to: { page: "chats", id: null }, icon: "chat", label: "對話" },
  { page: "auto", to: { page: "auto" }, icon: "play", label: "Auto" },
  { page: "tasks", to: { page: "tasks", id: null }, icon: "list", label: "任務" },
  { page: "approvals", to: { page: "approvals" }, icon: "shield", label: "核准" },
  { page: "gitlab", to: { page: "gitlab", query: GITLAB_QUERY }, icon: "gitlab", label: "GitLab" },
  { page: "environments", to: { page: "environments" }, icon: "box", label: "Environment" },
  { page: "audit", to: { page: "audit", tab: "summary", q: "" }, icon: "doc", label: "稽核紀錄" },
];
/** 分隔線之後 (貼齊導覽的最下方)：系統、設定 (設定在最下面) */
const NAV_BOTTOM: NavItem[] = [
  { page: "system", to: { page: "system" }, icon: "server", label: "系統" },
  { page: "settings", to: { page: "settings", section: "general" }, icon: "gear", label: "設定" },
];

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
      {() => (
        <>
          <div className="menu-head">
            {avatar}
            <span className="menu-user">{name}</span>
          </div>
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
  const current = navPage(route);
  const pageName = [...NAV, ...NAV_BOTTOM].find((n) => n.page === current)?.label ?? "";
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
    <a key={item.page} href={href(item.to)} className={current === item.page ? "on" : undefined} aria-current={current === item.page ? "page" : undefined} aria-label={folded ? item.label : undefined} onClick={() => setDrawer(false)}>
      <Icon name={item.icon} size={folded ? 18 : 16} />
      <span className="nav-label">{item.label}</span>
      {item.page === "approvals" && pending > 0 && (
        <span className="nav-cnt" aria-label={`${pending} 筆待核准`}>
          {pending > 99 ? "99+" : pending}
        </span>
      )}
      {item.page === "chats" && waiting > 0 && (
        <span className="nav-cnt" aria-label={`${waiting} 個權限詢問等待回答`}>
          {waiting > 99 ? "99+" : waiting}
        </span>
      )}
    </a>
  );

  return (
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
        {/* 目前頁的名稱 (頁面的 h1 才是標題：這裡只是視覺提示，螢幕閱讀器不重複讀) */}
        {pageName && (
          <span className="hdr-page" aria-hidden="true">
            {pageName}
          </span>
        )}
        <span className="hdr-sp" />
        <ThemeMenu />
        <Bell />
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
          <hr className="push" />
          {NAV_BOTTOM.map(link)}
        </nav>
        {narrow && drawer && <button type="button" className="nav-back" aria-label="關閉導覽" tabIndex={-1} onClick={() => setDrawer(false)} />}
        <main id="main" className="main" tabIndex={-1} aria-label={pageName || "主要內容"}>
          {children}
        </main>
      </div>
    </div>
  );
}
