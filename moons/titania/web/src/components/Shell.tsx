// 頂列 (固定深色；主題、使用者選單、請求進度條) + 可收合的左側導覽 + 主內容

import { useState, useSyncExternalStore, type ReactNode } from "react";
import { activeRequests, subscribeActivity } from "../api/client";
import { href, type Page, type Route } from "../lib/router";
import { disableNotify, enableNotify, usePendingAlerts, useNotifyPref } from "../lib/notify";
import { loadNavCollapsed, saveNavCollapsed } from "../lib/prefs";
import { clean } from "../lib/text";
import { THEMES, useTheme, type Theme } from "../lib/theme";
import { Icon, type IconName } from "./Icon";
import { Menu } from "./Menu";
import { useOverview } from "./OverviewContext";
import { Spinner } from "./ui";

const NAV: { page: Page; to: Route; icon: IconName; label: string }[] = [
  { page: "overview", to: { page: "overview" }, icon: "home", label: "總覽" },
  { page: "system", to: { page: "system" }, icon: "server", label: "系統" },
  { page: "agents", to: { page: "agents" }, icon: "bot", label: "Agent" },
  { page: "tasks", to: { page: "tasks" }, icon: "list", label: "任務" },
  { page: "approvals", to: { page: "approvals" }, icon: "shield", label: "核准" },
  { page: "audit", to: { page: "audit", tab: "summary", q: "" }, icon: "doc", label: "稽核" },
];
const SETTINGS = { page: "settings" as const, to: { page: "settings", section: "general" } as Route, icon: "gear" as const, label: "設定" };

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
      buttonClass="hdr-user"
      button={
        <>
          <span className="hdr-name">{name}</span>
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

  const link = (item: typeof SETTINGS | (typeof NAV)[number]) => (
    <a key={item.page} href={href(item.to)} className={route.page === item.page ? "on" : undefined} aria-current={route.page === item.page ? "page" : undefined} aria-label={collapsed ? item.label : undefined}>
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
        <UserMenu name={name} onLogout={onLogout} />
        <TopProgress />
      </header>
      <div className={collapsed ? "wrap col" : "wrap"}>
        <nav className="nav" aria-label="主要">
          {NAV.map(link)}
          <hr />
          {link(SETTINGS)}
        </nav>
        <main className="main">{children}</main>
      </div>
    </div>
  );
}
