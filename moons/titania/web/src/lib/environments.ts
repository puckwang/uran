// 環境的清單 (網域、套件) 與全域白名單的關係：放寬的比較、加入全域白名單對哪些環境沒有作用；純函式 (可單元測試)

import { ECOSYSTEMS, type Ecosystem, type EnvironmentView, type LearnCandidate, type NetworkEntry, type PackageEntry } from "../api/types";
import { mcpHosts } from "./envMcp";
import { exactPorts, splitPort } from "./validate";

export type EnvLists = Pick<EnvironmentView, "domains_mode" | "domains" | "packages_mode" | Ecosystem>;

const KINDS = ["domains", ...ECOSYSTEMS] as const;
const LABEL: Record<(typeof KINDS)[number], string> = { domains: "網域", npm: "npm", nuget: "NuGet", pypi: "PyPI" };
const modeOf = (e: EnvLists, k: (typeof KINDS)[number]) => (k === "domains" ? e.domains_mode : e.packages_mode);
/** 有作用的自己的清單 (繼承全域時不使用) */
const own = (e: EnvLists, k: (typeof KINDS)[number]): readonly string[] => (modeOf(e, k) === "inherit" ? [] : e[k]);
const usesGlobal = (e: EnvLists, k: (typeof KINDS)[number]) => modeOf(e, k) !== "ignore";

/** 從「只用自己的」改成也用全域白名單的種類 */
function addedGlobal(before: EnvLists, after: EnvLists): string[] {
  const added = (k: (typeof KINDS)[number]) => !usesGlobal(before, k) && usesGlobal(after, k);
  return [added("domains") ? "全域的網域白名單" : "", added("npm") ? "全域的套件白名單" : ""].filter(Boolean);
}

/** 能登入的 `帳號@主機:port` (多把 key 可以有同一個目的地；暫停的不算) */
export const sshLogins = (e: Pick<EnvironmentView, "ssh">): string[] => [...new Set(e.ssh.filter((k) => !k.paused).flatMap((k) => k.destinations))];

/** 儲存環境前要確認的放寬 (同全域白名單與 CLI 的 `--yes`)：改成也用全域白名單、新增含子網域或 `*` 的項目 */
export function wideAdditions(before: EnvLists, after: EnvLists): string[] {
  const wide = (k: (typeof KINDS)[number], x: string) => (k === "domains" ? x.startsWith(".") || exactPorts(x) !== null : x.includes("*"));
  return [...addedGlobal(before, after), ...KINDS.flatMap((k) => own(after, k).filter((x) => wide(k, x) && !own(before, k).includes(x)).map((x) => (k === "domains" ? (x.startsWith(".") ? `${x} (含子網域)` : `${x} (任何 TCP 連線)`) : `${LABEL[k]} ${x}`)))];
}

/** 列出的項目最多幾個 */
const MAX_LISTED = 5;

type MoveEnv = EnvLists & Pick<EnvironmentView, "name" | "ssh" | "secrets" | "secret_files" | "mcp">;

/**
 * Agent 從 `from` 換到 `to` 多出來的範圍 (儲存前確認)。前端沒有讀全域白名單，`to` 自己的項目可能已在其中，
 * 寧可多問；讀不到其中一個環境時也要確認
 */
export function moveWidens(from: MoveEnv | undefined, to: MoveEnv | undefined): string[] {
  if (!from || !to) return ["可能多出的網域與套件 (讀不到環境的設定)"];
  return [
    ...addedGlobal(from, to),
    ...KINDS.flatMap((k) => {
      const more = own(to, k).filter((x) => !own(from, k).includes(x));
      return more.length === 0 ? [] : [`${LABEL[k]} ${more.slice(0, MAX_LISTED).join("、")}${more.length > MAX_LISTED ? ` 等 ${more.length} 個` : ""}`];
    }),
    ...mcpHosts(to).filter((x) => !mcpHosts(from).includes(x) && !own(from, "domains").some((d) => covers(d, x))).map((x) => `MCP Server 的網域 ${x}`),
    ...sshLogins(to).filter((x) => !sshLogins(from).includes(x)).map((x) => `SSH 登入 ${x}`),
    // 同名的值可能不同：換了環境就列出
    ...(from.name === to.name ? [] : [...to.secrets.filter((s) => !s.paused).map((s) => `Agent 的 Secret ${s.name}`), ...to.secret_files.filter((f) => !f.paused).map((f) => `機密檔案 ${f.name}`)]),
  ];
}

/** 含子網域的項目也涵蓋網域本身；只寫 IP 的項目也涵蓋它的 80、443 (`10.0.0.5` 涵蓋 `10.0.0.5:80`) */
const covers = (entry: string, domain: string) =>
  entry.startsWith(".") ? domain === entry.slice(1) || domain.endsWith(entry) : domain === entry || (splitPort(domain).host === entry && (exactPorts(entry) ?? []).includes(splitPort(domain).port ?? 0));

/** 網域是否已被白名單涵蓋 (含子網域的項目以 `.` 開頭，也涵蓋網域本身)；只有暫停中的項目涵蓋時為 `paused` */
export function domainCovered(domain: string, list: readonly NetworkEntry[] | null | undefined): boolean | "paused" {
  const hit = (list ?? []).filter((e) => covers(e.domain, domain));
  return hit.some((e) => !e.paused) || (hit.length > 0 && "paused");
}

/** 環境自己的清單已允許這個網域 */
export const envHasDomain = (e: EnvLists, domain: string): boolean => own(e, "domains").some((x) => covers(x, domain));
/** 環境自己的清單已允許這個套件 */
export const envHasPackage = (e: EnvLists, eco: Ecosystem, name: string): boolean => own(e, eco).some((x) => coversPackage(eco, x, name));

/** 名稱的寫法照各 registry 的規則 (同 core 的 `fold_name`)：NuGet 不分大小寫；PyPI 另把連續的 `-_.` 當成一個 `-`，去掉頭尾的 */
const fold = (eco: Ecosystem, s: string) =>
  eco === "npm" ? s : eco === "nuget" ? s.toLowerCase() : s.toLowerCase().replace(/[-_.]+/g, "-").replace(/^-|-$/g, "");

/** `*` 為任意字元；逐段找，不用 regex (pattern 可以有很多個 `*`) */
function coversPackage(eco: Ecosystem, pattern: string, name: string): boolean {
  const [head = "", ...rest] = fold(eco, pattern).split("*");
  const text = fold(eco, name);
  if (rest.length === 0) return head === text;
  const tail = rest.pop() ?? "";
  if (!text.startsWith(head) || !text.endsWith(tail) || text.length < head.length + tail.length) return false;
  let at = head.length;
  for (const part of rest) {
    const found = text.indexOf(part, at);
    if (found < 0) return false;
    at = found + part.length;
  }
  return at <= text.length - tail.length;
}

/** 套件是否已被全域白名單涵蓋；只有暫停中的項目涵蓋時為 `paused` */
export function packageCovered(eco: Ecosystem, name: string, list: readonly PackageEntry[] | null | undefined): boolean | "paused" {
  const hit = (list ?? []).filter((p) => p.ecosystem === eco && coversPackage(eco, p.name, name));
  return hit.some((p) => !p.paused) || (hit.length > 0 && "paused");
}

/** 加入全域白名單後仍會被擋的環境：下載過這個套件，但只用自己的清單 */
export function unaffectedEnvs(c: Pick<LearnCandidate, "ecosystem" | "name" | "clients">, envs: readonly EnvironmentView[]): string[] {
  return envs.filter((e) => c.clients.includes(e.name) && e.packages_mode === "ignore" && !envHasPackage(e, c.ecosystem, c.name)).map((e) => e.name);
}
