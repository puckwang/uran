// hash 路由：#/、#/system、#/agents、#/tasks、#/approvals、#/audit/<分頁>[?q=關鍵字]、#/settings/<分頁> (預設 general)

import { useEffect, useState } from "react";

export type SettingsSection = "general" | "agent" | "gitlab" | "auto" | "db" | "webui" | "network" | "packages" | "secrets" | "version";

export type AuditTab = "summary" | "host" | "tasks" | "tools" | "rejected" | "hosts" | "packages";

export type Route =
  | { page: "overview" }
  | { page: "system" }
  | { page: "agents" }
  | { page: "tasks" }
  | { page: "approvals" }
  | { page: "audit"; tab: AuditTab; q: string }
  | { page: "settings"; section: SettingsSection };

export type Page = Route["page"];

export const SECTIONS: readonly SettingsSection[] = ["general", "agent", "gitlab", "auto", "db", "webui", "network", "packages", "secrets", "version"];
export const AUDIT_TABS: readonly AuditTab[] = ["summary", "host", "tasks", "tools", "rejected", "hosts", "packages"];
/** 帶入的關鍵字上限 (與稽核查詢相同) */
const MAX_Q = 100;

/** `?q=` 的值：只認 `q` 一個參數；解碼失敗、過長時忽略 */
function auditQuery(search: string): string {
  if (search === "") return "";
  const m = /^q=([^&=]*)$/.exec(search);
  if (!m) return "";
  try {
    const q = decodeURIComponent(m[1]!);
    return Array.from(q).length <= MAX_Q ? q : "";
  } catch {
    return "";
  }
}

/** 不認得的路徑一律回到總覽 */
export function parseRoute(hash: string): Route {
  const raw = hash.replace(/^#/, "");
  const qi = raw.indexOf("?");
  const path = (qi < 0 ? raw : raw.slice(0, qi)).replace(/\/+$/, "");
  const search = qi < 0 ? "" : raw.slice(qi + 1);
  const [, page = "", sub = "", ...rest] = path.split("/");
  if (rest.length > 0) return { page: "overview" };
  if (search !== "" && page !== "audit") return { page: "overview" };
  switch (page) {
    case "system":
    case "agents":
    case "tasks":
    case "approvals":
      return sub === "" ? { page } : { page: "overview" };
    case "audit": {
      const tab = sub === "" ? "summary" : AUDIT_TABS.find((t) => t === sub);
      return tab ? { page: "audit", tab, q: auditQuery(search) } : { page: "overview" };
    }
    case "settings": {
      if (sub === "") return { page: "settings", section: "general" };
      const section = SECTIONS.find((s) => s === sub);
      return section ? { page: "settings", section } : { page: "overview" };
    }
    default:
      return { page: "overview" };
  }
}

export function href(route: Route): string {
  switch (route.page) {
    case "overview":
      return "#/";
    case "settings":
      return `#/settings/${route.section}`;
    case "audit":
      return `#/audit/${route.tab}${route.q === "" ? "" : `?q=${encodeURIComponent(route.q)}`}`;
    default:
      return `#/${route.page}`;
  }
}

export function useRoute(): Route {
  const [route, setRoute] = useState(() => parseRoute(window.location.hash));
  useEffect(() => {
    const onChange = () => setRoute(parseRoute(window.location.hash));
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return route;
}
