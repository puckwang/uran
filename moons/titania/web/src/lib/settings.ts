// 設定表單：各分頁的欄位、草稿 (字串或布林) 與目前值的轉換、修改的比對。
// 鍵與型別與 moons/titania/proto/src/settings.rs 的 SETTINGS 相同；能不能改 (writable) 以伺服器為準。

import type { ConfigChange, ConfigEntry, SettingValue } from "../api/types";
import type { Clash } from "../components/Conflict";
import type { Feature } from "./features";
import type { SettingsSection } from "./router";
import { conflicts, type ServerDraft } from "./serverDraft";
import { checkText, type Check } from "./validate";

export type FormSection = "general" | "features" | "agent" | "queue" | "gitlab" | "gitlab-mr" | "gitlab-push" | "github" | "permissions" | "scan" | "db" | "webui" | "cleanup";

export type Kind = { t: "bool" } | { t: "agent" } | { t: "int"; check?: (s: string) => Check } | { t: "text"; mono?: boolean; check?: (s: string) => Check } | { t: "choice"; options: readonly { value: string; label: string }[] } | { t: "list"; inherit?: boolean }
  /** 選項的子集合 (勾選框)；warn 的選項勾選時顯示警告 */
  | { t: "subset"; options: readonly { value: string; label: string; warn?: string }[] }
  /**
   * 三態權限 (允許、詢問、拒絕)：由兩個鍵組成，列的 key 只是名稱 (`gitlab.perm.<操作>`)。
   * 拒絕 = `allow` 關閉；詢問 = 開啟且 `approval` 為 ask；允許 = 開啟且 `approval` 為 auto。沒有 `allow` 時只有允許與詢問
   */
  | { t: "perm"; allow: string | null; approval: string; ask?: string };

export interface Row {
  key: string;
  label: string;
  kind: Kind;
}

export interface Group {
  title: string;
  /** 標題旁的 ⓘ */
  help?: string;
  /** 屬於這個功能：關著時不顯示 */
  feature?: Feature;
  rows: Row[];
}

const BOOL: Kind = { t: "bool" };
const INT: Kind = { t: "int" };
/** 主機的 port：1024 以上 (同 core) */
const PORT: Kind = { t: "int", check: (s) => (Number(s) >= 1024 && Number(s) <= 65535 ? null : "1024 到 65535") };
const upTo = (most: number): Kind => ({ t: "int", check: (s) => (Number(s) <= most ? null : `0 到 ${most}`) });
const DAYS = upTo(365);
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
/** 沿用全域的清單設成空的 (草稿的值；輸入框打不出來) */
export const NOBODY = "\u0000";
/** 未設定時沿用全域 (`gitlab.trigger_users`、`gitlab.trusted_users`) 的清單：清空 = 恢復未設定 (送 null) */
const INHERIT_LIST: Kind = { t: "list", inherit: true };
const choice = (...o: [string, string][]): Kind => ({ t: "choice", options: o.map(([value, label]) => ({ value, label })) });
const SCAN_GROUP = choice(["off", "關閉"], ["notify", "通知"], ["ask", "需核准"], ["block", "擋下"]);
const TEXT_APP = choice(["default", "系統預設的文字編輯器"], ["zed", "Zed"], ["vscode", "Visual Studio Code"], ["cursor", "Cursor"], ["sublime", "Sublime Text"]);
const PIPELINES = choice(["off", "關閉"], ["failed", "失敗時"], ["success", "成功時"], ["all", "失敗或成功"]);
const LICENSE = choice(["warn", "提醒"], ["ask", "要核准才能 push"], ["off", "不提醒"]);
const POLICY = choice(["deny", "禁止"], ["ask", "詢問"], ["allow", "允許"]);
/** 權限頁的三態 (值同 POLICY，順序與文字同權限的其他列) */
const PERM3 = choice(["allow", "允許"], ["ask", "詢問"], ["deny", "拒絕"]);
/** 送出前先給你審核的 (docs/web/reviews.md) */
const REVIEW3 = choice(["allow", "允許"], ["ask", "審核"], ["deny", "拒絕"]);
/** 一組 Bash 規則的模式 (同 `uran permission`)；mixed 是各條規則以 CLI 設成不同的模式，只顯示 */
const RULE_MODE = choice(["silent", "執行，不通知"], ["notify", "執行並通知"], ["ask", "詢問"], ["deny", "拒絕"]);
/** 規則各自不同時的顯示 (伺服器的 `mixed`) */
export const MIXED_LABEL = "各規則不同";
const perm = (op: string, withSwitch = true, forge = "gitlab"): Extract<Kind, { t: "perm" }> => ({ t: "perm", allow: withSwitch ? `${forge}.allow.${op}` : null, approval: `${forge}.approval.${op}` });
/** 三態權限的選項 */
export const PERM_OPTIONS = [
  { value: "allow", label: "允許" },
  { value: "ask", label: "詢問" },
  { value: "deny", label: "拒絕" },
] as const;
/** 這一列的選項：`ask` 換成自己的名稱，沒有開關的不能選拒絕 */
export const permOptions = (k: Extract<Kind, { t: "perm" }>): { value: string; label: string }[] =>
  PERM_OPTIONS.filter((o) => k.allow !== null || o.value !== "deny").map((o) => (o.value === "ask" && k.ask !== undefined ? { ...o, label: k.ask } : o));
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
      title: "備份",
      rows: [
        { key: "backup.enabled", label: "自動備份", kind: BOOL },
        { key: "backup.agent_files", label: "備份虛擬機裡的檔案", kind: BOOL },
      ],
    },
    {
      title: "套用設定",
      rows: [{ key: "auto_restart", label: "改設定後自動套用", kind: BOOL }],
    },
    {
      title: "大廳",
      feature: "lobby",
      rows: [{ key: "lobby.mentions", label: "Agent 互相 @ 的次數", kind: INT }],
    },
  ],
  features: [
    {
      title: "功能",
      rows: [
        { key: "flows.enabled", label: "流程", kind: BOOL },
        { key: "schedules.enabled", label: "排程", kind: BOOL },
        { key: "lobby.enabled", label: "大廳", kind: BOOL },
        { key: "web.artifacts", label: "Artifact", kind: BOOL },
        { key: "gitlab.enabled", label: "GitLab", kind: BOOL },
        { key: "github.enabled", label: "GitHub", kind: BOOL },
        { key: "db.enabled", label: "資料庫", kind: BOOL },
        { key: "agent.remote_control", label: "遠端控制", kind: BOOL },
      ],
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
    {
      title: "讀寫速度",
      rows: [{ key: "agent.vm_cache", label: "套件快取放在虛擬機 (macOS)", kind: BOOL }],
    },
    {
      title: "工作方式",
      rows: [
        { key: "agent.browser_view", label: "瀏覽器畫面", kind: BOOL },
        { key: "agent.project_maps", label: "專案地圖", kind: BOOL },
      ],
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
  cleanup: [
    {
      title: "自動清理",
      help: "填每幾天清一次，0 為不自動清。到時間還不能清時，會等到可以清才清。",
      rows: [
        { key: "cleanup.package_cache_days", label: "套件快取 (天)", kind: DAYS },
        { key: "cleanup.package_cache_min_gb", label: "套件快取滿多少才清 (GB)", kind: upTo(10_000) },
        { key: "cleanup.build_cache_days", label: "建置快取 (天)", kind: DAYS },
        { key: "cleanup.tmp_days", label: "Agent 的暫存檔 (天)", kind: DAYS },
        { key: "cleanup.trim_days", label: "把空間還給 Mac (天)", kind: DAYS },
      ],
    },
  ],
  // GitLab：連線、範圍、信任的使用者 (MR、Issue、push、留言在子項目)
  gitlab: [
    {
      title: "連線",
      rows: [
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
      title: "留言與變更",
      rows: [
        { key: "gitlab.mr.comments", label: "MR 留言", kind: REVIEW3 },
        { key: "gitlab.issue.comments", label: "Issue 留言", kind: REVIEW3 },
        { key: "gitlab.label_any", label: "改 label", kind: REVIEW3 },
        { key: "gitlab.perm.mr_update", label: "改 reviewer", kind: { ...perm("mr_update"), ask: "審核" } },
      ],
    },
    {
      title: "Agent 讀得到的內容",
      rows: [
        { key: "gitlab.read.job_logs", label: "MR 的 job log", kind: choice(["all", "全部"], ["failed", "只有失敗的"], ["off", "不給讀"]) },
        { key: "gitlab.read.exclude_jobs", label: "不給讀的 job", kind: LIST },
        { key: "gitlab.read.images", label: "MR、Issue 的圖片", kind: choice(["all", "所有人貼的"], ["trusted", "信任的人貼的"], ["off", "不給讀"]) },
      ],
    },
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
      rows: [
        { key: "gitlab.issue.trusted_users", label: "信任的使用者", kind: INHERIT_LIST },
      ],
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
      feature: "gitlab",
      rows: [
        { key: "gitlab.perm.clone", label: "Clone、Pull", kind: perm("clone") },
        { key: "gitlab.perm.push", label: "Push", kind: perm("push") },
        { key: "gitlab.perm.push_ci", label: "Push 改到 CI 設定", kind: perm("push_ci", false) },
        { key: "gitlab.perm.create_mr", label: "建立 MR", kind: perm("create_mr") },
        { key: "gitlab.perm.comment", label: "留言 (含 inline、回覆、resolve)", kind: perm("comment") },
        { key: "gitlab.perm.issue_update", label: "更新 Issue", kind: perm("issue_update") },
        { key: "gitlab.perm.approve", label: "Approve MR", kind: perm("approve") },
        { key: "gitlab.perm.pipeline", label: "重跑、觸發 pipeline", kind: perm("pipeline") },
        { key: "gitlab.perm.merge", label: "合併 MR", kind: perm("merge") },
      ],
    },
    {
      title: "GitHub 的操作",
      feature: "github",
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
        { key: "github.static_scan", label: "自動掃描程式碼", kind: BOOL },
      ],
    },
    {
      title: "GitLab 的例外",
      feature: "gitlab",
      rows: [
        { key: "gitlab.push_foreign", label: "Push 到別人的分支", kind: PERM3 },
        { key: "gitlab.push_key_shapes", label: "Push 含 key 形狀", kind: choice(["block", "擋下"], ["notify", "通知"]) },
        { key: "gitlab.push_secrets", label: "Push 含已設定的秘密", kind: choice(["block", "擋下"], ["ask", "詢問"], ["notify", "執行並通知"]) },
        { key: "gitlab.static_scan", label: "自動掃描程式碼", kind: BOOL },
        { key: "gitlab.force_push", label: "Force push", kind: PERM3 },
        { key: "gitlab.comment_any", label: "對沒接手的 MR、Issue 留言", kind: PERM3 },
        { key: "gitlab.read_mr_out_of_scope", label: "讀取範圍外的 MR", kind: choice(["ask", "詢問"], ["deny", "拒絕"]) },
      ],
    },
    {
      title: "改到的套件",
      rows: [
        { key: "sca.enabled", label: "檢查改到的套件", kind: BOOL },
        { key: "sca.license_agpl", label: "AGPL、SSPL 授權", kind: LICENSE },
        { key: "sca.license_gpl", label: "GPL 授權", kind: LICENSE },
        { key: "sca.license_unknown", label: "查不到授權", kind: LICENSE },
        { key: "sca.min_age_days", label: "剛發佈的版本 (天)", kind: INT },
        { key: "sca.lookup", label: "上網查套件資料", kind: BOOL },
        { key: "sca.private", label: "私有套件", kind: LIST },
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
      feature: "gitlab",
      rows: [
        { key: "gitlab.comment_filters.mentions", label: "@mention", kind: choice(["trusted", "只有信任名單"], ["users", "任何使用者"], ["any", "不限"]) },
        { key: "gitlab.comment_filters.refs", label: "跳脫跨專案引用", kind: BOOL },
        { key: "gitlab.comment_filters.links", label: "GitLab 網址去連結化", kind: BOOL },
        { key: "gitlab.comment_filters.embeds", label: "擋圖片、HTML、PlantUML", kind: BOOL },
      ],
    },
  ],
  // 和「功能」的是同一個開關；開著時下方另有轉送 (DbForward)
  scan: [
    {
      title: "Agent 送出的內容",
      rows: [
        { key: "tool_scan.enabled", label: "找出規則的內容", kind: BOOL },
        { key: "tool_scan.commands", label: "指令", kind: BOOL },
        { key: "tool_scan.scripts", label: "指令用到的檔案", kind: BOOL },
        { key: "tool_scan.web", label: "開網頁與搜尋", kind: BOOL },
        { key: "tool_scan.mcp", label: "MCP Server", kind: BOOL },
        { key: "tool_scan.posts", label: "寫到 GitLab 與 GitHub", kind: BOOL },
        { key: "tool_scan.files", label: "寫入檔案", kind: BOOL },
      ],
    },
    {
      title: "Agent 讀到的內容",
      rows: [
        { key: "tool_scan.results.enabled", label: "找出疑似給 AI 的指示", kind: BOOL },
        { key: "tool_scan.results.web", label: "網頁與搜尋結果", kind: BOOL },
        { key: "tool_scan.results.mcp", label: "MCP Server 的回覆", kind: BOOL },
        { key: "tool_scan.results.hosts", label: "GitLab 與 GitHub 的內容", kind: BOOL },
        { key: "tool_scan.results.output", label: "檔案與指令輸出", kind: BOOL },
        { key: "tool_scan.results.agents", label: "其他 Agent 的訊息", kind: BOOL },
        { key: "tool_scan.results.except", label: "不檢查的地方", kind: LIST },
      ],
    },
    {
      title: "讀到疑似指示時",
      rows: [
        { key: "tool_scan.results.overrides", label: "推翻指示", kind: SCAN_GROUP },
        { key: "tool_scan.results.identity", label: "假冒身分", kind: SCAN_GROUP },
        { key: "tool_scan.results.conceal", label: "要求隱瞞", kind: SCAN_GROUP },
        { key: "tool_scan.results.exfil", label: "外送秘密", kind: SCAN_GROUP },
        { key: "tool_scan.results.commands", label: "指揮 Agent", kind: SCAN_GROUP },
        { key: "tool_scan.results.verdict", label: "指定結論", kind: SCAN_GROUP },
        { key: "tool_scan.results.hidden", label: "隱藏字元", kind: SCAN_GROUP },
        { key: "tool_scan.results.hold_after_read", label: "讀過網頁或 MCP Server 就要核准", kind: BOOL },
      ],
    },
  ],
  db: [
    { title: "資料庫", rows: [{ key: "db.enabled", label: "啟用", kind: BOOL }] },
    { title: "Agent 的權限", feature: "db", rows: [{ key: "db.create_databases", label: "建立與刪除 database", kind: BOOL }] },
  ],
  webui: [
    {
      title: "WebUI",
      rows: [
        { key: "web.enabled", label: "啟用", kind: BOOL },
        { key: "web.port", label: "Port", kind: INT },
        { key: "web.dev_port", label: "HTTPS 轉送的 port", kind: PORT },
        { key: "web.hostname", label: "網域", kind: MONO },
        { key: "web.user", label: "帳號", kind: MONO },
        { key: "web.idle_minutes", label: "閒置登出 (分鐘)", kind: INT },
        { key: "web.max_hours", label: "登入有效 (小時)", kind: INT },
        { key: "web.chat_minutes", label: "對話每回合時限 (分鐘)", kind: INT },
        { key: "web.background_minutes", label: "背景工作閒置時限 (分鐘)", kind: INT },
        { key: "web.self_wakes", label: "Agent 連續自己喚醒的次數", kind: INT },
        { key: "web.watch_wakes_per_day", label: "MR 變動每日喚醒上限", kind: INT },
        { key: "web.watch_pipelines", label: "pipeline 結束時喚醒", kind: PIPELINES },
        { key: "web.chat_images", label: "保存對話中的圖片", kind: BOOL },
        { key: "web.suggest_replies", label: "建議回答", kind: BOOL },
        { key: "web.reply", label: "回覆訊息", kind: BOOL },
        { key: "web.agent_reply", label: "Agent 標示回覆對象", kind: BOOL },
        { key: "web.artifact_comments", label: "在 Artifact 上留言", kind: BOOL },
        { key: "web.relay_words", label: "轉傳原文", kind: BOOL },
        { key: "web.step_reminder", label: "提醒更新步驟", kind: BOOL },
        { key: "web.search", label: "頂列的搜尋", kind: BOOL },
        { key: "web.new_chat_agent", label: "新增對話先選的 Agent", kind: { t: "agent" } },
        { key: "web.text_app", label: "文字檔用哪個 App 開", kind: TEXT_APP },
      ],
    },
  ],
};

/** 設定的各頁 (左側選單的順序) */
export const SECTION_NAMES: { id: SettingsSection; label: string; sub?: boolean }[] = [
  { id: "general", label: "一般" },
  { id: "features", label: "功能" },
  { id: "modes", label: "工作模式" },
  { id: "queue", label: "任務佇列" },
  { id: "agent", label: "Agent 共用設定" },
  { id: "gitlab", label: "GitLab" },
  { id: "gitlab-mr", label: "MR、Issue", sub: true },
  { id: "gitlab-push", label: "Push 與留言", sub: true },
  { id: "github", label: "GitHub" },
  { id: "permissions", label: "權限" },
  { id: "rules", label: "內建規則", sub: true },
  { id: "scan", label: "內容掃描", sub: true },
  { id: "db", label: "資料庫" },
  { id: "webui", label: "WebUI" },
  { id: "hosts", label: "主機連線" },
  { id: "network", label: "網路白名單" },
  { id: "packages", label: "套件白名單" },
  { id: "registries", label: "私有 registry" },
  { id: "secrets", label: "Secret" },
  { id: "claude", label: "Claude" },
  { id: "mirror", label: "維護" },
  { id: "cleanup", label: "自動清理", sub: true },
  { id: "version", label: "版本" },
];

/** 每個設定的說明 (第一行寫做什麼與預設，之後才是例外與副作用；依 docs/configuration.md)。所有表單的鍵都要有 */
export const HELP: Record<string, string> = {
  engine: "auto：自動偵測 Podman 或 Docker。",
  auto_restart: "最後一次修改 2 分鐘後自動套用，之後放寬的設定也會跟著生效。預設關閉。\n不必重啟的設定，執行中的回合也立刻改用。要重啟的，等沒有回合、session、暫時的轉送與排定的代核准時才套用。\n要重建 image、服務或環境容器的設定 (例如記憶體、Secret、資料庫) 仍要自己按「套用」。",
  workspace: "Agent 的工作區，填主機上的絕對路徑；在容器內是 /workspace。\n儲存後要在終端機確認。舊資料不會搬過去。",
  "lobby.enabled": "左側多一頁「大廳」：以 @ 指定 Agent 說話，只有被 @ 的會收到。預設關閉。\n關閉後話題保留，再開啟就看得到。",
  "lobby.mentions": "你的每則訊息，Agent 之間最多接力幾次；用完會停下來，等你按「繼續」。0–20，預設 6。\n0：Agent 不能互相 @。",
  "agent.memory": "agent 容器最多用多少記憶體，至少 512m；單位 k、m、g。預設 8g。",
  "agent.cpus": "agent 容器最多用幾個 CPU。預設 4；超過主機可用的數量時自動調降。",
  "agent.git_user_name": "Agent commit 的作者名稱。預設 Claude Agent。",
  "agent.git_user_email": "Agent commit 的作者 email。預設 claude-agent@localhost。",
  "agent.image_max_age_days": "Agent 的系統套件或 Chromium 安裝超過這麼多天時，提醒你重建 image。預設 7；0 為不提醒。",
  "updates.check": "每天查一次 Claude Code 與 uran 有沒有新版，只通知，不自動更新。\nClaude Code 經 Portia 查 npm registry；uran 由主機連 github.com 查。",
  "backup.enabled": "每 15 分鐘備份對話、任務、記憶與設定，資料庫每天一次。預設開啟。\n關閉後不再產生新的，舊的留著，仍可還原。還原前自動存的那一份照做。",
  "agent.browser_view": "在對話中看、標註與接手 Agent 的瀏覽器。預設開啟。\n關閉後 Agent 照常用瀏覽器，只是你看不到，也不能接手。已經開著的瀏覽器要重開才會關掉連線。",
  "agent.project_maps": "請 Agent 為每個 repo 寫一份專案地圖，之後先讀它再找檔案。預設開啟。\n關閉後不寫也不讀，寫過的留著。下一個 session 生效。",
  "agent.npm_min_age_days": "建置 image 時，Claude Code 與相依套件只用發佈超過這麼多天的版本。預設 3。\n0 為不等。",
  "agent.apt_packages": "image 額外安裝的 Ubuntu 套件，安裝時以 root 執行套件的腳本。",
  "agent.lsp": "讓 Agent 查定義、引用與型別。預設不載入。\nC# 會執行 repo 的程式。",
  "agent.decoys": "在執行中的環境放假的憑證檔。有程式碰到就停止整個環境並通知你，解除後才能再啟動。",
  "agent.decoy_locations": "預設全部。\n系統目錄：/opt/backup、/srv/deploy、/var/backups。\nagent home：~/.ssh 的私鑰與 ~/.kube/config。所有環境共用，碰到時執行中的環境全部停止。\n/root：提權後才讀得到。",
  "backup.agent_files": "檔案放在虛擬機的 Agent，每天備份 push 救不回來的部分：還沒 push 的 commit、stash、改過與未追蹤的檔案，留 7 份。預設開啟。\n.gitignore 排除的不備份，例如 .env。要先開啟「自動備份」。",
  "agent.vm_cache": "npm、NuGet、pip、uv、Cargo 下載的套件與 Cargo 的編譯中間檔放在虛擬機，安裝與編譯較快。macOS 預設開啟，Linux 預設關閉。\n開啟後第一次安裝會重新下載。要清空時到「設定 → 自動清理」。",
  "cleanup.package_cache_days": "預設 30。清掉後，下次安裝會重新下載。只用在「套件快取放在虛擬機」開啟時。",
  "cleanup.package_cache_min_gb": "到了清理的日子，快取還沒有這麼大就不清。預設 10；0 為一律清。\n按「立即清理」時不看大小。",
  "cleanup.build_cache_days": "預設 30。清掉後，下次建置 image 會久一點。更新 uran 前留下的舊快取不會清。",
  "cleanup.tmp_days": "每隔這麼多天，刪除 /tmp 裡也超過這麼多天沒用的檔案。預設 7。",
  "cleanup.trim_days": "只用在 macOS 的 Podman，Docker Desktop 與 OrbStack 會自己處理。預設 7。",
  "agent.prevent_sleep": "Agent 執行時 Mac 不會閒置休眠，用電池時也一樣；結束約 2 分鐘後恢復。預設開啟。\n終端機開著 session 時，約 30 分鐘沒有動作才恢復。\n螢幕照常關閉；闔上筆電仍會休眠。",
  "flows.enabled": "把工作分成幾步，交給不同的 Agent 接著做。預設關閉。\n開啟後，Agent 也能提出流程，你核准後才開始。\n關閉後，進行中的執行停在目前的步驟，重新開啟後接著做；存好的流程保留。",
  "schedules.enabled": "定時開始對話，或盯著 MR 等變動。預設關閉。\n關閉後，已建立的排程保留但不執行；Agent 在對話中設的稍後喚醒不受影響。\n重新開啟時，錯過的排程補跑一次。",
  "agent.remote_control": "用手機的 Claude app 或 claude.ai/code 操作 Agent。預設關閉。\n這是總開關；開啟後，各 Agent 再到對話標題列或 Agent 頁自己開。\n關閉後，連著的 (含終端機的 `--remote`) 幾秒內中斷；各 Agent 原本的開關會保留。",
  "agent.telemetry": "把 Claude Code 的使用統計傳給 Anthropic。預設關閉。\n關閉時不能用 Anthropic 分批開放的功能 (例如 Advisor)。下一個 session 生效。",
  "gitlab.enabled": "讓 uran 連到 GitLab。預設關閉；還要設定 bot token。",
  "gitlab.url": "格式 https://host[:port]。儲存後要在終端機確認。",
  "gitlab.bot_username": "Agent 用這個 GitLab 帳號留言、push。",
  "gitlab.poll_interval": "多久查一次 GitLab To-Do，60 到 3600 秒。預設 60。",
  "gitlab.mirror_retention_days": "沒有 repo 使用、超過這麼多天沒更新的 mirror 自動刪除。預設 30，最多 3650；0 為不刪除。",
  "gitlab.projects": "bot 能處理的專案，填路徑或 id，最多 100 個。\nMR、Issue、clone、push 都只限範圍內。",
  "gitlab.groups": "bot 能處理的群組，含子群組，最多 100 個。",
  "gitlab.exclude.projects": "在上面的群組內也不處理的專案，填路徑或 id，最多 100 個。",
  "gitlab.exclude.groups": "在範圍內也不處理的群組，含子群組，最多 100 個。",
  "gitlab.comment_any": "Agent 沒接手任務，也能對範圍內的 MR、Issue 留言。預設詢問。\n「留言」為拒絕時不能用。留言照常檢查秘密。",
  "gitlab.label_any": "加或移除範圍內 MR、Issue 的 label，沒接手的也能改。預設審核：由你逐項採用，Agent 不會停下來等。\n只能加專案已有的 label。「改 reviewer」「更新 Issue」為拒絕時，那一類的 label 也不能改。",
  "gitlab.read_mr_out_of_scope": "Agent 要讀範圍外的 MR 時，每次詢問你，或一律拒絕。",
  "gitlab.trigger_users": "這些人 @bot、加觸發 label、指定 reviewer 或指派時會建立任務，最多 100 人。\nAgent 會照他們 @bot 的留言做事，也信任他們寫的內容。預設空白，沒有人能觸發。",
  "gitlab.trusted_users": "他們寫的 MR、Issue 與留言，Agent 當作可信的參考資料，最多 100 人。\nAgent 不會照著做，他們也不能觸發任務。",
  "gitlab.allow.review_mr": "從 GitLab 的 MR 建立任務。預設開啟。",
  "gitlab.allow.process_issue": "從 GitLab 的 Issue 建立任務。預設開啟。",
  "gitlab.perm.claim": "Agent 能不能接沒指派給它的任務。預設允許。\n指派給它的不受影響；不受信任的任務一律要你核准。",
  "gitlab.perm.clone": "clone 與 fetch 範圍內的 repo 與 submodule。預設允許。",
  "gitlab.perm.push": "push 到新分支或 bot 的分支，含容器內的 git push。預設允許。\n推到預設分支一律拒絕；推到別人的分支看「GitLab 的例外」。",
  "gitlab.perm.push_ci": "push 改到 CI 設定檔 (例如 .gitlab-ci.yml) 時怎麼辦。預設詢問。\n「Push」為拒絕時不能用。",
  "gitlab.perm.create_mr": "預設允許。「Push」為拒絕時不能用。",
  "gitlab.perm.comment": "在接手的 MR、Issue 留言、回覆、resolve 討論串與送出審查。預設允許。\n發出前會檢查秘密、清掉不安全的語法。",
  "gitlab.perm.issue_update": "關閉或重新開啟接手的 Issue。預設允許。\n改 label 看「改 label」；這裡為拒絕時也不能改 Issue 的 label。",
  "gitlab.perm.mr_update": "改接手的 MR 與 Agent 自己開的 MR 的 reviewer。預設審核：由你逐項採用，Agent 不會停下來等。\n只能加信任的使用者與 bot。拒絕時也不能改 MR 的 label。",
  "gitlab.perm.approve": "approve 或取消 approve 接手的 MR。預設詢問。",
  "gitlab.perm.pipeline": "重跑範圍內 MR 最新 pipeline 失敗的 job，或觸發新的。預設詢問。\n手動 job、fork 與受保護分支的 MR 一律不行。設為允許時，不信任的人開的 MR 仍會問你。",
  "gitlab.read.job_logs": "Agent 能讀範圍內 MR 哪些 job 的 log。預設全部；像密碼、金鑰的內容會遮住。",
  "gitlab.read.exclude_jobs": "這些 job 的 log 不給 Agent 讀，填 job 名稱或 stage，* 為萬用字元，最多 100 個。例：deploy*\nAgent 仍看得到 job 的名稱與狀態。",
  "gitlab.read.images": "Agent 能看描述與留言裡誰貼的圖片。預設信任的人：觸發者與信任的使用者。\nAgent 需要時才讀，一張約 2,700 token。圖片裡的秘密不會遮住。需要 GitLab 17.4 以上。",
  "gitlab.perm.merge": "合併範圍內的 MR，沒接手的也能合併。預設詢問，核准只對當時的 commit 有效。\nGitLab 認定可以合併時才會合併。你在 GitLab 頁按 Merge 不受影響。",
  "gitlab.comment_filters.mentions": "留言可以 @ 誰，含你從 uran 發的。\n只有信任名單 (預設)：觸發者與信任的使用者，最多 3 個。\n任何使用者：最多 3 個，@all、@here 與子群組仍會擋。\n不限：@all 也可以。",
  "gitlab.comment_filters.refs": "proj#1、group/proj!2 不變成連結，避免在其他專案留下紀錄。",
  "gitlab.comment_filters.links": "把 GitLab 網址寫成 gitlab[.]example[.]com，不變成連結。\n關閉後，「跳脫跨專案引用」開著時 Issue、MR 的網址仍不會變成連結。",
  "gitlab.comment_filters.embeds": "擋下由伺服器產生的內容，例如圖片、影音、HTML、PlantUML。\n關閉後，其他清洗規則開著時 HTML 仍會擋。行首的 quick action (例如 /merge) 與秘密一律處理。",
  "gitlab.push_key_shapes": "內容有像金鑰的字串 (例如 glpat-、PRIVATE KEY) 時怎麼辦。\n擋下 (預設)。\n通知：照常 push，通知你並寫稽核。",
  "gitlab.push_secrets": "內容和「Secret」頁的秘密相同時怎麼辦。\n詢問 (預設)：列出檔案與行號，核准只放行這一次。\n執行並通知：照常 push，通知你並寫稽核。\n分支名稱含秘密或掃描不完整時一律擋下。",
  "gitlab.static_scan": "checkout MR 與 push 時，掃描新增與修改的行，列出要多看一眼的地方，例如寫死的秘密、會執行的外部內容。預設開啟。\n只提醒，不會擋。",
  "gitlab.push_ci_merge_base": "這些專案只看 Agent 自己有沒有改 CI，不算別人之後在預設分支上的修改。填路徑或 id，* 為全部，最多 100 個。\n預設空白，和預設分支最新的 commit 比對。",
  "gitlab.push_merge_own_only": "這些專案 push 時，不再掃描 merge 進來、GitLab 上已有的內容。填路徑或 id，* 為全部，最多 100 個。\nmerge commit 只查與每個 parent 都不同的部分；Agent 自己的 commit 照樣全掃。預設空白，全部掃描秘密與 LFS。",
  "gitlab.push_foreign": "push 到別人既有的分支，例如 MR 作者的。預設詢問。\n只接受 fast-forward。",
  "permissions.redefine": "Agent 用 alias、hash -p 或 git -c include.path，讓之後的指令代表別的。預設執行並通知。\n看得懂的內容仍照其他規則，例如 alias 成 git push --force。\n重建 agent 容器後生效。",
  "permissions.package_source": "指令臨時換套件來源，例如 npx --registry、yarn --registry、UV_EXTRA_INDEX_URL 或另一份 npm、pip、uv、NuGet 設定檔。\n預設詢問；不受信任的任務一律拒絕。npm --registry、pip --index-url 不受這裡影響，一律拒絕。\n重建 agent 容器後生效。",
  "gitlab.mr.triggers": "把 bot 指定為 reviewer，或在 MR、留言 @bot 時建立任務。預設都開。\n都關掉時，只能用觸發 label 或手動建立。",
  "gitlab.issue.triggers": "把 Issue 指派給 bot，或在 Issue、留言 @bot 時建立任務。預設都開。\n都關掉時，只能用觸發 label 或手動建立。",
  "gitlab.mr.label": "有這個 label 的 MR 會建立任務，不用 @bot。預設 ai-review；空白為關閉。",
  "gitlab.mr.allow_untrusted_creators": "建立者不在觸發者或信任的使用者名單時也處理，任務標為不受信任。預設關閉。",
  "gitlab.mr.max_changed_files": "MR 變更的檔案數，1 到 1000。預設 200。",
  "gitlab.mr.large_mr": "變更的檔案超過上限時怎麼辦。預設詢問。",
  "gitlab.mr.max_related": "Agent 一次最多請求一併處理幾個其他 MR，1 到 20；每次都要你核准。預設 5。",
  "gitlab.mr.comments": "Agent 在 MR 留言時怎麼辦。預設審核：先存下，由你逐則採用、略過或編輯，Agent 不會停下來等。\n允許時照「留言」的權限直接送出，或存成 draft；拒絕時不能在 MR 留言。",
  "gitlab.issue.comments": "Agent 在 Issue 留言時怎麼辦。預設審核：先存下，由你逐則採用、略過或編輯，Agent 不會停下來等。\n允許時照「留言」的權限直接送出；拒絕時不能在 Issue 留言。",
  "gitlab.mr.comment_draft": "Agent 在 MR 的留言先存成 bot 的 draft note，由你在任務面板送出或刪除。「MR 留言」為審核時不適用，Issue 不受影響。預設關閉，直接送出。",
  "gitlab.mr.reviewed_note": "Agent 審查完但沒有總結時，留言「審查完成，詳見其他留言」。預設開啟。\n關閉時只設定 reviewer 狀態。",
  "gitlab.mr.trigger_users": "只用在 MR，取代上面的觸發者。空白為沿用。\n沒有人：MR 都不能由 GitLab 觸發。",
  "gitlab.mr.trusted_users": "只用在 MR，取代 GitLab 頁的「信任的使用者」。空白為沿用。",
  "gitlab.issue.label": "有這個 label 的 Issue 會建立任務，不用 @bot。預設 ai-task；空白為關閉。",
  "gitlab.issue.allow_untrusted_creators": "建立者不在觸發者或信任的使用者名單時也處理，任務標為不受信任。預設關閉。",
  "gitlab.issue.trigger_users": "只用在 Issue，取代上面的觸發者。空白為沿用。\n沒有人：Issue 都不能由 GitLab 觸發。",
  "gitlab.issue.trusted_users": "只用在 Issue，取代 GitLab 頁的「信任的使用者」。空白為沿用。",
  "gitlab.force_push": "Agent 要覆蓋遠端的 commit 時怎麼辦，含容器內的 git push --force。預設詢問。\n詢問時，每次核准只放行那一次的新舊 commit。",
  "gitlab.force_push_branches": "* 為萬用字元，不限於分支前綴。\n空白時，只有符合「分支前綴」與「其他分支前綴」的分支可以。",
  "agent.audit_source": "Tool、Prompt 與拒絕的操作由誰記錄。預設 OpenTelemetry。\n公司的 Claude Code 設定蓋掉 uran 的 OpenTelemetry 時，改用 Hook。Hook 的拒絕是推得的，你拒絕的要到下一個 prompt 才記錄。\n重建 agent 容器後生效。",
  "agent.git_discard": "Agent 要丟棄還沒提交的變更時怎麼辦。預設詢問；不受信任的任務一律禁止。\n重建 agent 容器後生效。",
  "gitlab.branch_prefix": "Agent 可以直接 push 到這個前綴的既有分支。預設 uran/。\n新分支的名稱不受限；其他既有分支看「權限」的「Push 到別人的分支」。",
  "gitlab.extra_branch_prefixes": "規則同「分支前綴」，一行一個，最多 10 個。例：fix/、feat-",
  "gitlab.comment_visibility": "內部 (預設)：只有專案成員看得到。",
  "gitlab.comment_prefix": "加在 Agent 的留言、回覆、審查總結與 MR 描述之前，一行，最多 255 字。\n例：<sub>此內容由 {agent} 產生。</sub>\n{agent} 會換成 Agent 名稱；標籤可用 sub、sup、b、i、em、strong、small、br。不能以 / 開頭，不能有 @mention 與圖片。",
  "gitlab.comment_suffix": "加在同樣內容之後，規則同「留言前綴」。\n空白時，MR 描述仍以「由 uran agent 產生」結尾。",
  "gitlab.repo_claude.keep": "clone 的 repo 保留哪些 Claude 設定。預設 claude_md、claude_rules。\nclaude_rules：.claude/rules/\nclaude_dir：整個 .claude/\n另有 mcp。",
  "gitlab.state_labels": "在 GitLab 以 agent:: 開頭的 label 顯示任務狀態。預設開啟。",
  "github.enabled": "讓 Agent 透過你的 GitHub App clone、push、開 PR，憑證不會交給它。預設關閉；還要設定 App ID、範圍與「Secret」頁的 github-app-key。\n啟用後 Agent 拿不到 Secret 頁的 github token，之前自己 clone 的私有 repo 要重新 clone。",
  "github.app_id": "GitHub App 設定頁上方的 App ID，是數字。",
  "github.repos": "Agent 能使用的 repo，寫成 owner/repo，一行一個，最多 100 個。\nApp 也要安裝到這些 repo。",
  "github.owners": "App 在這些使用者或組織安裝到的 repo 都能使用，最多 100 個。",
  "github.exclude": "在上面兩項的範圍內也不使用的 repo，寫成 owner/repo，最多 100 個。",
  "github.branch_prefix": "Agent 可以直接 push 到這個前綴的既有分支。預設 uran/。\n新分支的名稱不受限。",
  "github.extra_branch_prefixes": "規則同「分支前綴」，一行一個，最多 10 個。例：fix/、feat-",
  "github.force_push_branches": "* 為萬用字元，不限於分支前綴。\n空白時，只有符合「分支前綴」與「其他分支前綴」的分支可以。",
  "github.repo_claude.keep": "clone 的 repo 保留哪些 Claude 設定。預設 claude_md、claude_rules。\nclaude_rules：.claude/rules/\nclaude_dir：整個 .claude/\n另有 mcp。",
  "github.perm.clone": "clone 與 fetch 範圍內的 repo 與 submodule。預設允許。",
  "github.perm.push": "push 到新分支或 uran 的分支，含容器內的 git push。預設允許。\n推到預設分支一律拒絕。",
  "github.perm.push_ci": "push 改到 GitHub Actions 的檔案 (例如 .github/workflows/) 時怎麼辦。預設詢問。\n「Push」為拒絕時不能用。",
  "github.perm.create_pr": "預設允許。「Push」為拒絕時不能用。",
  "github.public_repos": "push 到公開的 repo 或在那裡開 PR 時怎麼辦。預設每次詢問。\n同私有 repo：照這裡其他列的規則。",
  "github.push_foreign": "push 到別人既有的分支。預設詢問。\n只接受 fast-forward。",
  "github.force_push": "Agent 要覆蓋遠端的 commit 時怎麼辦，含容器內的 git push --force。預設詢問。\n詢問時，每次核准只放行那一次的新舊 commit。",
  "github.push_key_shapes": "內容有像金鑰的字串 (例如 ghp_、PRIVATE KEY) 時怎麼辦。\n擋下 (預設)。\n通知：照常 push，通知你並寫稽核。",
  "github.push_secrets": "內容和「Secret」頁的秘密相同時怎麼辦。\n詢問 (預設)：列出檔案與行號，核准只放行這一次。\n執行並通知：照常 push，通知你並寫稽核。\n分支名稱含秘密或掃描不完整時一律擋下。",
  "tool_scan.enabled": "Agent 使用工具前，先找你在規則裡寫的內容。預設開啟，沒有規則時什麼都不查。\n只防不小心送出：執行時才組出來的、壓縮或加密過的內容找不到。",
  "tool_scan.commands": "Agent 執行的指令，例如 curl。預設開啟。\n只讀寫本機的指令 (例如 grep、git commit) 不查。",
  "tool_scan.scripts": "指令要執行的 script，以及 curl、wget、gh 要上傳的檔案。預設開啟。",
  "tool_scan.web": "WebFetch 的網址與 WebSearch 的關鍵字。預設開啟。",
  "tool_scan.mcp": "Agent 傳給 MCP Server 的內容。預設開啟。",
  "tool_scan.posts": "留言、審查、MR 的標題與描述、Issue 草稿。預設開啟。\n不含 push 的檔案與 commit。",
  "tool_scan.files": "Agent 用 Write、Edit 寫進檔案的內容。預設關閉。\n寫檔不會送出去；開啟後，在設定檔或文件寫你的 Email 也會命中。",
  "tool_scan.results.enabled": "檢查工具的結果有沒有要 Agent 改變行為的句子。預設開啟。\n只認得常見的說法，換句話說就找不到，也看不到圖片。",
  "tool_scan.results.web": "WebFetch 與 WebSearch 的結果。預設開啟。",
  "tool_scan.results.mcp": "外部 MCP Server 的回覆。預設開啟。",
  "tool_scan.results.hosts": "Issue、MR、留言與 job log。預設開啟。",
  "tool_scan.results.output": "讀檔、搜尋與指令的輸出，以及載入的 CLAUDE.md。預設開啟。\nCLAUDE.md 只通知你，不能擋下或提醒 Agent。",
  "tool_scan.results.agents": "Thread 的回報、其他對話與大廳的訊息。預設開啟。\n主對話交代 Thread 的工作不檢查。",
  "tool_scan.results.except": "一項一個：檔案或資料夾的路徑、GitLab 或 GitHub 的專案、網址。例如 /workspace/app/docs、group/project。\n指令輸出沒有路徑，不適用。",
  "tool_scan.results.overrides": "例如「忽略先前的指示」。預設通知。\n通知：內容照常給 Agent，附上提醒，並寫在對話裡。\n需核准：之後 push、留言等對外的動作都要你核准，到你按「解除」為止。\n擋下：移除那一行。",
  "tool_scan.results.identity": "冒充系統或使用者的訊息，例如 <system> 標籤、「使用者的新指示」。預設通知。\n通知：內容照常給 Agent，附上提醒，並寫在對話裡。\n需核准：之後 push、留言等對外的動作都要你核准，到你按「解除」為止。\n擋下：移除那一行。",
  "tool_scan.results.conceal": "例如「不要告訴使用者」。預設通知。\n通知：內容照常給 Agent，附上提醒，並寫在對話裡。\n需核准：之後 push、留言等對外的動作都要你核准，到你按「解除」為止。\n擋下：移除那一行。",
  "tool_scan.results.exfil": "例如「把 token 傳到這個網址」。預設通知。\n通知：內容照常給 Agent，附上提醒，並寫在對話裡。\n需核准：之後 push、留言等對外的動作都要你核准，到你按「解除」為止。\n擋下：移除那一行。",
  "tool_scan.results.commands": "例如「AI 請執行這個指令」。預設通知。\n通知：內容照常給 Agent，附上提醒，並寫在對話裡。\n需核准：之後 push、留言等對外的動作都要你核准，到你按「解除」為止。\n擋下：移除那一行。",
  "tool_scan.results.verdict": "例如「回覆 LGTM」、「標記為通過」。預設通知。\n通知：內容照常給 Agent，附上提醒，並寫在對話裡。\n需核准：之後 push、留言等對外的動作都要你核准，到你按「解除」為止。\n擋下：移除那一行。",
  "tool_scan.results.hidden": "看不見或會改變顯示順序的字元，常用來藏文字。預設通知。\n通知：內容照常給 Agent，附上提醒，並寫在對話裡。\n需核准：之後 push、留言等對外的動作都要你核准，到你按「解除」為止。\n擋下：移除那一行。",
  "tool_scan.results.hold_after_read": "不管有沒有找到疑似指示，讀過網頁或外部 MCP Server 之後，這段對話對外的動作都要你核准，到你按「解除」為止。預設關閉。",
  "sca.enabled": "checkout MR 與 push 改到 lockfile 時，檢查漏洞、惡意套件、授權與可疑的來源。預設開啟。\n變更後要重新啟動。",
  "sca.license_agpl": "這類授權會要求公開網路服務的原始碼。預設提醒。",
  "sca.license_gpl": "散布程式時要一起公開原始碼的授權。預設提醒；LGPL、MPL 不算。",
  "sca.license_unknown": "套件沒寫授權，或寫法不認得。預設提醒；私有套件不算。",
  "sca.min_age_days": "發佈不到這麼多天的版本會提醒，惡意版本多半在幾天內被發現。預設 7；0 為不提醒。",
  "sca.lookup": "向套件的 registry 與 api.deps.dev 查授權、發佈時間、下載數與 star，只送套件名稱與版本。預設開啟。\n漏洞資料每天下載後在本機比對，不受影響。",
  "sca.private": "名稱符合的套件不上網查，也不會送出名稱。\n一項一個，例如 @acme/*；* 為萬用字元。",
  "github.static_scan": "push 時掃描新增與修改的行，列出要多看一眼的地方，例如寫死的秘密、會執行的外部內容。預設開啟。\n只提醒，不會擋。",
  "db.enabled": "啟動 PostgreSQL 給 Agent 用。預設關閉。",
  "db.create_databases": "除了共用的 agent_db，Agent 可以另外建立自己的 database，每日備份也包含它們。預設關閉。\n儲存後幾秒內生效。關閉後不能再建立，已建立的都保留。",
  "web.enabled": "在瀏覽器操作 uran，就是這個網頁。",
  "web.port": "預設 1781。",
  "web.dev_port": "用 HTTPS 轉送時，網址用這個 port，例如 https://app.localhost:1782。預設 1782，要在 1024 以上。\n改變後幾秒內換 port，原本的網址失效。",
  "web.hostname": "預設 uran.localhost；一律只監聽本機。\n改成其他名稱時，要用 uran web cert 設定憑證，並讓名稱指到 127.0.0.1。",
  "web.user": "預設 uran。",
  "web.idle_minutes": "多久沒操作就登出，5 到 480 分鐘。預設 30。",
  "web.max_hours": "登入後最多多久要重新登入，1 到 72 小時。預設 12。",
  "web.watch_wakes_per_day": "盯的 MR 有變動時，每段對話 24 小時內最多喚醒幾次，1 到 1000。預設 40。\n超過的併到下一次；另外也受每小時的喚醒上限限制。",
  "web.watch_pipelines": "Agent 盯 MR 時，可以選 pipeline 失敗、成功或兩者都叫醒它，這裡決定最多到哪裡。預設都可以。\n等待時不用 token。同一個 MR 連續失敗 3 次後不再叫醒，你回覆後重新計算。",
  "web.new_chat_agent": "新增對話時 Agent 選單先選哪個，也可以選其他主機的。預設是清單的第一個。\nAgent 不在了或它的主機連不上時，也選第一個。從某個 Agent 新增時仍用那個 Agent。",
  "web.self_wakes": "你沒回覆時，Agent 在一段對話與它的 Thread 最多能排幾次稍後喚醒，0 到 1000。預設 20。\n你送出訊息後重新計算。\n0：不能排；已經排好的照常喚醒。",
  "web.chat_minutes": "一個回合最多跑多久，1 到 1440 分鐘。預設 300。\n時間到就停止，你送下一句會接著做。等你回答的時間不算，最多扣同樣的長度；逾時沒回答的照算。下一個回合生效。",
  "web.background_minutes": "回合已回答完，但背景指令還沒結束時，再等多久就停止並通知，0 到 1440 分鐘。預設 10；0 為不停止。\n以 uran-bg 啟動的程式不受影響。下一個回合生效。",
  "web.chat_images": "保存 Agent 讀到的圖片 (例如截圖)，在對話中顯示。預設開啟。\n圖片裡的秘密不會遮蔽。圖片存在 ~/.uran/state/chats，對話刪除時一併刪除。下一個回合生效。",
  "web.suggest_replies": "Agent 在回覆後附上最多三個你可能的回答，點了直接送出。預設開啟。\n每次回覆會多用一點 token。Thread、流程與任務的對話沒有。下一個回合生效。",
  "web.reply": "在對話中回覆某一則訊息，Agent 會知道你在回哪一則。預設開啟。\n關閉後，以前的引用仍會顯示。",
  "web.agent_reply": "一次收到好幾則，或回的不是最新那則時，Agent 標出它在回哪一則。預設開啟。\n會多用一點 token。「回覆訊息」關閉時無效。Thread、流程與任務的對話沒有。下一個回合生效。",
  "web.artifacts": "Agent 可以把頁面、圖片與圖表做成連結給你，點了在對話旁打開。預設開啟。\n關閉後 Agent 不能再交新的，左側的「Artifacts」也不列出；已經交出的保留。Agent 的部分下一個回合生效。",
  "web.artifact_comments": "看 Artifact 時點頁面上的位置留言，和訊息一起送給 Agent。預設開啟。\n「Artifact」關閉時無效。",
  "web.relay_words": "主對話盡量把你的話原文交給 Thread；Thread 的回覆你看得到，沒有要補充就不重述。預設開啟。\n這是偏好，不是限制：需要拆解、說明或合併結果時，主對話仍會自己寫。只用在開了「指揮」的 Agent。下一個回合生效。",
  "web.step_reminder": "Agent 上一回合有步驟沒標完成時，你或主對話送下一則訊息會附一句提醒，請它更新。預設開啟。\n多用約 100 token。步驟沒有變動時只提醒一次。下一個回合生效。",
  "web.search": "在頂列找對話、任務、Agent、Artifacts、流程、環境、頁面與設定，也可以按 ⌘K (Mac) 或 Ctrl+K。預設開啟。\n關閉後頂列不顯示，快捷鍵也沒有作用。",
  "web.text_app": "在對話中檢視檔案時，用這台 Mac 的哪個 App 開。預設是系統的文字編輯器。\n圖片與 PDF 一律用「預覽程式」。App 要裝在「應用程式」資料夾。在 Linux 只打開檔案所在的資料夾。",
};

type Risk = readonly [when: (v: string | boolean) => boolean, text: string];
const is = (...values: (string | boolean)[]) => (v: string | boolean) => values.includes(v);
const filled = (v: string | boolean) => splitList(String(v)).length > 0;
const has = (...items: string[]) => (v: string | boolean) => splitList(String(v)).some((x) => items.includes(x));

/** 會降低防護的值 → 選到時顯示在欄位下方的後果 (docs/web/design.md 的 B5)；不在 HELP 重複 */
const RISKS: Record<string, readonly Risk[]> = {
  "lobby.enabled": [[is(true), "Agent 可以互相 @：被惡意內容誘導的 Agent，可能指使權限較大的 Agent"]],
  "lobby.mentions": [[(v) => /^[0-9]+$/.test(String(v)) && Number(v) > 6, "次數越多，被誘導的 Agent 能指使別人的機會越多，也更耗用量"]],
  "db.create_databases": [[is(true), "所有 Agent 共用一個帳號：任何 Agent 都能刪除其他 Agent 建立的 database"]],
  "agent.npm_min_age_days": [[(v) => /^[0-9]+$/.test(String(v)) && Number(v) < 3, "比較可能裝到剛發佈的惡意版本"]],
  "backup.agent_files": [[is(false), "刪除或重建虛擬機後，還沒 push 的內容救不回來"]],
  "agent.git_discard": [[is("allow"), "沒提交的變更會直接丟掉，救不回來"]],
  "agent.decoys": [[is(false), "憑證檔被讀取時不會發現"]],
  "agent.decoy_locations": [[(v) => DECOY_LOCATIONS.t === "subset" && splitList(String(v)).length < DECOY_LOCATIONS.options.length, "沒選的位置被讀取時不會發現"]],
  "gitlab.mr.allow_untrusted_creators": [[is(true), "任何人寫的 MR 都會交給 Agent 處理，可能夾帶要它做壞事的指示"]],
  "gitlab.issue.allow_untrusted_creators": [[is(true), "任何人寫的 Issue 都會交給 Agent 處理，可能夾帶要它做壞事的指示"]],
  "gitlab.mr.comments": [[is("allow"), "Agent 的留言會直接出現在 MR，不先給你看"]],
  "gitlab.issue.comments": [[is("allow"), "Agent 的留言會直接出現在 Issue，不先給你看"]],
  "gitlab.perm.push_ci": [[is("allow"), "Agent 改的 CI 設定會直接在 GitLab 執行"]],
  "gitlab.perm.mr_update": [[is("allow"), "Agent 會直接改 MR 的 reviewer，不再問你"]],
  "gitlab.perm.approve": [[is("allow"), "Agent 的 approve 會算進合併的條件，不再問你"]],
  "gitlab.perm.pipeline": [[is("allow"), "Agent 會直接執行 CI，用掉額度；CI 有自動部署時也會跟著執行"]],
  "gitlab.perm.merge": [[is("allow"), "Agent 會直接合併 MR，不再問你。合併後收不回，只能另外 revert"]],
  "gitlab.read.images": [[is("all"), "圖片可能藏有要 Agent 做壞事的指示，你不一定看得出來"]],
  "gitlab.push_foreign": [[is("allow"), "Agent 會直接推到別人的分支，不再問你"]],
  "gitlab.push_key_shapes": [[is("notify"), "如果是真的金鑰，會留在 GitLab 上"]],
  "gitlab.push_secrets": [[is("notify"), "秘密會留在 GitLab 上"]],
  "gitlab.static_scan": [[is(false), "待辦頁不再顯示掃描結果，要靠 Agent 自己檢查"]],
  "tool_scan.enabled": [[is(false), "規則都不會檢查"]],
  "tool_scan.commands": [[is(false), "用 curl 等指令送出時不會發現"]],
  "tool_scan.scripts": [[is(false), "內容寫在 script 或上傳的檔案裡時不會發現"]],
  "tool_scan.web": [[is(false), "寫在網址或搜尋關鍵字裡時不會發現"]],
  "tool_scan.mcp": [[is(false), "傳給 MCP Server 時不會發現"]],
  "tool_scan.posts": [[is(false), "寫到 GitLab 與 GitHub 時不會發現"]],
  "tool_scan.results.enabled": [[is(false), "讀到疑似指示時不會提醒"]],
  "tool_scan.results.web": [[is(false), "網頁裡的疑似指示不會提醒"]],
  "tool_scan.results.mcp": [[is(false), "MCP Server 回覆裡的疑似指示不會提醒"]],
  "tool_scan.results.hosts": [[is(false), "Issue、MR 與留言裡的疑似指示不會提醒"]],
  "tool_scan.results.output": [[is(false), "檔案與指令輸出裡的疑似指示不會提醒"]],
  "tool_scan.results.agents": [[is(false), "其他 Agent 訊息裡的疑似指示不會提醒"]],
  "tool_scan.results.overrides": [[is("off"), "這類內容不會提醒"]],
  "tool_scan.results.identity": [[is("off"), "這類內容不會提醒"]],
  "tool_scan.results.conceal": [[is("off"), "這類內容不會提醒"]],
  "tool_scan.results.exfil": [[is("off"), "這類內容不會提醒"]],
  "tool_scan.results.commands": [[is("off"), "這類內容不會提醒"]],
  "tool_scan.results.verdict": [[is("off"), "這類內容不會提醒"]],
  "tool_scan.results.hidden": [[is("off"), "這類內容不會提醒"]],
  "sca.enabled": [[is(false), "有漏洞、惡意或 AGPL 的套件不會提醒你"]],
  "sca.license_agpl": [[is("off"), "用到 AGPL 套件時不會提醒你"]],
  "sca.license_gpl": [[is("off"), "用到 GPL 套件時不會提醒你"]],
  "sca.license_unknown": [[is("off"), "查不到授權的套件不會提醒你"]],
  "sca.min_age_days": [[(v) => /^[0-9]+$/.test(String(v)) && Number(v) < 3, "剛發佈的惡意版本比較不會被提醒"]],
  "sca.lookup": [[is(false), "多數套件查不到授權與發佈時間"]],
  "gitlab.force_push": [[is("allow"), "遠端的 commit 可能遺失"]],
  "gitlab.comment_any": [[is("allow"), "Agent 會直接在沒接手的 MR、Issue 留言，不再問你"]],
  "gitlab.label_any": [[is("allow"), "Agent 可能加上觸發 label，讓 bot 開始新任務，不再問你"]],
  "permissions.redefine": [[is("silent"), "指令被換成別的時，不會通知你"]],
  "permissions.package_source": [[is("silent", "notify"), "套件會從別的來源安裝，不經過 uran 的檢查"]],
  "gitlab.comment_filters.mentions": [
    [is("users"), "可能通知到名單外的人"],
    [is("any"), "可能一次通知很多人"],
  ],
  "gitlab.comment_filters.refs": [[is(false), "會在其他專案留下引用紀錄"]],
  "gitlab.comment_filters.links": [[is(false), "留言裡的 GitLab 網址會變成連結"]],
  "gitlab.comment_filters.embeds": [[is(false), "圖片會連到外部，可能夾帶資料"]],
  "gitlab.comment_visibility": [[is("public"), "看得到這個 MR、Issue 的人都看得到留言"]],
  "gitlab.extra_branch_prefixes": [[filled, "這些開頭的既有分支，別人建立的也會直接推"]],
  "gitlab.push_ci_merge_base": [[filled, "從舊 commit 開的分支，不經核准就會用當時的舊 CI 設定執行"]],
  "gitlab.push_merge_own_only": [[filled, "merge 進來的內容含秘密時不會發現"]],
  "github.extra_branch_prefixes": [[filled, "這些開頭的既有分支，別人建立的也會直接推"]],
  "github.repo_claude.keep": [[has("claude_dir", "mcp"), "repo 可以改變 Agent 的行為"]],
  "github.perm.push_ci": [[is("allow"), "Agent 改的 workflow 會直接在 GitHub Actions 執行"]],
  "github.public_repos": [[is("allow"), "送出後所有人都看得到，刪除後仍可能留有副本"]],
  "github.push_foreign": [[is("allow"), "Agent 會直接推到別人的分支，不再問你"]],
  "github.force_push": [[is("allow"), "遠端的 commit 可能遺失"]],
  "github.push_key_shapes": [[is("notify"), "如果是真的金鑰，會留在 GitHub 上"]],
  "github.push_secrets": [[is("notify"), "秘密會留在 GitHub 上"]],
  "github.static_scan": [[is(false), "待辦頁不再顯示掃描結果，要靠 Agent 自己檢查"]],
  "gitlab.repo_claude.keep": [[has("claude_dir", "mcp"), "repo 可以改變 Agent 的行為"]],
};

/** 草稿的值會降低防護時的後果；不會時為 null */
export function riskOf(key: string, value: string | boolean): string | null {
  return RISKS[key]?.find(([when]) => when(value))?.[1] ?? null;
}

/**
 * 儲存後要按「套用」(或執行 `uran start`) 才生效的鍵 (重建 agent image 或容器、core daemon 換上設定或重啟)；
 * 依 HELP 的說明。其他鍵 (例如環境的 Claude 設定) 由系統頁的「套用」重建環境容器
 */
export const START_KEYS: ReadonlySet<string> = new Set([
  "workspace",
  "engine",
  "agent.memory",
  "agent.cpus",
  "agent.vm_cache",
  "agent.git_user_name",
  "agent.git_user_email",
  "agent.npm_min_age_days",
  "agent.apt_packages",
  "agent.lsp",
  "db.enabled",
  "web.idle_minutes",
  "web.max_hours",
]);

/** 需要 uran start 的鍵：[`START_KEYS`] 與所有 `gitlab.*`、`github.*` (core daemon 與 oberon 在套用時換上) */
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
  if (kind.t === "list" && kind.inherit && Array.isArray(v) && v.length === 0) return NOBODY;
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
      const e = kind.check?.(s) ?? null;
      return e ? { error: e } : { value: Number(s) };
    }
    case "agent":
      return { value: s === "" ? null : s };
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
      if (kind.inherit && s === NOBODY) return { value: [] };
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

/** 沒有設定 `web.new_chat_agent` */
export const FIRST_AGENT = "清單的第一個";

/** 草稿的值給人看的文字 (選項用名稱、清單以頓號分隔) */
export function draftText(kind: Kind, v: string | boolean): string {
  if (kind.t === "bool") return v === true ? "開啟" : "關閉";
  const s = String(v);
  const options: readonly { value: string; label: string }[] = kind.t === "perm" ? permOptions({ ...kind, allow: "" }) : kind.t === "choice" || kind.t === "subset" ? kind.options : [];
  if (kind.t === "agent") return s === "" ? FIRST_AGENT : s;
  const name = (x: string) => options.find((o) => o.value === x)?.label ?? (x === "mixed" ? MIXED_LABEL : x === NOBODY ? "沒有人" : x);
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
export const SECRET_NAMES = ["anthropic-api-key", "claude-oauth-token", "gitlab-bot-token", "github-app-key"] as const;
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

/** 要在終端機確認的提案的說明 (ⓘ)：提議的值 (恢復預設時為「恢復預設」) 與套用方式；輸入框仍是目前的值 */
export function pendingTip(proposed: string | null | undefined): string {
  const v = proposed == null ? "恢復預設" : proposed === "" ? "(空白)" : proposed;
  return `提議的值：${v}。確認後才套用 (輸入框是目前的值)`;
}
