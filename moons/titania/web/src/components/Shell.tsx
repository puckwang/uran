// 頂列 (固定深色；主題、使用者選單、請求進度條) + 可收合的左側導覽 + 主內容

import { useState, useSyncExternalStore, type ReactNode } from "react";
import { activeRequests, subscribeActivity } from "../api/client";
import { href, navPage, type Page, type Route } from "../lib/router";
import { disableNotify, enableNotify, usePendingAlerts, useNotifyPref } from "../lib/notify";
import { loadNavCollapsed, saveNavCollapsed } from "../lib/prefs";
import { clean } from "../lib/text";
import { THEMES, useTheme, type Theme } from "../lib/theme";
import { Bell } from "./Bell";
import { Icon, type IconName } from "./Icon";
import { Menu } from "./Menu";
import { useOverview } from "./OverviewContext";
import { Spinner } from "./ui";

type NavItem = { page: Page; to: Route; icon: IconName; label: string };

const NAV: NavItem[] = [
  { page: "overview", to: { page: "overview" }, icon: "home", label: "總覽" },
  { page: "agents", to: { page: "agents" }, icon: "bot", label: "Agent" },
  { page: "auto", to: { page: "auto" }, icon: "play", label: "Auto" },
  { page: "tasks", to: { page: "tasks", id: null }, icon: "list", label: "任務" },
  { page: "approvals", to: { page: "approvals" }, icon: "shield", label: "核准" },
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

export function Shell({ route, user, onLogout, children }: { route: Route; user: string; onLogout: () => Promise<void>; children: ReactNode }) {
  const [collapsed, setCollapsed] = useState(loadNavCollapsed);
  const { data } = useOverview();
  const pending = data?.status.approvals_pending ?? 0;
  usePendingAlerts(data ? pending : null);
  const name = clean(user);

  const toggle = () => {
    setCollapsed((c) => {
      saveNavCollapsed(!c);
      return !c;
    });
  };

  const current = navPage(route);
  const link = (item: NavItem) => (
    <a key={item.page} href={href(item.to)} className={current === item.page ? "on" : undefined} aria-current={current === item.page ? "page" : undefined} aria-label={collapsed ? item.label : undefined}>
      <Icon name={item.icon} size={collapsed ? 18 : 16} />
      <span className="nav-label">{item.label}</span>
      {item.page === "approvals" && pending > 0 && (
        <span className="nav-cnt" aria-label={`${pending} 筆待核准`}>
          {pending > 99 ? "99+" : pending}
        </span>
      )}
    </a>
  );

  return (
    <div className="app">
      <header className="hdr">
        <button type="button" className="navtog" aria-label={collapsed ? "展開導覽" : "收合導覽"} aria-expanded={!collapsed} onClick={toggle}>
          <Icon name="menu" size={18} />
        </button>
        <a className="brand" href="#/">
          <img src="/uran-logo.svg" width={32} height={32} alt="" />
          uran
        </a>
        <span className="hdr-sp" />
        <ThemeMenu />
        <Bell />
        <UserMenu name={name} onLogout={onLogout} />
        <TopProgress />
      </header>
      <div className={collapsed ? "wrap col" : "wrap"}>
        <nav className="nav" aria-label="主要">
          {NAV.map(link)}
          <hr className="push" />
          {NAV_BOTTOM.map(link)}
        </nav>
        <main className="main">{children}</main>
      </div>
    </div>
  );
}
