// 系統頁：每個服務 (容器) 的用途說明；不認得的服務沒有說明

const ABOUT: Record<string, string> = {
  egress: "對外連線的 proxy (Squid)，依環境的網域白名單放行，並記錄連線",
  portia: "套件 proxy (npm、NuGet、PyPI)，依白名單下載並記錄",
  miranda: "agent 與 uran core 之間的 MCP relay (Task List、GitLab 等 tool)",
  oberon: "GitLab connector，唯一持有 bot token；輪詢 To-Do、clone、留言、push",
  "egress-oberon": "oberon 專用的對外 proxy，只能連到設定的 GitLab",
  "oberon-github": "GitHub connector，以 GitHub App 的身分 clone、push、開 PR；App 的私鑰留在主機",
  "egress-github": "oberon-github 專用的對外 proxy，只能連到 github.com 與 api.github.com",
  "github-fetch": "下載 GitHub 上的 Skill 與 plugin (一次性，不持有 token)",
  "egress-github-fetch": "github-fetch 專用的對外 proxy，只能連到 github.com",
  telemetry: "稽核紀錄的接收端 (Claude Code 的 OpenTelemetry、egress 的連線紀錄)",
  audit: "稽核紀錄的接收端 (Claude Code 的 OpenTelemetry、egress 的連線紀錄)",
  titania: "WebUI 伺服器 (沒有網路，由 core 轉送連線)",
  db: "開發用 PostgreSQL (選用)",
  "agent-edit": "編輯使用者層級 Claude 設定的暫時容器 (uran agent --edit-claude)",
};
const AGENT = "環境的 agent 容器，Claude Code 在這裡執行 (同一個環境的 Agent 共用)";

/** 服務的說明：名稱完全相等才採用 (agent 與 agent-env-<名稱>)；其他回 null */
export function serviceAbout(name: string): string | null {
  if (Object.prototype.hasOwnProperty.call(ABOUT, name)) return ABOUT[name]!;
  if (name === "agent" || /^agent-env-[a-z][a-z0-9-]{0,31}$/.test(name)) return AGENT;
  return null;
}

const ROLE: Record<string, string> = {
  egress: "對外連線",
  "egress-oberon": "GitLab 連線",
  "egress-github": "GitHub 連線",
  portia: "套件 proxy",
  prospero: "稽核",
  audit: "稽核",
  telemetry: "稽核",
  miranda: "MCP relay",
  oberon: "GitLab",
  "oberon-github": "GitHub",
  "github-fetch": "GitHub 下載",
  "egress-github-fetch": "GitHub 下載連線",
  titania: "WebUI",
  db: "資料庫",
  "agent-edit": "編輯 Claude 設定",
};

/** 服務名稱旁的短用途 (內部代號看不出用途)；不認得的為 null */
export function serviceRole(name: string): string | null {
  if (Object.prototype.hasOwnProperty.call(ROLE, name)) return ROLE[name]!;
  if (name === "agent" || /^agent-env-[a-z][a-z0-9-]{0,31}$/.test(name)) return "Agent";
  return null;
}
