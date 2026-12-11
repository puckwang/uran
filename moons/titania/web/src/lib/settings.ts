// 設定表單：各分頁的欄位、草稿 (字串或布林) 與目前值的轉換、修改的比對。
// 鍵與型別與 moons/titania/proto/src/settings.rs 的 SETTINGS 相同；能不能改 (writable) 以伺服器為準。

import type { ConfigChange, ConfigEntry, SettingValue } from "../api/types";
import { checkText, type Check } from "./validate";

export type FormSection = "general" | "agent" | "gitlab" | "auto" | "db" | "webui";

export type Kind = { t: "bool" } | { t: "int" } | { t: "text"; mono?: boolean; check?: (s: string) => Check } | { t: "choice"; options: readonly { value: string; label: string }[] } | { t: "list"; inherit?: boolean }
  /** 選項的子集合 (勾選框)；warn 的選項勾選時顯示警告 */
  | { t: "subset"; options: readonly { value: string; label: string; warn?: string }[] };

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
/** 未設定時沿用 `gitlab.trusted_users` 的清單：清空 = 恢復未設定 (送 null) */
const INHERIT_LIST: Kind = { t: "list", inherit: true };
const choice = (...o: [string, string][]): Kind => ({ t: "choice", options: o.map(([value, label]) => ({ value, label })) });
const ASK_AUTO = choice(["ask", "詢問"], ["auto", "自動"]);
const POLICY = choice(["deny", "禁止"], ["ask", "詢問"], ["allow", "允許"]);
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
  ],
  gitlab: [
    {
      title: "連線",
      rows: [
        { key: "gitlab.enabled", label: "啟用", kind: BOOL },
        { key: "gitlab.url", label: "網址", kind: MONO },
        { key: "gitlab.bot_username", label: "Bot 帳號", kind: MONO },
        { key: "gitlab.poll_interval", label: "輪詢間隔 (秒)", kind: INT },
      ],
    },
    {
      title: "範圍",
      rows: [
        { key: "gitlab.projects", label: "專案", kind: LIST },
        { key: "gitlab.groups", label: "群組", kind: LIST },
        { key: "gitlab.exclude.projects", label: "排除的專案", kind: LIST },
        { key: "gitlab.exclude.groups", label: "排除的群組", kind: LIST },
        { key: "gitlab.read_mr_out_of_scope", label: "讀取範圍外的 MR", kind: choice(["ask", "詢問"], ["deny", "禁止"]) },
        { key: "gitlab.comment_any", label: "對任一 MR、Issue 留言", kind: POLICY },
        { key: "gitlab.trusted_users", label: "信任的使用者", kind: LIST },
      ],
    },
    {
      title: "允許的動作",
      rows: [
        { key: "gitlab.allow.review_mr", label: "審查 MR", kind: BOOL },
        { key: "gitlab.allow.process_issue", label: "處理 Issue", kind: BOOL },
        { key: "gitlab.allow.comment", label: "留言", kind: BOOL },
        { key: "gitlab.allow.issue_update", label: "更新 Issue", kind: BOOL },
        { key: "gitlab.allow.clone", label: "Clone", kind: BOOL },
        { key: "gitlab.allow.push", label: "Push", kind: BOOL },
        { key: "gitlab.allow.create_mr", label: "建立 MR", kind: BOOL },
        { key: "gitlab.allow.approve", label: "Approve", kind: BOOL },
        { key: "gitlab.allow.mr_update", label: "更新 MR", kind: BOOL },
      ],
    },
    {
      title: "MR",
      rows: [
        { key: "gitlab.mr.triggers", label: "To-Do 觸發", kind: { t: "subset", options: [{ value: "reviewer", label: "指定 reviewer" }, { value: "mention", label: "@bot" }] } },
        { key: "gitlab.mr.label", label: "觸發 label", kind: MONO },
        { key: "gitlab.mr.allow_untrusted_creators", label: "接受不信任的建立者", kind: BOOL },
        { key: "gitlab.mr.max_changed_files", label: "變更檔案上限", kind: INT },
        { key: "gitlab.mr.large_mr", label: "超過上限時", kind: choice(["skip", "略過"], ["ask", "詢問"], ["review", "審查"]) },
        { key: "gitlab.mr.max_related", label: "相關 MR 上限", kind: INT },
        { key: "gitlab.mr.comment_draft", label: "留言先存成 draft", kind: BOOL },
        { key: "gitlab.mr.trusted_users", label: "信任的使用者", kind: INHERIT_LIST },
      ],
    },
    {
      title: "Issue",
      rows: [
        { key: "gitlab.issue.triggers", label: "To-Do 觸發", kind: { t: "subset", options: [{ value: "assignee", label: "指派" }, { value: "mention", label: "@bot" }] } },
        { key: "gitlab.issue.label", label: "觸發 label", kind: MONO },
        { key: "gitlab.issue.allow_untrusted_creators", label: "接受不信任的建立者", kind: BOOL },
        { key: "gitlab.issue.trusted_users", label: "信任的使用者", kind: INHERIT_LIST },
      ],
    },
    {
      title: "核准",
      rows: [
        { key: "gitlab.approval.push_ci", label: "Push 與 CI", kind: ASK_AUTO },
        { key: "gitlab.approval.approve", label: "Approve", kind: ASK_AUTO },
      ],
    },
    {
      title: "Push 的分支",
      rows: [
        { key: "gitlab.branch_prefix", label: "分支前綴", kind: MONO },
        { key: "gitlab.extra_branch_prefixes", label: "其他分支前綴", kind: LIST },
        { key: "gitlab.force_push", label: "Force push", kind: POLICY },
        { key: "gitlab.force_push_branches", label: "可 force push 的分支", kind: LIST },
      ],
    },
    {
      title: "其他",
      rows: [
        { key: "gitlab.comment_visibility", label: "留言可見度", kind: choice(["internal", "內部"], ["public", "公開"]) },
        { key: "gitlab.comment_prefix", label: "留言前綴", kind: MONO },
        { key: "gitlab.comment_suffix", label: "留言後綴", kind: MONO },
        { key: "gitlab.repo_claude.keep", label: "保留的 Claude 設定", kind: LIST },
        { key: "gitlab.state_labels", label: "狀態 label", kind: BOOL },
      ],
    },
  ],
  auto: [
    {
      title: "Auto",
      rows: [
        { key: "auto.duration_minutes", label: "期間 (分鐘)", kind: INT },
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
      ],
    },
  ],
};

/** 每個設定的說明 (做什麼、預設、副作用；依 docs/configuration.md)。所有表單的鍵都要有 */
export const HELP: Record<string, string> = {
  engine: "容器引擎。auto 時自動偵測 Podman 或 Docker。預設 auto。",
  workspace: "agent 的工作區 (主機上的絕對路徑)，掛在容器的 /workspace。預設在家目錄下。儲存後為待確認；舊資料不搬移，下次啟動時重建 agent 與 oberon 容器。",
  "agent.memory": "agent 容器的記憶體上限，需單位 (k、m、g)，至少 512m。預設 8g。下次啟動時重建 agent 容器。",
  "agent.cpus": "agent 容器的 CPU 上限。預設 4；超過容器引擎可用的數量時自動調降。",
  "agent.git_user_name": "agent commit 的作者名稱。預設 Claude Agent。uran start 重建容器後生效。",
  "agent.git_user_email": "agent commit 的作者 email。預設 claude-agent@localhost。uran start 重建容器後生效。",
  "agent.image_max_age_days": "agent image 建置超過這麼多天時提醒重建。預設 7，0 為不提醒。",
  "agent.npm_min_age_days": "建置 agent image 時，Claude Code、Playwright 與其相依只用發佈超過這麼多天的版本。預設 3；縮短或 0 會放寬。改變後下次啟動重建 image。",
  "agent.apt_packages": "agent image 額外安裝的 Ubuntu 套件。預設空。安裝時以 root 執行套件的腳本；網頁上唯讀。",
  "agent.lsp": "開 session 時載入的 language server，讓 agent 查定義、引用與型別。預設不載入。C# 會執行 repo 的程式，屬於放寬。uran start 重建 image 後生效。",
  "agent.decoys": "在每個執行中的 Environment 放誘餌檔 (repo 之外的固定路徑)；有程式開啟、讀取、修改時立即停止整個 Environment、寫稽核並在總覽提醒，解除後才會再啟動。關閉時不放也不監看。",
  "agent.decoy_locations": "誘餌放在哪裡。預設全部。系統目錄：/opt/backup、/srv/deploy、/var/backups；agent home：~/.ssh 的私鑰與 ~/.kube/config (所有 Environment 共用，碰到時每個執行中的 Environment 都會停止)；/root：只有提權後才讀得到。移除位置屬於放寬。",
  "agent.telemetry": "傳送 Claude Code 的使用統計到 Anthropic。預設關閉；關閉時依 feature gate 開放的功能 (例如 Advisor) 無法使用。下一個 session 生效。",
  "gitlab.enabled": "啟用 GitLab connector (oberon)。預設關閉；還需要設定 bot token。",
  "gitlab.url": "GitLab 的網址 (https://host[:port])。預設無。儲存後為待確認。",
  "gitlab.bot_username": "bot 帳號。預設無。",
  "gitlab.poll_interval": "輪詢間隔 (秒，60 到 3600)。預設 60。",
  "gitlab.projects": "bot 管的專案 (路徑或 id，最多 100)。MR、Issue、clone、push 都只限範圍內。",
  "gitlab.groups": "bot 管的群組 (含子群組，最多 100)。",
  "gitlab.exclude.projects": "排除的專案 (路徑或 id，最多 100)：即使在範圍內的群組中也不處理。移除排除項目會放寬。",
  "gitlab.exclude.groups": "排除的群組 (含子群組，最多 100)：即使在範圍內也不處理。移除排除項目會放寬。",
  "gitlab.comment_any": "agent 不必 claim 任務，就能對範圍內任一 MR 或 Issue 留言 (comment_on)。預設詢問：每則留言經 uran 核准；允許時直接送出。留言照常清洗並比對秘密，需要「留言」能力。往允許改會放寬。",
  "gitlab.read_mr_out_of_scope": "agent 讀取範圍外的 MR：詢問 (每次經 uran 核准) 或禁止。從禁止改為詢問會放寬。",
  "gitlab.trusted_users": "可觸發任務的使用者 (最多 100)；只有他們 @bot 的留言是對 agent 說的話。",
  "gitlab.allow.review_mr": "處理 MR。預設開啟。開啟需確認範圍。",
  "gitlab.allow.process_issue": "處理 Issue。預設開啟。",
  "gitlab.allow.comment": "在 GitLab 留言。預設開啟。",
  "gitlab.allow.issue_update": "更新 Issue。預設關閉。",
  "gitlab.allow.clone": "clone 範圍內的 repo。預設開啟。",
  "gitlab.allow.push": "push 到分支前綴開頭的分支。預設開啟。",
  "gitlab.allow.create_mr": "開 MR (需要 push)。預設開啟。",
  "gitlab.allow.approve": "approve MR。預設關閉。",
  "gitlab.allow.mr_update": "設定 MR 的 reviewer。預設關閉。",
  "gitlab.mr.triggers": "哪些 GitLab To-Do 會成為任務：把 bot 指定為 reviewer、在 MR 或留言 @bot。預設都開；都關掉時只剩觸發 label 與手動建立。開啟屬於放寬。",
  "gitlab.issue.triggers": "哪些 GitLab To-Do 會成為任務：把 Issue 指派給 bot、在 Issue 或留言 @bot。預設都開；都關掉時只剩觸發 label 與手動建立。開啟屬於放寬。",
  "gitlab.mr.label": "帶這個 label 的 MR 成為任務 (不需 @bot)。預設 ai-review；空白為關閉。",
  "gitlab.mr.allow_untrusted_creators": "建立者不在信任名單也處理 (任務標為 untrusted)。預設關閉。",
  "gitlab.mr.max_changed_files": "MR 變更檔案數的上限 (1 到 1000)。預設 200。",
  "gitlab.mr.large_mr": "變更檔案超過上限時：略過、詢問 (等待核准) 或照常審查。預設詢問。",
  "gitlab.mr.max_related": "agent 一次請求一併處理的其他 MR 上限 (1 到 20)，每次請求都要核准。預設 5；提高會放寬。",
  "gitlab.mr.comment_draft": "Agent 在 MR 上的留言 (comment、comment_on、request_changes) 存成 bot 的 draft note，由你在任務面板全部送出或刪除；Issue 不受影響。預設關閉；關閉屬於放寬。",
  "gitlab.mr.trusted_users": "MR 的信任名單；有設定時取代 GitLab 信任的使用者。清空為沿用。",
  "gitlab.issue.label": "帶這個 label 的 Issue 成為任務。預設 ai-task；空白為關閉。",
  "gitlab.issue.allow_untrusted_creators": "建立者不在信任名單也處理 (任務標為 untrusted)。預設關閉。",
  "gitlab.issue.trusted_users": "Issue 的信任名單；有設定時取代 GitLab 信任的使用者。清空為沿用。",
  "gitlab.approval.push_ci": "push 改到 CI 設定時：詢問 (需要核准) 或自動。預設詢問。",
  "gitlab.approval.approve": "bot approve 或 unapprove MR 時：詢問或自動。預設詢問。",
  "gitlab.force_push": "不是 fast-forward 的 push：禁止、詢問 (每次經 uran 核准，綁定新舊 commit) 或允許。容器內的 git push --force 也依此設定 (詢問時 Claude Code 會詢問；auto 為 headless，等於禁止)。預設詢問；放寬需確認。",
  "gitlab.force_push_branches": "可以 force push 的分支 pattern (* 為萬用字元，仍須符合分支前綴)。空白為只有 bot 的分支 (分支前綴*)。",
  "agent.audit_source": "稽核紀錄 (Tool、Prompt、拒絕的操作) 的來源。預設 OpenTelemetry；組織的 Claude Code 設定以自己的 OTel 變數蓋掉 uran 的時候改用 Hook。Hook 的拒絕由事件推得，使用者拒絕的在下一個 prompt 才送出；改為 Hook 屬於放寬。重建 agent 容器後生效 (系統 → 套用)。",
  "agent.git_discard": "容器內丟棄未提交變更的 git reset --hard、git clean -fd：禁止、詢問或允許。預設詢問 (auto 為 headless，等於禁止)。重建 agent 容器後生效 (系統 → 套用)。",
  "gitlab.branch_prefix": "agent 只能 push 這個前綴 (或「其他分支前綴」) 的分支。預設 uran/。",
  "gitlab.extra_branch_prefixes": "除了「分支前綴」以外也允許 push 的前綴 (例：fix/、feat-)，一行一個，最多 10 個，規則同分支前綴。增加會放寬，需確認。",
  "gitlab.comment_visibility": "留言為內部 (只有專案成員看得到) 或公開。預設內部。下次啟動生效。",
  "gitlab.comment_prefix": "加在 agent 的留言與回覆、送出審查的總結、MR 描述之前 (一行，最多 255 字；{agent} 換成 Agent 名稱；可用 sub、sup、b、i、em、strong、small、br 標籤，例：<sub>此內容由 {agent} 產生。</sub>)。不能以 / 開頭 (quick action)，不能有 @mention 與圖片。空白為不加。下次啟動生效。",
  "gitlab.comment_suffix": "加在上述內容之後，規則同留言前綴。空白時 MR 描述仍以「由 uran agent 產生」結尾。下次啟動生效。",
  "gitlab.repo_claude.keep": "clone 的 repo 保留哪些 Claude 設定：claude_md、claude_dir、mcp。預設 claude_md；保留更多會放寬。",
  "gitlab.state_labels": "以 agent:: label 顯示任務狀態。預設開啟。",
  "auto.duration_minutes": "開啟 Agent 的 Auto 時預設的期間 (1 到 1440 分鐘)。預設 30。並行數、每個任務的分鐘數與規則在各 Agent 設定。",
  "db.enabled": "啟動 PostgreSQL (agent 可用)。預設關閉。下次啟動生效。",
  "web.enabled": "啟用 WebUI。網頁上唯讀。",
  "web.port": "WebUI 的 port。預設 1781。網頁上唯讀。",
  "web.hostname": "WebUI 網址的網域。預設 localhost；改成其他名稱時要以 uran web cert 設定自備憑證，並讓名稱解析到 127.0.0.1。仍只監聽本機。網頁上唯讀。",
  "web.user": "WebUI 的帳號。預設 uran。網頁上唯讀。",
  "web.idle_minutes": "閒置多久自動登出 (5 到 480 分鐘)。預設 30。延長屬於放寬。重啟 core daemon (uran start) 後生效。",
  "web.max_hours": "登入後最多多久要重新登入 (1 到 72 小時)。預設 12。延長屬於放寬。重啟 core daemon (uran start) 後生效。",
  "web.chat_minutes": "對話每個回合最多跑多久 (1 到 1440 分鐘)，到了停止，下一句接續。預設 300。等你回答權限詢問的時間不計入 (最多不計入同樣的長度)；沒回答而逾時的不扣除。延長屬於放寬。下一個回合生效。",
};

/**
 * 儲存後要在終端機執行 `uran start` 才生效的鍵 (重建 agent image、以新的資源限制或位置重建容器、重啟 core daemon)；
 * 依 HELP 的說明。其他鍵 (例如 Environment 的 Claude 設定) 由系統頁的「套用」重建 Environment 容器
 */
export const START_KEYS: ReadonlySet<string> = new Set([
  "workspace",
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

/** 需要 uran start 的鍵：[`START_KEYS`] 與所有 `gitlab.*` (core daemon 與 oberon 啟動時讀入，uran start 時依設定的 hash 重啟) */
export function needsStart(key: string): boolean {
  return START_KEYS.has(key) || key.startsWith("gitlab.");
}

/** 這次變更中需要 uran start 的列的名稱 (GitLab 的加上「GitLab」以免與其他分頁的同名欄位混淆) */
export function startNeeded(rows: readonly Row[]): string[] {
  return rows.filter((r) => needsStart(r.key)).map((r) => (r.key.startsWith("gitlab.") ? `GitLab ${r.label}` : r.label));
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
  for (const r of rowsOf(groups)) d[r.key] = toDraft(r.kind, entries.find((e) => e.key === r.key)?.value);
  return d;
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
  return rowsOf(groups).filter((r) => writable(r.key) && r.key in draft && !same(r.kind, base[r.key] ?? "", draft[r.key]!));
}

/** 要送出的變更；有欄位不合格時回各欄位的錯誤 */
export function buildChanges(rows: Row[], draft: Draft): { changes: ConfigChange[] } | { errors: Record<string, string> } {
  const changes: ConfigChange[] = [];
  const errors: Record<string, string> = {};
  for (const r of rows) {
    const v = toValue(r.kind, draft[r.key] ?? "");
    if ("error" in v) errors[r.key] = v.error;
    else changes.push({ key: r.key, value: v.value });
  }
  return Object.keys(errors).length > 0 ? { errors } : { changes };
}

/** 網頁可寫入的 Secret (與 proto 的 SecretName 相同) */
export const SECRET_NAMES = ["anthropic-api-key", "claude-oauth-token", "github", "gitlab-bot-token"] as const;
export type SecretName = (typeof SECRET_NAMES)[number];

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
