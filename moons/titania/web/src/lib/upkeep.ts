// 設定的維護類分頁：私有 registry (順序、放寬的判斷、新增表單的檢查)、Repo 的清單。
// 檢查只用來提早提示；完整規則 (網址的正規化、禁止的位址、CA 的內容) 以 core 為準 (`uran package upstream`)。

import type { RepoEntry, UpstreamAuth, UpstreamEcosystem, UpstreamView } from "../api/types";

/** 公有 registry 在順序中的名稱 */
export const PUBLIC = "public";
const MAX_URL = 256;
const MAX_CREDENTIAL = 4095;
const MAX_CA = 64 * 1024;

/** 可見 ASCII (0x21–0x7E)：網址、憑證 */
const VISIBLE = /^[!-~]+$/;
/** PEM：可見 ASCII、空白與換行 */
const PEM_CHARS = /^[ -~\r\n]*$/;

/** 某個生態系的上游，依順序 */
export function upstreamsOf(list: readonly UpstreamView[], eco: UpstreamEcosystem): UpstreamView[] {
  return list.filter((u) => u.ecosystem === eco).sort((a, b) => a.position - b.position);
}

/** 第 `i` 個移動 `delta` (-1 上移、1 下移) 後的名稱；超出範圍時為 null */
export function moveName(names: readonly string[], i: number, delta: -1 | 1): string[] | null {
  const j = i + delta;
  if (i < 0 || i >= names.length || j < 0 || j >= names.length) return null;
  const out = [...names];
  [out[i], out[j]] = [out[j]!, out[i]!];
  return out;
}

/** 公有 registry 排在任何私有之前 (別人可在公有 registry 註冊同名套件)；同 core 的 `public_shadows_private` */
export function publicShadowsPrivate(names: readonly string[]): boolean {
  const i = names.indexOf(PUBLIC);
  return i >= 0 && names.slice(i + 1).some((n) => n !== PUBLIC);
}

/** 移除 `name` 是否放寬：私有 registry 的套件名稱改由公有 registry 解析 (公有仍在，或清單變空回到預設)；同 core 的 `remove` */
export function removeWidens(names: readonly string[], name: string): boolean {
  if (name === PUBLIC || !names.includes(name)) return false;
  const rest = names.filter((n) => n !== name);
  return rest.length === 0 || rest.includes(PUBLIC);
}

/** 生態系可用的認證方式 (apikey 只限 NuGet) */
export function authOptions(eco: UpstreamEcosystem): UpstreamAuth[] {
  return eco === "nuget" ? ["none", "basic", "bearer", "apikey"] : ["none", "basic", "bearer"];
}

export const AUTH_LABEL: Record<UpstreamAuth, string> = {
  none: "無",
  basic: "Basic",
  bearer: "Bearer",
  apikey: "API key",
};

export function checkUpstreamName(s: string): string | null {
  if (!/^[a-z0-9][a-z0-9-]{0,31}$/.test(s)) return "1 到 32 個字元：小寫英數字開頭，只能用 a-z、0-9、-";
  if (s === PUBLIC) return "public 是公有 registry 的名稱";
  return null;
}

export function checkUpstreamUrl(eco: UpstreamEcosystem, url: string, allowHttp: boolean): string | null {
  if (url.length < 1 || url.length > MAX_URL || !VISIBLE.test(url)) return `1 到 ${MAX_URL} 個可見 ASCII 字元，不含空白`;
  if (url.startsWith("http://")) {
    if (!allowHttp) return "http 要勾選「允許 http」";
  } else if (!url.startsWith("https://")) {
    return "以 https:// 開頭";
  }
  if (/[?#@]/.test(url)) return "不可含帳密、query 或 fragment";
  if (eco === "nuget" && !url.endsWith(".json")) return "NuGet 要填 service index (…/index.json)";
  return null;
}

export function checkCredential(auth: UpstreamAuth, value: string): string | null {
  if (auth === "none") return null;
  if (value.length < 1 || value.length > MAX_CREDENTIAL || !VISIBLE.test(value)) return `1 到 ${MAX_CREDENTIAL} 個可見 ASCII 字元，不含空白`;
  if (auth === "basic" && !/^[^:]+:/.test(value)) return "格式為 帳號:密碼";
  return null;
}

/** 憑證欄位的說明與 placeholder：依生態系與認證方式說明怎麼取得、填什麼格式 (以 Nexus 為例) */
export function credentialHint(eco: UpstreamEcosystem, auth: UpstreamAuth): { help: string; placeholder: string } {
  switch (auth) {
    case "basic":
      return {
        help: "填 帳號:密碼，建議用只有讀取權限的帳號。\nNexus Pro 可改填 User Token 的 name code:pass code，不必存密碼。",
        placeholder: "帳號:密碼",
      };
    case "bearer":
      return eco === "npm"
        ? {
            help: "npm token。Nexus 的取得方式：\n1. 管理員在 Security → Realms 啟用 npm Bearer Token Realm。\n2. 在連得到 Nexus 的電腦執行 npm login --registry=<網址> --auth-type=legacy。\n3. 複製 ~/.npmrc 裡 _authToken= 後面的整串值 (NpmToken.…)。\n撤銷：npm logout --registry=<網址>。",
            placeholder: "NpmToken.…",
          }
        : { help: "registry 發給的 token，以 Authorization: Bearer 送出。", placeholder: "token" };
    case "apikey":
      return {
        help: "以 X-NuGet-ApiKey 標頭送出。Nexus：使用者選單 → NuGet API Key。\n這個 key 給上傳用，Nexus 不一定接受以它讀取；讀不到時改用 Basic。",
        placeholder: "API key",
      };
    case "none":
      return { help: "", placeholder: "" };
  }
}

export function checkCa(pem: string): string | null {
  if (pem === "") return null;
  if (new TextEncoder().encode(pem).length > MAX_CA) return "不可超過 64 KiB";
  if (!PEM_CHARS.test(pem)) return "只能有 ASCII 字元";
  if (pem.includes("PRIVATE KEY")) return "不可含私鑰";
  if (!pem.includes("-----BEGIN CERTIFICATE-----") || !pem.includes("-----END CERTIFICATE-----")) return "需為 PEM 憑證 (BEGIN／END CERTIFICATE)";
  return null;
}

export interface UpstreamForm {
  ecosystem: UpstreamEcosystem;
  name: string;
  url: string;
  auth: UpstreamAuth;
  credential: string;
  ca: string;
  allowHttp: boolean;
  /** redirect 到公有 registry 時改查下一個上游 (`public_redirect = next`) */
  redirectNext: boolean;
}

export const EMPTY_UPSTREAM: UpstreamForm = { ecosystem: "npm", name: "", url: "", auth: "none", credential: "", ca: "", allowHttp: false, redirectNext: false };

/** 新增表單的檢查：欄位 → 錯誤 (null 為通過) */
export function checkUpstreamForm(f: UpstreamForm): Record<string, string | null> {
  return {
    name: checkUpstreamName(f.name),
    url: checkUpstreamUrl(f.ecosystem, f.url, f.allowHttp),
    auth: authOptions(f.ecosystem).includes(f.auth) ? null : "API key 只限 NuGet",
    credential: checkCredential(f.auth, f.credential),
    ca: checkCa(f.ca),
  };
}

/** POST /api/settings/upstreams 的 body：auth 為 none 時不帶憑證；CA 空白、不允許 http、redirect 照預設拒絕時省略 */
export function upstreamBody(f: UpstreamForm): Record<string, string | boolean> {
  const body: Record<string, string | boolean> = { ecosystem: f.ecosystem, name: f.name, url: f.url, auth: f.auth };
  if (f.auth !== "none") body.credential = f.credential;
  if (f.ca !== "") body.ca = f.ca;
  if (f.allowHttp) body.allow_http = true;
  if (f.redirectNext) body.public_redirect = "next";
  return body;
}

/** 以明文 http 連線 */
export const isPlainHttp = (f: Pick<UpstreamForm, "url" | "allowHttp">): boolean => f.allowHttp && f.url.startsWith("http://");

/** Repo 清單：依 Agent、路徑排序 (不改動路徑，刪除時原樣送出) */
export function sortRepos(list: readonly RepoEntry[]): RepoEntry[] {
  const cmp = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
  return [...list].sort((a, b) => cmp(a.agent, b.agent) || cmp(a.path, b.path));
}
