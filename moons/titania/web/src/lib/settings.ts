// 設定表單：各分頁的欄位、草稿 (字串或布林) 與目前值的轉換、修改的比對。
// 鍵與型別與 moons/titania/proto/src/settings.rs 的 SETTINGS 相同；能不能改 (writable) 以伺服器為準。

import type { ConfigChange, ConfigEntry, SettingValue } from "../api/types";
import type { Clash } from "../components/Conflict";
import { conflicts, type ServerDraft } from "./serverDraft";
import { checkText, type Check } from "./validate";

export type FormSection = "general" | "agent" | "queue" | "gitlab" | "gitlab-mr" | "gitlab-push" | "github" | "permissions" | "db" | "webui";

export type Kind = { t: "bool" } | { t: "int" } | { t: "text"; mono?: boolean; check?: (s: string) => Check } | { t: "choice"; options: readonly { value: string; label: string }[] } | { t: "list"; inherit?: boolean }
  /** 選項的子集合 (勾選框)；warn 的選項勾選時顯示警告 */
  | { t: "subset"; options: readonly { value: string; label: string; warn?: string }[] }
  /**
   * 三態權限 (允許、詢問、拒絕)：由兩個鍵組成，列的 key 只是名稱 (`gitlab.perm.<操作>`)。
   * 拒絕 = `allow` 關閉；詢問 = 開啟且 `approval` 為 ask；允許 = 開啟且 `approval` 為 auto。沒有 `allow` 時只有允許與詢問
   */
  | { t: "perm"; allow: string | null; approval: string };

export interface Row {
  key: string;
  label: string;
  kind: Kind;
}

export interface Group {
  title: string;
  rows: Row[];
}

const BOOL: Kind = { t: "bool" };
const INT: Kind = { t: "int" };
const TEXT: Kind = { t: "text" };
const MONO: Kind = { t: "text", mono: true };
const LIST: Kind = { t: "list" };

/** `agent.memory` 的下限 (512m，與 core 的 MIN_AGENT_MEMORY 相同) */
const MIN_MEMORY = 512n << 20n;
const SHIFT: Record<string, bigint> = { k: 10n, m: 20n, g: 30n };

/** `agent.memory`：數字＋單位 (k、m、g，必填，小寫)、至少 512m (同 core 的 size_bytes；以 BigInt 換算，不會溢位) */
export function checkMemory(s: string): Check {
  const m = /^([0-9]+)([kmg])$/.exec(s);
  const ok = m !== null && BigInt(m[1]!) << SHIFT[m[2]!]! >= MIN_MEMORY && BigInt(m[1]!) << SHIFT[m[2]!]! < 1n << 64n;
  return ok ? null : "數字加單位 (k、m、g)，至少 512m，例如 8g";
}

/** `agent.cpus`：大於 0、最多 1024 的數字 (只能有數字與小數點，同 core) */
export function checkCpus(s: string): Check {
  const n = Number(s);
  return /^[0-9.]+$/.test(s) && /[0-9]/.test(s) && Number.isFinite(n) && n > 0 && n <= 1024 ? null : "大於 0、最多 1024 的數字，例如 4 或 1.5";
}
/** 未設定時沿用全域 (`gitlab.trigger_users`、`gitlab.trusted_users`) 的清單：清空 = 恢復未設定 (送 null) */
const INHERIT_LIST: Kind = { t: "list", inherit: true };
const choice = (...o: [string, string][]): Kind => ({ t: "choice", options: o.map(([value, label]) => ({ value, label })) });
const POLICY = choice(["deny", "禁止"], ["ask", "詢問"], ["allow", "允許"]);
/** 權限頁的三態 (值同 POLICY，順序與文字同權限的其他列) */
const PERM3 = choice(["allow", "允許"], ["ask", "詢問"], ["deny", "拒絕"]);
/** 一組 Bash 規則的模式 (同 `uran permission`)；mixed 是各條規則以 CLI 設成不同的模式，只顯示 */
const RULE_MODE = choice(["silent", "執行，不通知"], ["notify", "執行並通知"], ["ask", "詢問"], ["deny", "拒絕"]);
/** 規則各自不同時的顯示 (伺服器的 `mixed`) */
export const MIXED_LABEL = "各規則不同";
const perm = (op: string, withSwitch = true, forge = "gitlab"): Kind => ({ t: "perm", allow: withSwitch ? `${forge}.allow.${op}` : null, approval: `${forge}.approval.${op}` });
/** 三態權限的選項 */
export const PERM_OPTIONS = [
  { value: "allow", label: "允許" },
  { value: "ask", label: "詢問" },
  { value: "deny", label: "拒絕" },
] as const;
const AUDIT_SOURCE = choice(["otel", "OpenTelemetry"], ["hook", "Hook"]);
const LSP: Kind = {
  t: "subset",
  options: [
    { value: "typescript", label: "TypeScript" },
    { value: "python", label: "Python" },
    { value: "csharp", label: "C#", warn: "C# 的 language server 會執行 repo 的 MSBuild 與 .csproj targets (repo 的程式)。Auto 的 untrusted 任務不載入。" },
  ],
};

const DECOY_LOCATIONS: Kind = {
  t: "subset",
  options: [
    { value: "system", label: "系統目錄" },
    { value: "home", label: "agent home (~/.ssh 等)" },
    { value: "root", label: "/root (提權)" },
  ],
};

export const FORMS: Record<FormSection, Group[]> = {
  general: [
    {
      title: "容器",
      rows: [
        { key: "engine", label: "容器引擎", kind: choice(["auto", "auto"], ["podman", "podman"], ["docker", "docker"]) },
        { key: "workspace", label: "Workspace", kind: MONO },
        { key: "updates.check", label: "每天檢查新版本", kind: BOOL },
      ],
    },
    {
      title: "重啟",
      rows: [{ key: "auto_restart", label: "改設定後自動重啟", kind: BOOL }],
    },
  ],
  agent: [
    {
      title: "資源",
      rows: [
        { key: "agent.memory", label: "記憶體", kind: { t: "text", mono: true, check: checkMemory } },
        { key: "agent.cpus", label: "CPU", kind: { t: "text", mono: true, check: checkCpus } },
      ],
    },
    {
      title: "Git",
      rows: [
        { key: "agent.git_user_name", label: "名稱", kind: TEXT },
        { key: "agent.git_user_email", label: "Email", kind: MONO },
      ],
    },
    {
      title: "建置",
      rows: [
        { key: "agent.image_max_age_days", label: "Image 過舊提醒 (天)", kind: INT },
        { key: "agent.npm_min_age_days", label: "npm 冷卻期 (天)", kind: INT },
        { key: "agent.apt_packages", label: "額外 Ubuntu 套件", kind: LIST },
      ],
    },
    {
      title: "Claude Code",
      rows: [
        { key: "agent.telemetry", label: "傳送使用統計", kind: BOOL },
        { key: "agent.audit_source", label: "稽核來源", kind: AUDIT_SOURCE },
        { key: "agent.lsp", label: "LSP 語言", kind: LSP },
      ],
    },
    {
      title: "Git",
      rows: [{ key: "agent.git_discard", label: "reset --hard、clean -fd", kind: POLICY }],
    },
    {
      title: "偵測",
      rows: [
        { key: "agent.decoys", label: "誘餌檔", kind: BOOL },
        { key: "agent.decoy_locations", label: "誘餌位置", kind: DECOY_LOCATIONS },
      ],
    },
    {
      title: "電源",
      rows: [{ key: "agent.prevent_sleep", label: "工作中不休眠 (macOS)", kind: BOOL }],
    },
  ],
  // 任務佇列：從 GitLab 建任務 (觸發、觸發者、不受信任的建立者、輪詢) 與誰能接任務；鍵名同 gitlab.*
  queue: [
    {
      title: "從 GitLab 建任務",
      rows: [
        { key: "gitlab.allow.review_mr", label: "MR 審查", kind: BOOL },
        { key: "gitlab.mr.triggers", label: "MR 的觸發", kind: { t: "subset", options: [{ value: "reviewer", label: "指定 reviewer" }, { value: "mention", label: "@bot" }] } },
        { key: "gitlab.mr.label", label: "MR 的觸發 label", kind: MONO },
        { key: "gitlab.allow.process_issue", label: "Issue 處理", kind: BOOL },
        { key: "gitlab.issue.triggers", label: "Issue 的觸發", kind: { t: "subset", options: [{ value: "assignee", label: "指派" }, { value: "mention", label: "@bot" }] } },
        { key: "gitlab.issue.label", label: "Issue 的觸發 label", kind: MONO },
      ],
    },
    {
      title: "可觸發的人",
      rows: [
        { key: "gitlab.trigger_users", label: "觸發者", kind: LIST },
        { key: "gitlab.mr.trigger_users", label: "MR 的觸發者", kind: INHERIT_LIST },
        { key: "gitlab.issue.trigger_users", label: "Issue 的觸發者", kind: INHERIT_LIST },
      ],
    },
    {
      title: "不受信任的建立者",
      rows: [
        { key: "gitlab.mr.allow_untrusted_creators", label: "MR：接受不信任的建立者", kind: BOOL },
        { key: "gitlab.issue.allow_untrusted_creators", label: "Issue：接受不信任的建立者", kind: BOOL },
      ],
    },
    {
      title: "輪詢與接手",
      rows: [
        { key: "gitlab.poll_interval", label: "輪詢間隔 (秒)", kind: INT },
        { key: "gitlab.perm.claim", label: "接手未指派的任務", kind: perm("claim") },
      ],
    },
  ],
  // GitLab：連線、範圍、信任的使用者 (MR、Issue、push、留言在子項目)
  gitlab: [
    {
      title: "連線",
      rows: [
        { key: "gitlab.enabled", label: "啟用", kind: BOOL },
        { key: "gitlab.url", label: "網址", kind: MONO },
        { key: "gitlab.bot_username", label: "Bot 帳號", kind: MONO },
        { key: "gitlab.mirror_retention_days", label: "mirror 保留天數", kind: INT },
      ],
    },
    {
      title: "範圍",
      rows: [
        { key: "gitlab.projects", label: "專案", kind: LIST },
        { key: "gitlab.groups", label: "群組", kind: LIST },
        { key: "gitlab.exclude.projects", label: "排除的專案", kind: LIST },
        { key: "gitlab.exclude.groups", label: "排除的群組", kind: LIST },
        { key: "gitlab.trusted_users", label: "信任的使用者", kind: LIST },
      ],
    },
  ],
  "gitlab-mr": [
    {
      title: "MR",
      rows: [
        { key: "gitlab.mr.max_changed_files", label: "變更檔案上限", kind: INT },
        { key: "gitlab.mr.large_mr", label: "超過上限時", kind: choice(["skip", "略過"], ["ask", "詢問"], ["review", "審查"]) },
        { key: "gitlab.mr.max_related", label: "相關 MR 上限", kind: INT },
        { key: "gitlab.mr.comment_draft", label: "留言先存成 draft", kind: BOOL },
        { key: "gitlab.mr.reviewed_note", label: "「審查完成」留言", kind: BOOL },
        { key: "gitlab.mr.trusted_users", label: "信任的使用者", kind: INHERIT_LIST },
      ],
    },
    {
      title: "Issue",
      rows: [{ key: "gitlab.issue.trusted_users", label: "信任的使用者", kind: INHERIT_LIST }],
    },
  ],
  "gitlab-push": [
    {
      title: "Push 的分支",
      rows: [
        { key: "gitlab.branch_prefix", label: "分支前綴", kind: MONO },
        { key: "gitlab.extra_branch_prefixes", label: "其他分支前綴", kind: LIST },
        { key: "gitlab.force_push_branches", label: "可 force push 的分支", kind: LIST },
      ],
    },
    {
      title: "Push 的檢查",
      rows: [
        { key: "gitlab.push_ci_merge_base", label: "CI 以 merge base 比對的專案", kind: LIST },
        { key: "gitlab.push_merge_own_only", label: "merge 只掃新內容的專案", kind: LIST },
      ],
    },
    {
      title: "留言與其他",
      rows: [
        { key: "gitlab.comment_visibility", label: "留言可見度", kind: choice(["internal", "內部"], ["public", "公開"]) },
        { key: "gitlab.comment_prefix", label: "留言前綴", kind: MONO },
        { key: "gitlab.comment_suffix", label: "留言後綴", kind: MONO },
        { key: "gitlab.repo_claude.keep", label: "保留的 Claude 設定", kind: LIST },
        { key: "gitlab.state_labels", label: "狀態 label", kind: BOOL },
      ],
    },
  ],
  github: [
    {
      title: "連線",
      rows: [
        { key: "github.enabled", label: "啟用", kind: BOOL },
        { key: "github.app_id", label: "App ID", kind: INT },
      ],
    },
    {
      title: "範圍",
      rows: [
        { key: "github.repos", label: "Repo", kind: LIST },
        { key: "github.owners", label: "擁有者", kind: LIST },
        { key: "github.exclude", label: "排除的 repo", kind: LIST },
      ],
    },
    {
      title: "Push 的分支",
      rows: [
        { key: "github.branch_prefix", label: "分支前綴", kind: MONO },
        { key: "github.extra_branch_prefixes", label: "其他分支前綴", kind: LIST },
        { key: "github.force_push_branches", label: "可 force push 的分支", kind: LIST },
      ],
    },
    {
      title: "Clone",
      rows: [{ key: "github.repo_claude.keep", label: "保留的 Claude 設定", kind: LIST }],
    },
  ],
  permissions: [
    {
      title: "GitLab 的操作",
      rows: [
        { key: "gitlab.perm.clone", label: "Clone、Pull", kind: perm("clone") },
        { key: "gitlab.perm.push", label: "Push", kind: perm("push") },
        { key: "gitlab.perm.push_ci", label: "Push 改到 CI 設定", kind: perm("push_ci", false) },
        { key: "gitlab.perm.create_mr", label: "建立 MR", kind: perm("create_mr") },
        { key: "gitlab.perm.comment", label: "留言 (含 inline、回覆、resolve)", kind: perm("comment") },
        { key: "gitlab.perm.issue_update", label: "更新 Issue", kind: perm("issue_update") },
        { key: "gitlab.perm.mr_update", label: "更新 MR", kind: perm("mr_update") },
        { key: "gitlab.perm.approve", label: "Approve MR", kind: perm("approve") },
      ],
    },
    {
      title: "GitHub 的操作",
      rows: [
        { key: "github.perm.clone", label: "Clone、Pull", kind: perm("clone", true, "github") },
        { key: "github.perm.push", label: "Push", kind: perm("push", true, "github") },
        { key: "github.perm.push_ci", label: "Push 改到 GitHub Actions", kind: perm("push_ci", false, "github") },
        { key: "github.perm.create_pr", label: "開 PR", kind: perm("create_pr", true, "github") },
        { key: "github.public_repos", label: "寫到公開的 repo", kind: choice(["allow", "同私有 repo"], ["ask", "詢問"]) },
        { key: "github.push_foreign", label: "Push 到別人的分支", kind: PERM3 },
        { key: "github.force_push", label: "Force push", kind: PERM3 },
        { key: "github.push_key_shapes", label: "Push 含 key 形狀", kind: choice(["block", "擋下"], ["notify", "通知"]) },
        { key: "github.push_secrets", label: "Push 含已設定的秘密", kind: choice(["block", "擋下"], ["ask", "詢問"], ["notify", "執行並通知"]) },
      ],
    },
    {
      title: "GitLab 的例外",
      rows: [
        { key: "gitlab.push_foreign", label: "Push 到別人的分支", kind: PERM3 },
        { key: "gitlab.push_key_shapes", label: "Push 含 key 形狀", kind: choice(["block", "擋下"], ["notify", "通知"]) },
        { key: "gitlab.push_secrets", label: "Push 含已設定的秘密", kind: choice(["block", "擋下"], ["ask", "詢問"], ["notify", "執行並通知"]) },
        { key: "gitlab.force_push", label: "Force push", kind: PERM3 },
        { key: "gitlab.comment_any", label: "對沒接手的 MR、Issue 留言", kind: PERM3 },
        { key: "gitlab.read_mr_out_of_scope", label: "讀取範圍外的 MR", kind: choice(["ask", "詢問"], ["deny", "拒絕"]) },
      ],
    },
    {
      title: "Bash 指令",
      rows: [
        { key: "permissions.redefine", label: "定義 alias、hash -p、git include.path", kind: RULE_MODE },
        { key: "permissions.package_source", label: "臨時換套件來源", kind: RULE_MODE },
      ],
    },
    {
      title: "留言清洗",
      rows: [
        { key: "gitlab.comment_filters.mentions", label: "@mention", kind: choice(["trusted", "只有信任名單"], ["users", "任何使用者"], ["any", "不限"]) },
        { key: "gitlab.comment_filters.refs", label: "跳脫跨專案引用", kind: BOOL },
        { key: "gitlab.comment_filters.links", label: "GitLab 網址去連結化", kind: BOOL },
        { key: "gitlab.comment_filters.embeds", label: "擋圖片、HTML、PlantUML", kind: BOOL },
      ],
    },
  ],
  db: [{ title: "資料庫", rows: [{ key: "db.enabled", label: "啟用", kind: BOOL }] }],
  webui: [
    {
      title: "WebUI",
      rows: [
        { key: "web.enabled", label: "啟用", kind: BOOL },
        { key: "web.port", label: "Port", kind: INT },
        { key: "web.hostname", label: "網域", kind: MONO },
        { key: "web.user", label: "帳號", kind: MONO },
        { key: "web.idle_minutes", label: "閒置登出 (分鐘)", kind: INT },
        { key: "web.max_hours", label: "登入有效 (小時)", kind: INT },
        { key: "web.chat_minutes", label: "對話每回合時限 (分鐘)", kind: INT },
        { key: "web.background_minutes", label: "背景工作閒置時限 (分鐘)", kind: INT },
        { key: "web.self_wakes", label: "Agent 連續自己喚醒的次數", kind: INT },
        { key: "web.watch_wakes_per_day", label: "MR 變動每日喚醒上限", kind: INT },
        { key: "web.chat_images", label: "保存對話中的圖片", kind: BOOL },
      ],
    },
  ],
};

/** 每個設定的說明 (做什麼、預設、副作用；依 docs/configuration.md)。所有表單的鍵都要有 */
export const HELP: Record<string, string> = {
  engine: "容器引擎。auto 時自動偵測 Podman 或 Docker。預設 auto。",
  auto_restart: "設定要重啟才生效時自動重啟。預設關閉。最後一次修改 2 分鐘後，沒有執行中的回合、開著的 session、暫時的轉送與排定的代核准時才進行；會重建 image、服務或環境容器的變更 (例如 language server、記憶體、Secret、啟用資料庫) 仍要自己按「套用並重啟」。開啟屬於放寬：之後放寬的設定會自動生效。",
  workspace: "agent 的工作區 (主機上的絕對路徑)，掛在容器的 /workspace。預設在家目錄下。儲存後為待確認；舊資料不搬移，下次啟動時重建 agent 與 oberon 容器。",
  "agent.memory": "agent 容器的記憶體上限，需單位 (k、m、g)，至少 512m。預設 8g。下次啟動時重建 agent 容器。",
  "agent.cpus": "agent 容器的 CPU 上限。預設 4；超過容器引擎可用的數量時自動調降。",
  "agent.git_user_name": "agent commit 的作者名稱。預設 Claude Agent。uran start 重建容器後生效。",
  "agent.git_user_email": "agent commit 的作者 email。預設 claude-agent@localhost。uran start 重建容器後生效。",
  "agent.image_max_age_days": "agent image 內的 Playwright、Chromium 安裝超過這麼多天時提醒重建。預設 7，0 為不提醒。",
  "updates.check": "每天查一次有沒有新版：Claude Code 經 Portia 查 npm registry，主機另連 github.com 查這個程式本身。只通知，不自動更新。",
  "agent.npm_min_age_days": "建置 agent image 時，Claude Code、Playwright 與其相依只用發佈超過這麼多天的版本。預設 3；縮短或 0 會放寬。改變後下次啟動重建 image。",
  "agent.apt_packages": "agent image 額外安裝的 Ubuntu 套件。預設空。安裝時以 root 執行套件的腳本；網頁上唯讀。",
  "agent.lsp": "開 session 時載入的 language server，讓 agent 查定義、引用與型別。預設不載入。C# 會執行 repo 的程式，屬於放寬。uran start 重建 image 後生效。",
  "agent.decoys": "在每個執行中的環境放誘餌檔 (repo 之外的固定路徑)；有程式開啟、讀取、修改時立即停止整個環境、寫稽核並在總覽提醒，解除後才會再啟動。關閉時不放也不監看。",
  "agent.decoy_locations": "誘餌放在哪裡。預設全部。系統目錄：/opt/backup、/srv/deploy、/var/backups；agent home：~/.ssh 的私鑰與 ~/.kube/config (所有環境共用，碰到時每個執行中的環境都會停止)；/root：只有提權後才讀得到。移除位置屬於放寬。",
  "agent.prevent_sleep": "Agent 執行時阻止 Mac 閒置休眠，結束約 2 分鐘後恢復 (uran agent 的終端機開著時約 30 分鐘沒有動作後)。預設開啟。螢幕照常關閉；闔上筆電仍會休眠；用電池時也有作用。10 秒內生效。",
  "agent.telemetry": "傳送 Claude Code 的使用統計到 Anthropic。預設關閉；關閉時依 feature gate 開放的功能 (例如 Advisor) 無法使用。下一個 session 生效。",
  "gitlab.enabled": "啟用 GitLab connector (oberon)。預設關閉；還需要設定 bot token。",
  "gitlab.url": "GitLab 的網址 (https://host[:port])。預設無。儲存後為待確認。",
  "gitlab.bot_username": "bot 帳號。預設無。",
  "gitlab.poll_interval": "輪詢間隔 (秒，60 到 3600)。預設 60。",
  "gitlab.mirror_retention_days": "沒有 repo 使用、超過這麼多天沒有 fetch 的 mirror 自動刪除 (0 到 3650，0 為不自動刪除)。預設 30。",
  "gitlab.projects": "bot 管的專案 (路徑或 id，最多 100)。MR、Issue、clone、push 都只限範圍內。",
  "gitlab.groups": "bot 管的群組 (含子群組，最多 100)。",
  "gitlab.exclude.projects": "排除的專案 (路徑或 id，最多 100)：即使在範圍內的群組中也不處理。移除排除項目會放寬。",
  "gitlab.exclude.groups": "排除的群組 (含子群組，最多 100)：即使在範圍內也不處理。移除排除項目會放寬。",
  "gitlab.comment_any": "agent 不必接手任務，就能對範圍內任一 MR 或 Issue 留言 (comment_on)。預設詢問：每則留言經 uran 核准；允許時直接送出。留言照常清洗並比對秘密，需要「留言」不是拒絕。往允許改會放寬。",
  "gitlab.read_mr_out_of_scope": "agent 讀取範圍外的 MR：詢問 (每次經 uran 核准) 或拒絕。從拒絕改為詢問會放寬。",
  "gitlab.trigger_users": "誰的 @bot、觸發 label、指定 reviewer、指派會建立任務 (最多 100)；只有他們 @bot 的留言是對 agent 說的話 (指示)。他們寫的內容也視為可信。預設空白 (沒有人能觸發)；加人屬於放寬。",
  "gitlab.trusted_users": "誰寫的內容可信 (最多 100)：建立的 MR、Issue 不標為不受信任，留言放進背景資料。只當參考，不是指示，也不能觸發任務 (那是「觸發者」)。",
  "gitlab.allow.review_mr": "GitLab 的 MR (To-Do、label) 建立任務。預設開啟。開啟需確認範圍。",
  "gitlab.allow.process_issue": "GitLab 的 Issue (To-Do、label) 建立任務。預設開啟。",
  "gitlab.perm.claim": "Agent 接手沒有指派給它的任務 (claim_task)。指派給它的不受影響。拒絕時只做指派的任務；詢問時每次經你核准。不受信任的任務一律要核准。預設允許。",
  "gitlab.perm.clone": "clone 與 fetch 範圍內的 repo (含範圍內的 submodule)。預設允許。",
  "gitlab.perm.push": "push 到 bot 的分支或新分支 (容器內的 git push 也一樣)。推到預設分支一律拒絕；推到別人既有的分支見「例外」。預設允許。",
  "gitlab.perm.push_ci": "push 改到 CI 設定檔 (.gitlab-ci.yml 等) 時。預設詢問；仍需 Push 不是拒絕。",
  "gitlab.perm.create_mr": "開 MR (需要 Push 不是拒絕)。預設允許。",
  "gitlab.perm.comment": "在接手的 MR、Issue 留言：一般留言、inline 留言、回覆與 resolve 討論串、送出審查。留言照常清洗並比對秘密。預設允許。",
  "gitlab.perm.issue_update": "更新接手的 Issue (label、狀態)。預設允許。",
  "gitlab.perm.mr_update": "更新接手的 MR (reviewer 等)。預設詢問。",
  "gitlab.perm.approve": "approve 或 unapprove 接手的 MR。預設詢問。",
  "gitlab.comment_filters.mentions": "代你或 Agent 發出的留言中的 @：只有信任名單 (觸發者與信任的使用者；預設，最多 3 個)、任何使用者 (@all、@here、子群組仍擋，最多 3 個) 或不限。往寬改會放寬。",
  "gitlab.comment_filters.refs": "把 proj#1、group/proj!2 這類跨專案引用加上跳脫，避免在其他專案留下系統紀錄。關閉會放寬。",
  "gitlab.comment_filters.links": "把 GitLab 網址寫成 gitlab[.]example[.]com，避免連結。關閉會放寬；跨專案引用開著時，Issue、MR 網址仍會去連結化。",
  "gitlab.comment_filters.embeds": "擋圖片與影音嵌入、HTML、PlantUML 等由伺服器渲染的區塊 (會向外部發出請求，可夾帶資料)。關閉會放寬。其他規則還開著時 HTML 仍跳脫 (避免繞過)。行首的 quick action (/merge 等) 與秘密一律處理。",
  "gitlab.push_key_shapes": "push 的內容有像 key 的字串 (glpat-、PRIVATE KEY 等) 時：擋下 (預設)，或照常 push 並通知你、寫稽核。改為通知會放寬。",
  "gitlab.push_secrets": "push 的內容與 uran 設定的秘密 (Secret 頁) 相同時：詢問 (預設，列出檔案與行號，你核准後只放行這一次)、擋下，或照常 push 並通知你、寫稽核。分支名稱含秘密、掃描不完整時一律擋下。往執行改會放寬。",
  "gitlab.push_ci_merge_base": "判斷 push 是否改到 CI 時，改和預設分支的 merge base 比對的專案 (路徑或 id，* 為全部，最多 100)：預設分支上別人之後改的 CI 不算，只看 Agent 的修改。預設空白 (和預設分支最新的 commit 比對)。增加會放寬：從舊 commit 開的分支會不經核准，以當時的舊 CI 設定執行。",
  "gitlab.push_merge_own_only": "push 的秘密與 LFS 掃描略過 merge 進來、已在 GitLab 上的內容的專案 (路徑或 id，* 為全部，最多 100)：merge commit 只查與每個 parent 都不同的部分，Agent 自己的 commit 照樣全掃。預設空白 (全部掃)。增加會放寬。",
  "gitlab.push_foreign": "push 到不是 bot 建立、也不在分支前綴內的既有分支 (例如 MR 作者的分支)。只接受 fast-forward。預設詢問；往允許改會放寬。",
  "permissions.redefine":
    "Agent 定義 alias (含 BASH_ALIASES)、執行 hash -p 或 git -c include.path，讓之後的指令代表別的。預設執行並通知；看得懂的內容仍照其他規則 (例如 alias 成 git push --force)。往執行改會放寬。重建 agent 容器後生效 (系統 → 套用)。",
  "permissions.package_source":
    "指令臨時換套件來源，例如 npx --registry、yarn --registry、UV_EXTRA_INDEX_URL、--find-links 網址、另一份 npm、pip、uv、NuGet 設定檔；換了之後不經過 uran 的套件代理。預設詢問；不受信任的任務等於拒絕。npm --registry、pip --index-url 等仍一律拒絕，不受這裡影響。往執行改會放寬。重建 agent 容器後生效 (系統 → 套用)。",
  "gitlab.mr.triggers": "哪些 GitLab To-Do 會成為任務：把 bot 指定為 reviewer、在 MR 或留言 @bot。預設都開；都關掉時只剩觸發 label 與手動建立。開啟屬於放寬。",
  "gitlab.issue.triggers": "哪些 GitLab To-Do 會成為任務：把 Issue 指派給 bot、在 Issue 或留言 @bot。預設都開；都關掉時只剩觸發 label 與手動建立。開啟屬於放寬。",
  "gitlab.mr.label": "帶這個 label 的 MR 成為任務 (不需 @bot)。預設 ai-review；空白為關閉。",
  "gitlab.mr.allow_untrusted_creators": "建立者不是觸發者或信任的使用者也處理 (任務標為 untrusted)。預設關閉。",
  "gitlab.mr.max_changed_files": "MR 變更檔案數的上限 (1 到 1000)。預設 200。",
  "gitlab.mr.large_mr": "變更檔案超過上限時：略過、詢問 (等待核准) 或照常審查。預設詢問。",
  "gitlab.mr.max_related": "agent 一次請求一併處理的其他 MR 上限 (1 到 20)，每次請求都要核准。預設 5；提高會放寬。",
  "gitlab.mr.comment_draft": "Agent 在 MR 上的留言 (comment、comment_on、request_changes) 存成 bot 的 draft note，由你在任務面板全部送出或刪除；Issue 不受影響。預設關閉；關閉屬於放寬。",
  "gitlab.mr.reviewed_note": "Agent 標為已審查而沒有可送的說明時，留下固定的「審查完成，詳見其他留言」。預設開啟；關閉時只設定 reviewer 狀態，不留言。",
  "gitlab.mr.trigger_users": "MR 的觸發者；有設定時取代 GitLab 的觸發者 (沒有人：在終端機設為空字串)。清空為沿用。",
  "gitlab.mr.trusted_users": "MR 的信任的使用者 (內容可信、只當參考)；有設定時取代 GitLab 信任的使用者。清空為沿用。",
  "gitlab.issue.label": "帶這個 label 的 Issue 成為任務。預設 ai-task；空白為關閉。",
  "gitlab.issue.allow_untrusted_creators": "建立者不是觸發者或信任的使用者也處理 (任務標為 untrusted)。預設關閉。",
  "gitlab.issue.trigger_users": "Issue 的觸發者；有設定時取代 GitLab 的觸發者 (沒有人：在終端機設為空字串)。清空為沿用。",
  "gitlab.issue.trusted_users": "Issue 的信任的使用者 (內容可信、只當參考)；有設定時取代 GitLab 信任的使用者。清空為沿用。",
  "gitlab.force_push": "不是 fast-forward 的 push：禁止、詢問 (每次經 uran 核准，綁定新舊 commit) 或允許。容器內的 git push --force 也依此設定。預設詢問；放寬需確認。",
  "gitlab.force_push_branches": "可以 force push 的分支 pattern (* 為萬用字元，不限於分支前綴)。空白為只有分支前綴與其他分支前綴的分支。",
  "agent.audit_source": "稽核紀錄 (Tool、Prompt、拒絕的操作) 的來源。預設 OpenTelemetry；組織的 Claude Code 設定以自己的 OTel 變數蓋掉 uran 的時候改用 Hook。Hook 的拒絕由事件推得，使用者拒絕的在下一個 prompt 才送出；改為 Hook 屬於放寬。重建 agent 容器後生效 (系統 → 套用)。",
  "agent.git_discard": "容器內丟棄未提交變更的 git reset --hard、git clean -fd：禁止、詢問或允許。預設詢問 (任務回合在對話中詢問你；不受信任的任務等於禁止)。重建 agent 容器後生效 (系統 → 套用)。",
  "gitlab.branch_prefix": "這個前綴 (或「其他分支前綴」) 的既有分支視為 uran 的，agent 可直接 push。不限制新分支的名稱；其他既有分支依「Push 到別人的分支」。預設 uran/。",
  "gitlab.extra_branch_prefixes": "除了「分支前綴」以外也視為 uran 的分支前綴 (例：fix/、feat-)，一行一個，最多 10 個，規則同分支前綴。增加會放寬，需確認。",
  "gitlab.comment_visibility": "留言為內部 (只有專案成員看得到) 或公開。預設內部。下次啟動生效。",
  "gitlab.comment_prefix": "加在 agent 的留言與回覆、送出審查的總結、MR 描述之前 (一行，最多 255 字；{agent} 換成 Agent 名稱；可用 sub、sup、b、i、em、strong、small、br 標籤，例：<sub>此內容由 {agent} 產生。</sub>)。不能以 / 開頭 (quick action)，不能有 @mention 與圖片。空白為不加。下次啟動生效。",
  "gitlab.comment_suffix": "加在上述內容之後，規則同留言前綴。空白時 MR 描述仍以「由 uran agent 產生」結尾。下次啟動生效。",
  "gitlab.repo_claude.keep": "clone 的 repo 保留哪些 Claude 設定：claude_md、claude_rules (.claude/rules/)、claude_dir (整個 .claude/)、mcp。預設 claude_md、claude_rules；保留更多會放寬。",
  "gitlab.state_labels": "以 agent:: label 顯示任務狀態。預設開啟。",
  "github.enabled": "以 GitHub App 的身分 clone、push、開 PR。需要 App ID、範圍，以及 Secret 頁的 github-app-key。啟用後 Agent 拿不到 github 這個 token，之前自己 clone 的私有 repo 要重新 clone。",
  "github.app_id": "GitHub App 設定頁上方的 App ID (數字)。",
  "github.repos": "可以使用的 repo，寫成 owner/repo，一行一個 (最多 100)。App 也要安裝到這些 repo。增加會放寬。",
  "github.owners": "可以使用的使用者或組織 (最多 100)：App 安裝到的所有 repo 都在範圍內。增加會放寬。",
  "github.exclude": "排除的 repo，優先於上面兩項。移除會放寬。",
  "github.branch_prefix": "這個前綴 (或「其他分支前綴」) 的既有分支視為 uran 的，可直接 push。預設 uran/。",
  "github.extra_branch_prefixes": "也視為 uran 的分支前綴 (例：fix/、feat-)，一行一個，最多 10 個。增加會放寬。",
  "github.force_push_branches": "可以 force push 的分支 pattern (* 為萬用字元)。空白為只有上面前綴的分支。",
  "github.repo_claude.keep": "clone 的 repo 保留哪些 Claude 設定：claude_md、claude_rules、claude_dir (整個 .claude/)、mcp。預設 claude_md、claude_rules；保留更多會放寬。",
  "github.perm.clone": "clone 與 fetch 範圍內的 repo。預設允許。",
  "github.perm.push": "push 到 uran 的分支或新分支 (容器內的 git push 也一樣)。推到預設分支一律拒絕。預設允許。",
  "github.perm.push_ci": "push 改到 .github/workflows/ 等 GitHub Actions 的檔案時。預設詢問；仍需 Push 不是拒絕。",
  "github.perm.create_pr": "開 PR (需要 Push 不是拒絕)。預設允許。",
  "github.public_repos": "push 到公開的 repo 或在那裡開 PR：每次詢問 (預設)，或依私有 repo 的規則。送出後所有人都看得到，刪除後仍可能留有副本。",
  "github.push_foreign": "push 到不是 uran 建立、也不在分支前綴內的既有分支。只接受 fast-forward。預設詢問；往允許改會放寬。",
  "github.force_push": "不是 fast-forward 的 push：允許、詢問 (綁定新舊 commit) 或拒絕。預設詢問；往允許改會放寬。",
  "github.push_key_shapes": "push 的內容有像 key 的字串 (ghp_、PRIVATE KEY 等) 時：擋下 (預設)，或照常 push 並通知你、寫稽核。改為通知會放寬。",
  "github.push_secrets": "push 的內容與 uran 設定的秘密 (Secret 頁) 相同時：詢問 (預設，核准後只放行這一次)、擋下，或照常 push 並通知你、寫稽核。往執行改會放寬。",
  "db.enabled": "啟動 PostgreSQL (agent 可用)。預設關閉。下次啟動生效。",
  "web.enabled": "啟用 WebUI。網頁上唯讀。",
  "web.port": "WebUI 的 port。預設 1781。網頁上唯讀。",
  "web.hostname": "WebUI 網址的網域。預設 localhost；改成其他名稱時要以 uran web cert 設定自備憑證，並讓名稱解析到 127.0.0.1。仍只監聽本機。網頁上唯讀。",
  "web.user": "WebUI 的帳號。預設 uran。網頁上唯讀。",
  "web.idle_minutes": "閒置多久自動登出 (5 到 480 分鐘)。預設 30。延長屬於放寬。重啟 core daemon (uran start) 後生效。",
  "web.max_hours": "登入後最多多久要重新登入 (1 到 72 小時)。預設 12。延長屬於放寬。重啟 core daemon (uran start) 後生效。",
  "web.watch_wakes_per_day": "盯的 MR 有變動時，每段對話 24 小時內最多喚醒幾次 (1 到 1000)，超過的合併到下一次。另受每小時的喚醒上限。預設 40。提高屬於放寬。立即生效。",
  "web.self_wakes": "你沒有回覆的期間，Agent 在一段對話 (含它的 Thread) 最多可以設幾次稍後喚醒 (1 到 1000)，你送出訊息後重新計算。預設 20。提高屬於放寬。下一次設定喚醒時生效。",
  "web.chat_minutes": "對話每個回合最多跑多久 (1 到 1440 分鐘)，到了停止，下一句接續。預設 300。等你回答權限詢問的時間不計入 (最多不計入同樣的長度)；沒回答而逾時的不扣除。延長屬於放寬。下一個回合生效。",
  "web.background_minutes": "回合已回答完，但留下的背景指令還沒結束時，再等多久 (0 到 1440 分鐘) 就停止並通知。0 為不停止。預設 10。以 uran-bg 啟動的程式不受影響。下一個回合生效。",
  "web.chat_images": "保存 Agent 讀到的圖片 (例如截圖)，在對話中顯示。預設開啟。圖片不能遮蔽秘密，會存在 ~/.uran/state/chats；關閉後新的圖片不保存，已保存的留到對話刪除。下一個回合生效。",
};

/**
 * 儲存後要在終端機執行 `uran start` 才生效的鍵 (重建 agent image、以新的資源限制或位置重建容器、重啟 core daemon)；
 * 依 HELP 的說明。其他鍵 (例如環境的 Claude 設定) 由系統頁的「套用」重建環境容器
 */
export const START_KEYS: ReadonlySet<string> = new Set([
  "workspace",
  "engine",
  "agent.memory",
  "agent.cpus",
  "agent.git_user_name",
  "agent.git_user_email",
  "agent.npm_min_age_days",
  "agent.apt_packages",
  "agent.lsp",
  "db.enabled",
  "web.idle_minutes",
  "web.max_hours",
]);

/** 需要 uran start 的鍵：[`START_KEYS`] 與所有 `gitlab.*`、`github.*` (core daemon 與 oberon 啟動時讀入，uran start 時依設定的 hash 重啟) */
export function needsStart(key: string): boolean {
  return START_KEYS.has(key) || key.startsWith("gitlab.") || key.startsWith("github.");
}

/** 這次變更中需要 uran start 的列的名稱 (GitLab、GitHub 的加上名稱以免與其他分頁的同名欄位混淆) */
export function startNeeded(rows: readonly Row[]): string[] {
  return rows.filter((r) => needsStart(r.key)).map((r) => (r.key.startsWith("gitlab.") ? `GitLab ${r.label}` : r.key.startsWith("github.") ? `GitHub ${r.label}` : r.label));
}

/** 表單的草稿：開關為布林，其他為輸入框的文字 */
export type Draft = Record<string, string | boolean>;

/** 伺服器的值 → 草稿 (清單以 `, ` 連接；未設定為空字串) */
export function toDraft(kind: Kind, v: SettingValue | null | undefined): string | boolean {
  if (kind.t === "bool") return v === true;
  if (v === null || v === undefined) return "";
  // 清單一行一項 (多行輸入框)
  if (Array.isArray(v)) return v.join("\n");
  return String(v);
}

export function draftOf(groups: Group[], entries: readonly ConfigEntry[]): Draft {
  const d: Draft = {};
  const value = (key: string) => entries.find((e) => e.key === key)?.value;
  for (const r of rowsOf(groups)) d[r.key] = r.kind.t === "perm" ? permState(r.kind, value) : toDraft(r.kind, value(r.key));
  return d;
}

/** 三態權限的目前值：開關關閉為拒絕；核准為 auto 為允許，其他 (ask、未知、讀不到) 為詢問 */
export function permState(kind: Extract<Kind, { t: "perm" }>, value: (key: string) => SettingValue | null | undefined): "allow" | "ask" | "deny" {
  if (kind.allow !== null && value(kind.allow) !== true) return "deny";
  return value(kind.approval) === "auto" ? "allow" : "ask";
}

/** 三態權限 → 兩個鍵的變更 (拒絕只關開關，核准的設定保留) */
export function permChanges(kind: Extract<Kind, { t: "perm" }>, state: string): ConfigChange[] | null {
  if (state === "deny") return kind.allow === null ? null : [{ key: kind.allow, value: false }];
  if (state !== "allow" && state !== "ask") return null;
  const on: ConfigChange[] = kind.allow === null ? [] : [{ key: kind.allow, value: true }];
  return [...on, { key: kind.approval, value: state === "allow" ? "auto" : "ask" }];
}

/** 列實際對應的設定鍵 (三態權限為兩個) */
export function rowKeys(r: Row): string[] {
  return r.kind.t === "perm" ? [r.kind.allow, r.kind.approval].filter((k): k is string => k !== null) : [r.key];
}

export function rowsOf(groups: Group[]): Row[] {
  return groups.flatMap((g) => g.rows);
}

/** 清單的輸入：以逗號或空白分隔，去掉空項 */
export function splitList(s: string): string[] {
  return s.split(/[,\s]+/u).filter((x) => x !== "");
}

const MAX_INT = 1_000_000_000;
/** 文字欄位的上限 (字元；同 proto) */
export const MAX_TEXT = 255;
const MAX_ITEMS = 100;

/** 子集合的草稿切換一個選項 (結果依選項順序) */
export function toggleSubset(kind: Extract<Kind, { t: "subset" }>, d: string, value: string, on: boolean): string {
  const cur = new Set(splitList(d));
  if (on) cur.add(value);
  else cur.delete(value);
  return kind.options
    .map((o) => o.value)
    .filter((v) => cur.has(v))
    .join("\n");
}

/** 草稿 → 送出的值；格式不對時回錯誤訊息 (伺服器仍會再檢查) */
export function toValue(kind: Kind, d: string | boolean): { value: SettingValue | null } | { error: string } {
  if (kind.t === "bool") return { value: d === true };
  const s = String(d);
  switch (kind.t) {
    // 由 buildChanges 展開成兩個鍵 (permChanges)
    case "perm":
      return { error: "不在選項中" };
    case "int": {
      if (!/^[0-9]{1,10}$/.test(s) || Number(s) > MAX_INT) return { error: "需為 0 以上的整數" };
      return { value: Number(s) };
    }
    case "choice":
      return kind.options.some((o) => o.value === s) ? { value: s } : { error: "不在選項中" };
    case "subset": {
      const items = splitList(s);
      if (items.some((x) => !kind.options.some((o) => o.value === x))) return { error: "不在選項中" };
      // 依選項順序、不重複
      return { value: kind.options.map((o) => o.value).filter((v) => items.includes(v)) };
    }
    case "list": {
      const items = splitList(s);
      if (kind.inherit && items.length === 0) return { value: null };
      if (items.length > MAX_ITEMS) return { error: `最多 ${MAX_ITEMS} 項` };
      for (const x of items) {
        const e = checkLength(x) ?? checkText(x, false);
        if (e) return { error: e };
      }
      return { value: items };
    }
    case "text": {
      // 清空 = 恢復預設值
      if (s === "") return { value: null };
      const e = checkLength(s) ?? checkText(s, false) ?? kind.check?.(s) ?? null;
      return e ? { error: e } : { value: s };
    }
  }
}

function checkLength(s: string): Check {
  return Array.from(s).length > MAX_TEXT ? `不可超過 ${MAX_TEXT} 個字元` : null;
}

/** 比較用的正規化：清單忽略分隔方式 */
function same(kind: Kind, a: string | boolean, b: string | boolean): boolean {
  if (kind.t === "list") return splitList(String(a)).join(",") === splitList(String(b)).join(",");
  if (kind.t === "subset") return [...new Set(splitList(String(a)))].sort().join(",") === [...new Set(splitList(String(b)))].sort().join(",");
  return a === b;
}

/** 有修改的列 (只看可寫的鍵) */
export function changedRows(groups: Group[], writable: (key: string) => boolean, base: Draft, draft: Draft): Row[] {
  return rowsOf(groups).filter((r) => rowKeys(r).every(writable) && r.key in draft && !same(r.kind, base[r.key] ?? "", draft[r.key]!));
}

/** 草稿的值給人看的文字 (選項用名稱、清單以頓號分隔) */
export function draftText(kind: Kind, v: string | boolean): string {
  if (kind.t === "bool") return v === true ? "開啟" : "關閉";
  const s = String(v);
  const options: readonly { value: string; label: string }[] = kind.t === "perm" ? PERM_OPTIONS : kind.t === "choice" || kind.t === "subset" ? kind.options : [];
  const name = (x: string) => options.find((o) => o.value === x)?.label ?? (x === "mixed" ? MIXED_LABEL : x);
  return kind.t === "list" || kind.t === "subset" ? splitList(s).map(name).join("、") : name(s);
}

/** 要儲存的列中，編輯期間已在別處改成其他值的 (`server` 為剛讀到的設定) */
export function configClash(rows: readonly Row[], form: ServerDraft<Draft>, server: Draft): Clash[] {
  const keys = conflicts(form, server);
  return rows
    .filter((r) => keys.includes(r.key) && !same(r.kind, form.draft[r.key]!, server[r.key]!) && !same(r.kind, form.base[r.key] ?? "", server[r.key]!))
    .map((r) => ({ label: r.label, theirs: draftText(r.kind, server[r.key]!), mine: draftText(r.kind, form.draft[r.key]!) }));
}

/** 要送出的變更；有欄位不合格時回各欄位的錯誤 */
export function buildChanges(rows: Row[], draft: Draft): { changes: ConfigChange[] } | { errors: Record<string, string> } {
  const changes: ConfigChange[] = [];
  const errors: Record<string, string> = {};
  for (const r of rows) {
    if (r.kind.t === "perm") {
      const c = permChanges(r.kind, String(draft[r.key] ?? ""));
      if (c === null) errors[r.key] = "不在選項中";
      else changes.push(...c);
      continue;
    }
    const v = toValue(r.kind, draft[r.key] ?? "");
    if ("error" in v) errors[r.key] = v.error;
    else changes.push({ key: r.key, value: v.value });
  }
  return Object.keys(errors).length > 0 ? { errors } : { changes };
}

/** 網頁可寫入的 Secret (與 proto 的 SecretName 相同) */
export const SECRET_NAMES = ["anthropic-api-key", "claude-oauth-token", "github", "gitlab-bot-token", "github-app-key"] as const;
export type SecretName = (typeof SECRET_NAMES)[number];

/** 送出的值：GitHub App 的私鑰檔 (PEM) 去掉頭尾兩行與換行，其他照原樣。core 收到後再檢查是不是 RSA 私鑰 */
export function secretValue(name: string, v: string): string {
  if (name !== "github-app-key") return v;
  const m = /^-----BEGIN (RSA PRIVATE KEY|PRIVATE KEY)-----([\s\S]*)-----END \1-----$/.exec(v.trim());
  return (m ? m[2]! : v).replace(/\s+/g, "");
}

/** Secret 的值：1..=4095 個可見 ASCII (不含空白) */
export function checkSecret(s: string): Check {
  if (s.length < 1 || s.length > 4095) return "1 到 4095 個字元";
  return /^[\x21-\x7e]+$/.test(s) ? null : "只能用可見的 ASCII 字元 (不含空白)";
}

/** 待確認的提案的說明 (ⓘ)：提議的值 (恢復預設時為「恢復預設」) 與套用方式；輸入框仍是目前的值 */
export function pendingTip(proposed: string | null | undefined): string {
  const v = proposed == null ? "恢復預設" : proposed === "" ? "(空白)" : proposed;
  return `提議的值：${v}。在終端機執行 uran confirm 才套用 (輸入框是目前的值)`;
}
