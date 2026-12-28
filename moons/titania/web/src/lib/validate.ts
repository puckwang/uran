// 表單送出前的格式檢查：與 moons/titania/proto (text.rs、domain.rs) 相同的規則，只用來提早提示；
// 結果以伺服器為準。回傳 null 表示通過，否則為錯誤訊息。

import { ECOSYSTEMS, type Ecosystem } from "../api/types";
import { isBidi, isControl, isInvisible, isZeroWidth } from "./text";

export type Check = string | null;

const chars = (s: string): string[] => Array.from(s);
export const utf8Bytes = (s: string): number => new TextEncoder().encode(s).length;

/**
 * 送出前轉成 NFC (macOS 檔名、PDF 等複製來的文字常不是，畫面上看不出來)；伺服器只收 NFC，不替使用者改。
 * 只用在文字內容，不用在密碼、秘密與名稱
 */
export const nfc = (s: string): string => s.normalize("NFC");

/** check_text：控制字元、bidi、零寬字元、換行、NFC */
export function checkText(s: string, allowNewline: boolean): Check {
  for (const c of chars(s)) {
    if (c === "\n") {
      if (!allowNewline) return "不可換行";
    } else if (isControl(c)) {
      return "不可包含控制字元";
    } else if (isBidi(c)) {
      return "不可包含 bidi 控制字元";
    } else if (isZeroWidth(c)) {
      return "不可包含零寬字元";
    } else if (isInvisible(c)) {
      return "不可包含看不見的字元";
    }
  }
  if (s !== s.normalize("NFC")) return "需為 Unicode NFC";
  return null;
}

export function checkUsername(s: string): Check {
  return /^[a-z][a-z0-9-]{2,31}$/.test(s) ? null : "3 到 32 個字元：小寫英文字母開頭，只能用 a-z、0-9、-";
}

export function checkPassword(s: string): Check {
  const n = chars(s).length;
  if (n < 12 || n > 128) return "12 到 128 個字元";
  return chars(s).some(isControl) ? "不可包含控制字元" : null;
}

/** Rust `str::trim` 去掉的字元 (Unicode White_Space)；與 JS `trim` 不同 (含 U+0085、不含 U+FEFF) */
export const RUST_BLANK = /^[\t\n\v\f\r \u0085\u00A0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000]*$/u;

export const checkTaskTitle = (s: string): Check => checkTitle(s, 200);

/** GitLab 的 MR、Issue 標題：上限同 GitLab (255)，其他同任務標題 */
export const checkGitlabTitle = (s: string): Check => checkTitle(s, 255);

function checkTitle(s: string, max: number): Check {
  const n = chars(s).length;
  if (n < 1 || n > max) return `1 到 ${max} 個字元`;
  if (RUST_BLANK.test(s)) return "不可只有空白";
  return checkText(s, false);
}

export const TASK_BODY_MAX_BYTES = 65536;

export function checkTaskBody(s: string): Check {
  if (utf8Bytes(s) > TASK_BODY_MAX_BYTES) return "不可超過 65536 bytes";
  return checkText(s, true);
}

/** GitLab 的留言與描述 (proto 的 Body)：同任務內文，另可用 tab */
export const checkNoteBody = (s: string): Check => checkTaskBody(s.replace(/\t/g, " "));

export function checkAuditQuery(s: string): Check {
  if (chars(s).length > 100) return "不可超過 100 個字元";
  return checkText(s, false);
}

// ---- 網域 (domain.rs 的 parse_web_domain + parse_domain) ----

const WILDCARD_DNS = [
  "nip.io",
  "sslip.io",
  "xip.io",
  "traefik.me",
  "localtest.me",
  "lvh.me",
  "vcap.me",
  "lacolhost.com",
  "local.gd",
  "nip.direct",
];
const SECOND_LEVEL = ["com", "co", "net", "org", "gov", "edu", "ac", "ne", "or", "go", "idv", "gr", "ed"];
const PRIVATE_TLDS = ["internal", "localhost", "local", "arpa", "lan", "home", "corp"];

const LOCAL_SUFFIXES = ["localhost", "invalid", "docker.internal", "containers.internal", "lima.internal", "orb.internal", "orb.local", "rancher-desktop.internal", "minikube.internal", "dns.podman", "metadata.google.internal"];
const HONEY_HOSTS = ["db.internal", "git.internal", "registry.internal", "api.internal", "llm.internal", "pypi.internal"];
const INTERNAL_PORTS = [3128, 5140];

/** 白名單項目拆成網域與 port；沒有寫 port 時為 null (80 與 443) */
export function splitPort(entry: string): { host: string; port: number | null } {
  const m = /^(.*):([0-9]{1,5})$/.exec(entry);
  return m ? { host: m[1] ?? "", port: Number(m[2]) } : { host: entry, port: null };
}

const isIp = (host: string) => /^[0-9]{1,3}(\.[0-9]{1,3}){3}$/.test(host);

/** 只放行單一主機的項目能連的 port：`host:port`，或只寫 IP (80 與 443)；網域為 null (domain.rs 的 exact_host) */
export function exactPorts(entry: string): number[] | null {
  const { host, port } = splitPort(entry);
  return port !== null ? [port] : isIp(host) ? [80, 443] : null;
}

function checkIp(host: string): Check {
  const parts = host.split(".");
  if (parts.some((x) => String(Number(x)) !== x || Number(x) > 255)) return "IP 位址不正確";
  const [a = 0, b = 0, c = 0] = parts.map(Number);
  if (a === 0 || a === 127 || a >= 224 || (a === 169 && b === 254) || (a === 10 && b === 231 && c === 0) || host === "100.100.100.200") return "不可使用本機、雲端 metadata 或 uran 內部的位址";
  return null;
}

/** 一個主機的一個 TCP port (domain.rs 的 parse_host_port) */
function checkAllowPort(host: string, port: string): Check {
  if (!/^[1-9][0-9]{0,4}$/.test(port) || Number(port) > 65535) return "port 要是 1 到 65535";
  if (INTERNAL_PORTS.includes(Number(port))) return "3128 與 5140 是 uran 內部服務的 port";
  if (isIp(host)) return checkIp(host);
  if (host.includes(":") || host.startsWith("[")) return "不支援 IPv6 位址，請用名稱";
  const labels = host.split(".");
  const bad = checkLabels(host, labels);
  if (bad) return bad;
  if (!/[a-z]/.test(labels[labels.length - 1] ?? "")) return "IP 位址不正確";
  if (LOCAL_SUFFIXES.some((s) => host === s || host.endsWith(`.${s}`))) return "不可使用本機、容器引擎或 uran 內部的名稱";
  if (HONEY_HOSTS.includes(host)) return "這個名稱是誘餌檔使用的假主機";
  return checkPublic(host, labels) ?? (`${host}:${port}`.length > 254 ? "網域過長或以 . 結尾" : null);
}

function checkLabels(body: string, labels: string[]): Check {
  if (body === "" || body.length > 253 || body.endsWith(".")) return "網域過長或以 . 結尾";
  const labelOk = (l: string) => /^[a-z0-9-]{1,63}$/.test(l) && !l.startsWith("-") && !l.endsWith("-");
  if (!labels.every(labelOk)) return "只能用 a-z、0-9、- (國際化網域請轉成 xn--)";
  return labels.length < 2 ? "不可只有頂級網域" : null;
}

function checkPublic(body: string, labels: string[]): Check {
  if (labels.length === 2 && SECOND_LEVEL.includes(labels[0] ?? "") && labels[1]?.length === 2) return "不可使用公共後綴";
  if (WILDCARD_DNS.some((w) => body === w || body.endsWith(`.${w}`))) return "不可使用萬用 DNS 網域";
  return null;
}

/** 網域或 IP (80、443)，或 `host:port` (單一主機的一個 TCP port，可用 IP 與內網名稱) */
export function checkDomain(input: string): Check {
  if (input === "" || input.startsWith(".") || input !== input.trim() || input !== input.toLowerCase()) {
    return "輸入小寫網域，不含空白、不以 . 開頭";
  }
  const colon = input.lastIndexOf(":");
  if (colon >= 0) return checkAllowPort(input.slice(0, colon), input.slice(colon + 1));
  if (isIp(input)) return checkIp(input);
  const labels = input.split(".");
  const bad = checkLabels(input, labels);
  if (bad) return bad;
  const tld = labels[labels.length - 1] ?? "";
  if (!/[a-z]/.test(tld)) return "IP 位址不正確";
  if (LOCAL_SUFFIXES.some((x) => input === x || input.endsWith(`.${x}`))) return "不可使用本機或私有網域";
  if (PRIVATE_TLDS.includes(tld)) return "要用內網名稱時請寫明 port，例如 nas.lan:22";
  return checkPublic(input, labels);
}

// ---- 套件 (domain.rs 的 parse_package) ----

export function isEcosystem(s: string): s is Ecosystem {
  return (ECOSYSTEMS as readonly string[]).includes(s);
}

export function checkPackage(eco: string, name: string): Check {
  if (!isEcosystem(eco)) return "生態系需為 npm、nuget 或 pypi";
  // npm 區分大小寫 (JSONStream 與 jsonstream 是不同套件)，原樣送出
  const ok = eco === "npm" ? /^[A-Za-z0-9@/._~*-]+$/ : /^[A-Za-z0-9._*-]+$/;
  if (name.length < 1 || name.length > 214 || !ok.test(name)) {
    return eco === "npm" ? "1 到 214 個字元：A-Z、a-z、0-9、@ / . _ ~ * -" : "1 到 214 個字元：A-Z、a-z、0-9、. _ * -";
  }
  return null;
}

// ---- auto、學習模式 ----

/** 轉送的主機 port：1024 到 65535 的整數 (只收半形數字；特權 port 不轉送，同 uran forward) */
export function checkHostPort(s: string): Check {
  return /^[0-9]{4,5}$/.test(s) && Number(s) >= 1024 && Number(s) <= 65535 ? null : "1024 到 65535";
}

/** 轉送的 HTTPS 名稱 (`<名稱>.localhost`；同 proto 的 `HttpsName`) */
export function checkHttpsName(s: string): Check {
  return /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(s) && !s.startsWith("xn--") ? null : "1 到 63 個字元：a-z、0-9、-，頭尾不能是 -";
}

/** 分鐘數：1..=max 的整數 (只收半形數字) */
export function checkMinutes(s: string, max: number): Check {
  return /^[0-9]{1,4}$/.test(s) && Number(s) >= 1 && Number(s) <= max ? null : `1 到 ${max} 分鐘`;
}
