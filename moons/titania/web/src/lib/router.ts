// hash 路由：#/[?task=<id> (右側的任務面板)] (總覽；舊的 #/board 也導到這裡)、#/system、#/agents[?view=todos (待辦)|/<名稱>]、#/auto、#/tasks[?id=<id> (右側面板)]、#/approvals、#/environments[/<名稱>|/_new]、
// #/audit/<分頁>[?q=關鍵字]、#/settings/<分頁> (預設 general)、#/settings/claude/<memory|settings|statusline> (整頁編輯)

import { useEffect, useState } from "react";
import type { ClaudeUserFile } from "../api/types";

export type SettingsSection = "general" | "agent" | "gitlab" | "auto" | "db" | "webui" | "network" | "packages" | "secrets" | "claude" | "mirror" | "version";

export type AuditTab = "summary" | "host" | "tasks" | "tools" | "rejected" | "hosts" | "packages" | "auto" | "daemon";

export type Route =
  /** task：右側面板顯示的任務 (省略或 null：不開) */
  | { page: "overview"; task?: number | null }
  | { page: "system" }
  /** todos：顯示所有 Agent 的待辦 */
  | { page: "agents"; todos?: boolean }
  | { page: "agent"; name: string }
  | { page: "auto" }
  /** id：右側面板顯示的任務 */
  | { page: "tasks"; id: number | null }
  | { page: "approvals" }
  | { page: "environments" }
  /** name 為 null：新增 */
  | { page: "environment"; name: string | null }
  | { page: "audit"; tab: AuditTab; q: string }
  | { page: "settings"; section: SettingsSection }
  /** 設定 → Claude 的 CLAUDE.md 或 settings.json (整頁編輯) */
  | { page: "claudeFile"; file: ClaudeFile };

export type ClaudeFile = ClaudeUserFile;

export type Page = Route["page"];

export const SECTIONS: readonly SettingsSection[] = ["general", "agent", "gitlab", "auto", "db", "webui", "network", "packages", "secrets", "claude", "mirror", "version"];
export const AUDIT_TABS: readonly AuditTab[] = ["summary", "host", "tasks", "tools", "rejected", "hosts", "packages", "auto", "daemon"];
/** 帶入的關鍵字上限 (與稽核查詢相同) */
const MAX_Q = 100;
/** Agent 與 Environment 的名稱 (與 core 相同)；新增 Environment 的路徑 `_new` 不會和名稱衝突 */
const NAME_RE = /^[a-z][a-z0-9-]{0,31}$/;
const NEW_ENV = "_new";
/** 任務 id：正整數 (不收前導 0) */
const ID_RE = /^[1-9][0-9]{0,9}$/;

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
  if (page === "settings" && sub === "claude" && rest.length === 1 && search === "") {
    const file = rest[0];
    return file === "memory" || file === "settings" || file === "statusline" ? { page: "claudeFile", file } : { page: "overview" };
  }
  if (rest.length > 0) return { page: "overview" };
  if (page === "agents" && sub === "" && search === "view=todos") return { page: "agents", todos: true };
  if (search !== "" && page !== "audit" && page !== "tasks" && page !== "board" && page !== "") return { page: "overview" };
  switch (page) {
    // 總覽 (看板已併入；舊的 #/board 也接受)：格式不對時只開總覽
    case "":
    case "board": {
      if (sub !== "" || search === "") return { page: "overview" };
      const id = /^task=([^&=]*)$/.exec(search)?.[1] ?? "";
      return ID_RE.test(id) ? { page: "overview", task: Number(id) } : { page: "overview" };
    }
    case "system":
    case "auto":
    case "approvals":
      return sub === "" ? { page } : { page: "overview" };
    case "agents":
      if (sub === "") return { page };
      return NAME_RE.test(sub) ? { page: "agent", name: sub } : { page: "overview" };
    case "tasks": {
      // 選取的任務：?id=<id> (舊的 #/tasks/<id> 也接受)；格式不對時只開清單
      if (sub !== "" && search !== "") return { page: "overview" };
      const id = sub !== "" ? sub : (/^id=([^&=]*)$/.exec(search)?.[1] ?? "");
      if (sub !== "" && !ID_RE.test(sub)) return { page: "overview" };
      return { page, id: ID_RE.test(id) ? Number(id) : null };
    }
    case "environments":
      if (sub === "") return { page };
      if (sub === NEW_ENV) return { page: "environment", name: null };
      return NAME_RE.test(sub) ? { page: "environment", name: sub } : { page: "overview" };
    case "audit": {
      const tab = sub === "" ? "summary" : AUDIT_TABS.find((t) => t === sub);
      return tab ? { page: "audit", tab, q: auditQuery(search) } : { page: "overview" };
    }
    case "settings": {
      if (sub === "") return { page: "settings", section: "general" };
      // 舊的連結：Environment 已移到自己的頁面
      if (sub === "environment") return { page: "environments" };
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
      return route.task === undefined || route.task === null ? "#/" : `#/?task=${route.task}`;
    case "settings":
      return `#/settings/${route.section}`;
    case "claudeFile":
      return `#/settings/claude/${route.file}`;
    case "agents":
      return route.todos === true ? "#/agents?view=todos" : "#/agents";
    case "audit":
      return `#/audit/${route.tab}${route.q === "" ? "" : `?q=${encodeURIComponent(route.q)}`}`;
    case "agent":
      return `#/agents/${encodeURIComponent(route.name)}`;
    case "tasks":
      return route.id === null ? "#/tasks" : `#/tasks?id=${route.id}`;
    case "environment":
      return `#/environments/${route.name === null ? NEW_ENV : encodeURIComponent(route.name)}`;
    default:
      return `#/${route.page}`;
  }
}

/** 詳細頁屬於哪個導覽項目 */
export function navPage(route: Route): Page {
  switch (route.page) {
    case "agent":
      return "agents";
    case "environment":
      return "environments";
    case "claudeFile":
      return "settings";
    default:
      return route.page;
  }
}

/** 換頁 (加入瀏覽器的上一頁)；replace 時取代目前的紀錄 */
export function go(route: Route, replace = false) {
  const h = href(route);
  if (replace) window.location.replace(h);
  else window.location.hash = h;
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
