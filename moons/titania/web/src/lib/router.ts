// hash 路由：#/、#/agents、#/tasks、#/approvals、#/audit、#/settings/<分頁> (預設 general)

import { useEffect, useState } from "react";

export type SettingsSection = "general" | "agent" | "gitlab" | "auto" | "db" | "webui" | "network" | "packages" | "secrets" | "version";

export type Route =
  | { page: "overview" }
  | { page: "agents" }
  | { page: "tasks" }
  | { page: "approvals" }
  | { page: "audit" }
  | { page: "settings"; section: SettingsSection };

export type Page = Route["page"];

export const SECTIONS: readonly SettingsSection[] = ["general", "agent", "gitlab", "auto", "db", "webui", "network", "packages", "secrets", "version"];

/** 不認得的路徑一律回到總覽 */
export function parseRoute(hash: string): Route {
  const path = hash.replace(/^#/, "").replace(/\/+$/, "");
  const [, page = "", sub = "", ...rest] = path.split("/");
  if (rest.length > 0) return { page: "overview" };
  switch (page) {
    case "agents":
    case "tasks":
    case "approvals":
    case "audit":
      return sub === "" ? { page } : { page: "overview" };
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
