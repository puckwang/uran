// 環境的「MCP Server」表單檢查 (同 proto 的 mcp_servers.rs；規則以 core 為準)

import type { McpServerView } from "../api/types";
import { checkDomain, splitPort } from "./validate";

export interface McpForm {
  name: string;
  url: string;
  /** 登入用的 secret 名稱；空字串為 OAuth 或不用登入 */
  secret: string;
}

export const EMPTY_MCP: McpForm = { name: "", url: "", secret: "" };
export const MCP_URL_MAX = 1024;

const RESERVED = ["uran", "workspace", "computer-use", "ide"];

/** 網址的主機 (會開放的網域，443 以外含 port)，或哪裡不對 */
export function mcpHost(url: string): { host: string } | { error: string } {
  if (!url.startsWith("https://")) return { error: "要以 https:// 開頭" };
  if (url.length > MCP_URL_MAX) return { error: `最多 ${MCP_URL_MAX} 個字元` };
  if (!/^[\x21-\x7e]+$/.test(url) || /[$#\\"'<>`{}|^]/.test(url)) return { error: "不可有空白、中文或 $ # \\ 等符號" };
  const authority = url.slice("https://".length).split(/[/?]/)[0] ?? "";
  if (authority.includes("@")) return { error: "網址不可帶帳號或密碼" };
  const { host, port } = splitPort(authority);
  // 內網的名稱與 IP 在白名單可以開放，MCP Server 不行：不沿用白名單的說明
  if (/^[0-9]/.test(host.split(".").pop() ?? "")) return { error: "只能用公開的網域，不可用 IP 位址或內網名稱" };
  const bad = checkDomain(host);
  if (bad) return { error: bad.includes("port") ? "只能用公開的網域，不可用 IP 位址或內網名稱" : bad };
  const badPort = port === null ? null : checkDomain(authority);
  if (badPort) return { error: badPort };
  return { host: port === 443 ? host : authority };
}

/** 有問題的欄位 */
export function checkMcp(f: McpForm, list: readonly McpServerView[]): Partial<Record<"name" | "url", string>> {
  const out: Partial<Record<"name" | "url", string>> = {};
  if (!/^[a-z][a-z0-9-]{0,31}$/.test(f.name)) out.name = "小寫英文字母開頭，只能用 a-z、0-9、-，最多 32 個字元";
  else if (RESERVED.includes(f.name) || /^(uran|claude)-/.test(f.name)) out.name = "uran 或 Claude Code 已使用這個名稱，請換一個";
  else if (list.some((s) => s.name === f.name)) out.name = `已有 ${f.name}，要換網址請先移除它`;
  const url = mcpHost(f.url);
  if ("error" in url) out.url = url.error;
  return out;
}

/** 在終端機以 OAuth 登入的指令 */
export const mcpLoginCommand = (env: string, server: string): string => `uran env mcp login ${env} ${server}`;

/** 環境的 MCP Server 開放的網域 */
export const mcpHosts = (e: { mcp: readonly McpServerView[] }): string[] => [
  ...new Set(
    e.mcp.flatMap((s) => {
      const r = mcpHost(s.url);
      return "host" in r ? [r.host] : [];
    }),
  ),
];
