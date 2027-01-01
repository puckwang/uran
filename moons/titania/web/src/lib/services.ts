// 系統頁的服務 (容器)：短用途、做什麼、為什麼要有、網路。不認得的服務沒有說明。
// 內容要與 docs/architecture.md 的「元件」「網路」一致。

import type { LogSource } from "../api/types";

export interface Service {
  /** 短用途 (內部代號看不出用途) */
  role: string;
  /** 做什麼 */
  about: string;
  /** 為什麼要有這個容器 */
  why: string;
  /** 自己的網路能到哪裡 */
  net: string;
}

const INTERNAL = "只有內部網路，不能直接連外";
const OUT = "可以連外";
const NONE = "沒有網路";

const SERVICES: Record<string, Service> = {
  egress: { role: "對外連線", about: "Agent 對外連線的 proxy (Squid)，依環境的網域白名單放行，並記錄連線", why: "Agent 沒有直接對外的網路，送得出資料的地方只有白名單", net: OUT },
  portia: { role: "套件 proxy", about: "下載套件的 proxy (npm、NuGet、PyPI)，依套件白名單放行並記錄", why: "擋下沒核准的套件；私有 registry 的憑證只在這裡，Agent 拿不到", net: OUT },
  miranda: { role: "MCP relay", about: "Agent 與 uran core 之間的 MCP relay (任務、GitLab 等 tool)", why: "Agent 連不到主機，請求先在這裡檢查格式，再由 core 驗證", net: INTERNAL },
  oberon: { role: "GitLab", about: "GitLab connector：輪詢 To-Do、clone、留言、push", why: "唯一持有 GitLab bot token 的容器，Agent 拿不到 token", net: INTERNAL },
  "egress-oberon": { role: "GitLab 連線", about: "oberon 專用的對外 proxy，只能連到設定的 GitLab", why: "持有 token 的 oberon 連不到 GitLab 以外的地方", net: OUT },
  "oberon-github": { role: "GitHub", about: "GitHub connector：以 GitHub App 的身分 clone、push、開 PR", why: "Agent 拿不到 GitHub 的 token；App 的私鑰留在主機", net: INTERNAL },
  "egress-github": { role: "GitHub 連線", about: "oberon-github 專用的對外 proxy，只能連到 github.com 與 api.github.com", why: "持有 token 的 oberon-github 連不到 GitHub 以外的地方", net: OUT },
  "github-fetch": { role: "GitHub 下載", about: "下載 GitHub 上的 Skill 與 plugin，做完就移除", why: "下載的內容不可信，和持有 token 的容器分開", net: INTERNAL },
  "egress-github-fetch": { role: "GitHub 下載連線", about: "github-fetch 專用的對外 proxy，只能連到 github.com", why: "下載時連不到 github.com 以外的地方", net: OUT },
  cressida: { role: "套件檢查", about: "檢查 lockfile 的漏洞、授權與來源，並查套件的下載數等資料", why: "內容不可信，和持有 token 的容器分開", net: INTERNAL },
  "egress-cressida": { role: "套件檢查連線", about: "cressida 專用的對外 proxy，只能連到漏洞與套件資料的來源", why: "檢查套件時連不到其他地方", net: OUT },
  telemetry: { role: "Agent 稽核", about: "接收 Claude Code 的稽核紀錄 (OpenTelemetry)", why: "紀錄存在 Agent 碰不到的地方，不能事後竄改", net: INTERNAL },
  audit: { role: "連線稽核", about: "接收每個對外 proxy 的連線紀錄", why: "放在 Agent 連不到的網路，不能偽造連線紀錄", net: INTERNAL },
  "audit-report": { role: "稽核報表", about: "產生稽核報表，做完就移除", why: "只能讀稽核紀錄，不能修改", net: NONE },
  titania: { role: "WebUI", about: "WebUI 的伺服器，就是你現在看的畫面", why: "處理瀏覽器請求的程式與主機分開，資料與操作都要經過 core", net: `${NONE}，瀏覽器的連線由 core 轉送` },
  umbriel: { role: "HTTPS 轉送", about: "處理 https://<名稱>.localhost 的連線，轉到 Agent 容器的 port；有 HTTPS 轉送時才執行", why: "Agent 網頁的流量不可信，和主機、WebUI 分開處理", net: `${NONE}，瀏覽器的連線由 core 轉送` },
  db: { role: "資料庫", about: "開發用的 PostgreSQL (選用)", why: "讓 Agent 開發與測試時有資料庫可用，不必連到你的資料庫", net: INTERNAL },
  "db-relay": { role: "資料庫轉接", about: "有主庫與備庫時，備庫那邊的 Agent 經這裡連到主庫；連不上時改接自己的備庫", why: "Agent 照舊連 db，不必知道主庫在哪一台", net: INTERNAL },
  uplink: { role: "對外網路的出口", about: "設定跟著另一台 uran、對外網路也由它提供時，這台所有的對外 proxy 都交給這裡，由主機的 core 經 SSH 送過去", why: "這台的容器沒有自己的對外路由，只剩這一條", net: INTERNAL },
  outlet: { role: "其他主機的入口", about: "其他主機的對外連線由這裡進來，標明是哪一台後交給 egress-hosts", why: "其他主機的流量不可信，只能到 egress-hosts，連不到這台的其他容器", net: INTERNAL },
  "egress-hosts": { role: "其他主機連線", about: "替其他主機連出去的 proxy，依這台的白名單放行並記錄是哪一台", why: "和這台 Agent 的對外 proxy 分開，互不影響", net: OUT },
  "agent-edit": { role: "編輯 Claude 設定", about: "編輯 Claude 設定的暫時容器 (uran agent --edit-claude)", why: "平常 Agent 只能讀 Claude 設定，只有這裡可以改", net: INTERNAL },
  "env-store": { role: "寫入環境元件", about: "把你選的 Node.js、Python 等版本存成環境元件，做完就移除", why: "元件給 Agent 時是唯讀的，寫入要另外的容器", net: NONE },
  "env-owner": { role: "修正元件的擁有者", about: "環境元件的存放處擁有者不對時改回來，做完就移除", why: "修改擁有者要多一項權限，只給這個容器", net: NONE },
  "vm-owner": { role: "準備 Agent 檔案的存放處", about: "把虛擬機裡新的存放處交給 Agent 的帳號，做完就移除", why: "修改擁有者要多一項權限，只給這個容器", net: NONE },
  "vm-files": { role: "搬移 Agent 的檔案", about: "在 Mac 與虛擬機之間複製一個 Agent 的檔案並核對，做完就移除", why: "要同時讀寫兩邊，只在 Agent 都停止時執行", net: NONE },
  "env-tags": { role: "查詢版本", about: "查詢官方 image 有哪些版本，做完就移除", why: "查版本要連外，不用 Agent 的容器去連", net: INTERNAL },
  "env-rust": { role: "安裝 Rust 元件", about: "補裝你選的 Rust 元件，做完就移除", why: "安裝要連外，不用 Agent 的容器去連", net: INTERNAL },
  "egress-components": { role: "環境元件連線", about: "查版本與安裝 Rust 元件專用的對外 proxy，只能連到官方的來源", why: "安裝元件時連不到其他地方", net: OUT },
};
const AGENT: Service = { role: "Agent", about: "Claude Code 在這裡執行，同一個環境的 Agent 共用", why: "把 Agent 和你的電腦隔開，只看得到 workspace 與自己的 home", net: INTERNAL };
const SSH: Service = { role: "SSH 簽章", about: "持有 SSH 私鑰，在 Agent 登入主機時代為簽章 (ssh-agent)", why: "Agent 可以登入你指定的主機，但讀不到私鑰", net: NONE };

const ENV = /^(agent-env|ssh)-([a-z][a-z0-9-]{0,31})$/;

/** agent、ssh 容器所屬的環境；其他服務為 null */
export function serviceEnv(name: string): { kind: "agent" | "ssh"; env: string } | null {
  if (name === "agent") return { kind: "agent", env: "default" };
  const m = ENV.exec(name);
  return m ? { kind: m[1] === "ssh" ? "ssh" : "agent", env: m[2]! } : null;
}

/** 名稱完全相等才採用；agent、agent-env-<環境>、ssh-<環境> 共用說明；其他回 null */
export function serviceInfo(name: string): Service | null {
  if (Object.prototype.hasOwnProperty.call(SERVICES, name)) return SERVICES[name]!;
  const env = serviceEnv(name);
  return env ? (env.kind === "ssh" ? SSH : AGENT) : null;
}

/** 看得到 log 的服務 */
const LOG_SOURCES: readonly LogSource[] = ["egress", "portia", "db", "audit", "telemetry", "miranda", "oberon", "egress-oberon", "agent", "titania", "tasks", "daemon"];
export const isLogSource = (s: string): s is LogSource => (LOG_SOURCES as readonly string[]).includes(s);
