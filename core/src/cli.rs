//! 命令列定義。

use std::ffi::OsString;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "uran",
    version,
    about = "Uran System CLI: run AI agents in a sandboxed container environment"
)]
#[command(arg_required_else_help = true, disable_help_subcommand = true)]
pub struct Cli {
    /// 時間以 UTC 顯示 (預設為主機時區)
    #[arg(long, global = true)]
    pub utc: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum UpdateTarget {
    /// 只重裝 Claude Code，其他部分沿用；開著的 session 不中斷，結束後才換上
    Claude,
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// 啟動整個系統 (image 缺少或過期時先建置)：egress、portia、稽核、agent 容器，db 依設定
    Start {
        /// agent image 不用快取重建 (取得最新的 Claude Code) 並重建 agent 容器；有 session 時拒絕
        #[arg(long)]
        rebuild: bool,
    },
    /// 查有沒有新版的 Claude Code 與 uran；`uran update claude` 更新 agent image 內的 Claude Code
    Update {
        /// 更新的對象；省略時只查詢，不更新
        #[arg(value_enum)]
        what: Option<UpdateTarget>,
    },
    /// 停止 core daemon 與所有容器；容器保留，下次 `uran start` 沿用 (設定改變時重建)
    Stop,
    /// 停止並移除所有容器與網路 (image、volume、workspace 與設定保留；下次 `uran start` 重建)
    Down,
    /// 在 agent 容器內開一個 session (claude)；每個名稱有自己的資料夾 `<workspace>/<name>/` (預設 `~/uran-workspace`)
    Agent {
        /// agent 名稱 (小寫英數與 `-`，英文字母開頭)；省略時為 `main` (沒有 `main` 而有 `default` 時為 `default`)
        name: Option<String>,
        /// 開 bash 而不是 claude
        #[arg(long)]
        shell: bool,
        /// 啟動 Remote Control 的 server (`claude remote-control`)：以手機的 Claude app 或 claude.ai/code 開 session。
        /// 需要終端機與容器內的 claude.ai `/login`；`--` 之後的參數交給 remote-control，見 docs/cli/agents.md
        #[arg(long, conflicts_with_all = ["shell", "edit_claude", "remove", "rename", "model", "permission_mode", "coordinate", "mcp", "modes", "thread_depth", "effort", "parallel", "subagent_model", "compact", "pending_approvals", "pending_per_action", "files", "yes"])]
        remote: bool,
        /// 在專用的編輯容器內修改使用者層級的 Claude 設定 (~/.uran/claude)：結束後檢查、顯示差異，確認才套用
        #[arg(long, conflicts_with_all = ["name", "shell", "args"])]
        edit_claude: bool,
        /// 編輯容器內 agent 改檔或執行指令前不先詢問 (結束後仍需確認差異)
        #[arg(long, requires = "edit_claude")]
        no_ask: bool,
        /// 刪除這個 Agent (設定與 Tool 權限；workspace 的資料夾保留)。有 session 或持有任務時拒絕
        #[arg(long, requires = "name", conflicts_with_all = ["shell", "args", "edit_claude"])]
        remove: bool,
        /// 改名：搬移 workspace 的資料夾與 Tool 權限；有 session、持有任務或待核准時拒絕
        #[arg(long, value_name = "NEW", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove"])]
        rename: Option<String>,
        /// 設定 Agent 的模型 (claude 的 `--model`，例：opus、sonnet)；`default` 清除。下一個 session 生效
        #[arg(long, value_name = "MODEL", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        model: Option<String>,
        /// 設定 Agent 的 permission mode (default、acceptEdits、plan、auto、dontAsk；不含 bypassPermissions)；
        /// `inherit` 清除 (沿用 settings.json 的 defaultMode)。session 與任務回合都適用，下一個 session 生效
        #[arg(long, value_name = "MODE", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        permission_mode: Option<String>,
        /// 設定開了指揮時可指揮的其他 Agent (以逗號分隔；`*` 為全部；空字串為只有自己)，見 docs/web/threads.md
        #[arg(long, value_name = "AGENTS", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        coordinate: Option<String>,
        /// 設定可以使用的 MCP Server (所在 Environment 的，以逗號分隔；空字串為都不能用)，下一個 session 生效
        #[arg(long, value_name = "SERVERS", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        mcp: Option<String>,
        /// 設定工作模式 (以逗號分隔：chat、coordinate、tasks；chat 一律開，可省略)，見 docs/web/modes.md
        #[arg(long, value_name = "MODES", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        modes: Option<String>,
        /// 設定 Thread 最多幾層 (1 到 3)
        #[arg(long, value_name = "N", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        thread_depth: Option<u8>,
        /// 設定 effort (low、medium、high、xhigh、max)；`default` 清除 (Claude Code 的預設)。下一個 session 生效
        #[arg(long, value_name = "EFFORT", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        effort: Option<String>,
        /// 設定同時執行的任務回合上限 (1 到 8)
        #[arg(long, value_name = "N", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        parallel: Option<u8>,
        /// 設定 Agent 自己開的 subagent 的模型；`default` 清除。下一個 session 生效
        #[arg(long, value_name = "MODEL", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        subagent_model: Option<String>,
        /// 自動壓縮 context：`on` (預設) 或 `off`。下一個 session 生效
        #[arg(long, value_name = "on|off", value_parser = ["on", "off"], requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        compact: Option<String>,
        /// 設定等待中的核准上限 (1 到 100，預設 20)；提高時要加 `--yes`
        #[arg(long, value_name = "N", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        pending_approvals: Option<u8>,
        /// 設定其中同一種操作的上限 (1 到 20，預設 3)；提高時要加 `--yes`
        #[arg(long, value_name = "N", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        pending_per_action: Option<u8>,
        /// 資料夾放在哪裡：`vm` (容器引擎的 volume，macOS 上讀寫較快，Finder 看不到) 或 `mac` (workspace，預設)。
        /// 立即搬移並重新啟動 uran；要先結束所有 session，見 docs/cli/agents.md
        #[arg(long, value_name = "vm|mac", value_parser = ["vm", "mac"], requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename", "model", "permission_mode", "coordinate", "mcp", "modes", "thread_depth", "effort", "parallel", "subagent_model", "compact", "pending_approvals", "pending_per_action"])]
        files: Option<String>,
        /// 確認提高 `--pending-approvals` 或 `--pending-per-action`，或不詢問就以 `--files` 搬移
        #[arg(long, requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        yes: bool,
        /// `--` 之後的參數原樣交給 claude (或 `--shell` 時的指令)
        #[arg(last = true)]
        args: Vec<OsString>,
    },
    /// 服務、agent 容器與 core daemon 的狀態
    Status,
    /// Task List：agent 透過 MCP (miranda) 取得並完成的任務
    Task {
        #[command(subcommand)]
        cmd: TaskCmd,
    },
    /// 需要你核准的 agent 操作 (GitLab 的寫入、套件、轉送、接手或轉移任務、提問等；`uran approval list` 列出)
    Approval {
        #[command(subcommand)]
        cmd: ApprovalCmd,
    },
    /// 誘餌檔：被碰到而停止、鎖住的 Environment
    Decoy {
        #[command(subcommand)]
        cmd: DecoyCmd,
    },
    /// WebUI 的對話：列出、查看、停止執行中的回合 (開始與送出只在 WebUI)
    Chat {
        #[command(subcommand)]
        cmd: ChatCmd,
    },
    /// 排程：定期開始一段對話，列出、暫停與立即執行 (含 agent 設定的稍後喚醒)
    Schedule {
        #[command(subcommand)]
        cmd: ScheduleCmd,
    },
    /// 流程：幾個 agent 的分工，列出、查看、執行與停止 (新增與修改在 WebUI)
    Flow {
        #[command(subcommand)]
        cmd: FlowCmd,
    },
    /// 追認：agent 先做的決定，列出、同意、改成別的作法
    Confirmations {
        #[command(subcommand)]
        cmd: ConfirmCmd,
    },
    /// 自我改善：回合中的狀況與核准的檢討，列出、匯出
    Improve {
        #[command(subcommand)]
        cmd: ImproveCmd,
    },
    /// agent 登記的 repo (push 的依據)：列出與刪除登記
    Repo {
        #[command(subcommand)]
        cmd: RepoCmd,
    },
    /// Environment：agent 容器、對外網域與套件白名單 (繼承全域、append 或 ignore)、生命週期
    Env {
        #[command(subcommand)]
        cmd: EnvCmd,
    },
    /// core daemon (由 `uran start` 在背景啟動；不需手動執行)
    #[command(hide = true)]
    Daemon,
    /// 稽核報表；參數交給 prospero report
    #[command(
        after_help = "例：uran audit --since week --section bash,denied\n參數：--since today|week|all|YYYY-MM-DD  --until YYYY-MM-DD  --section LIST  --limit N  --json  --tz +HHMM"
    )]
    Audit {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 把 agent 容器內的 port 轉送到主機的 127.0.0.1 (例如測試 dev server)；Ctrl-C 結束
    Forward {
        /// 容器內的 port (服務可以只聽容器的 localhost)
        #[arg(value_parser = clap::value_parser!(u16).range(1..))]
        container_port: u16,
        /// 主機上的 port (預設同容器 port；1024 以上)
        #[arg(value_parser = clap::value_parser!(u16).range(1024..))]
        host_port: Option<u16>,
        /// 容器所屬的 Environment
        #[arg(long, value_name = "ENV", default_value = crate::agents::DEFAULT_ENV)]
        env: String,
        /// 以 https://<NAME>.localhost:<web.dev_port> 開啟 (需要 uran 在執行中)
        #[arg(long, value_name = "NAME", conflicts_with = "host_port")]
        https: Option<String>,
    },
    /// 服務的 log (`daemon` 為 core daemon 的 log)
    Logs {
        #[arg(short, long)]
        follow: bool,
        #[arg(value_parser = LogSource::parse)]
        service: Option<LogSource>,
    },
    /// 對外網站白名單 (egress)
    Network {
        #[command(subcommand)]
        cmd: NetworkCmd,
    },
    /// 遠端的 uran：加入本機的 WebUI，或讓其他電腦的 uran 連到這台
    Host {
        #[command(subcommand)]
        cmd: HostCmd,
    },
    /// SSH 金鑰：agent 能登入指定的帳號@主機，但讀不到私鑰
    Ssh {
        #[command(subcommand)]
        cmd: SshCmd,
    },
    /// 權限模式：核准動作與 managed-settings 規則的 deny、ask、notify、silent
    Permission {
        #[command(subcommand)]
        cmd: PermissionCmd,
    },
    /// 呼叫工具前的掃描：Agent 要送到外部的內容含有指定的字串或 Pattern 時擋下、詢問或通知
    Scan {
        #[command(subcommand)]
        cmd: ScanCmd,
    },
    /// 套件白名單 (Portia)
    Package {
        #[command(subcommand)]
        cmd: PackageCmd,
    },
    /// 秘密 (API key、token)
    Secret {
        #[command(subcommand)]
        cmd: SecretCmd,
    },
    /// 加密 Secret、機密檔案與私鑰；省略子命令時顯示狀態
    Encrypt {
        #[command(subcommand)]
        cmd: Option<EncryptCmd>,
    },
    /// 其他設定
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// 逐筆確認 WebUI 提出的 workspace、gitlab.url 變更 (只在終端機；輸入 yes 才套用)
    Confirm,
    /// 所有 agent 共用的 skill、rule、command、agent、output style、hook (~/.uran/claude/)
    Claude {
        #[command(subcommand)]
        cmd: ClaudeCmd,
    },
    /// 內建 PostgreSQL
    Db {
        #[command(subcommand)]
        cmd: DbCmd,
    },
    /// 備份：對話、任務、記憶與設定。uran 執行時每 15 分鐘一份
    Backup {
        #[command(subcommand)]
        cmd: BackupCmd,
    },
    /// WebUI (https://<web.hostname>:<web.port>)：密碼、憑證、開啟瀏覽器
    Web {
        #[command(subcommand)]
        cmd: WebCmd,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum WebCmd {
    /// 設定登入密碼 (從終端機輸入兩次，不回顯)
    Passwd,
    /// 顯示把 uran 的本機 CA 加入 macOS 鑰匙圈的指令 (不修改鑰匙圈)
    Trust,
    /// 以預設瀏覽器開啟 WebUI
    Open,
    /// 使用自備的憑證與私鑰 (PEM；SAN 需涵蓋 web.hostname)，複製到資料目錄；--remove 改回本機 CA
    Cert {
        /// 憑證 (可含中繼憑證)
        #[arg(required_unless_present = "remove", requires = "key", conflicts_with = "remove")]
        cert: Option<std::path::PathBuf>,
        /// 私鑰 (未加密)
        #[arg(conflicts_with = "remove")]
        key: Option<std::path::PathBuf>,
        #[arg(long)]
        remove: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum TaskCmd {
    /// 新增任務；內文從 --body-file 或 stdin 讀入 (上限 64 KB)
    Add {
        /// 標題 (--mr 時可省略)
        title: Option<String>,
        #[arg(long)]
        body_file: Option<std::path::PathBuf>,
        /// 指定 MR (`<專案>!<iid>`，專案為 id 或 group/project)：建立這個 MR 的任務 (core daemon 取得資訊後放行)
        #[arg(long, conflicts_with = "issue")]
        mr: Option<String>,
        /// 指定 Issue (`<專案>#<iid>`)：建立這個 Issue 的任務 (同 --mr)
        #[arg(long)]
        issue: Option<String>,
        /// 指定給 Agent (只有它能 claim)；省略時不指定，任何 Agent 依 claim 權限接手
        #[arg(long)]
        agent: Option<String>,
    },
    /// 列出未結束的任務 (--all 含已結束)
    List {
        #[arg(long)]
        all: bool,
    },
    /// 任務的內文、結果與最近的事件
    Show { id: i64 },
    /// 取消任務 (queued 或 claimed)
    Cancel { id: i64 },
    /// 失敗或取消的任務送回佇列 (同一個任務；舊的結果留在事件，見 `uran task show`)
    Requeue {
        id: i64,
        /// 指定給這個 agent；省略時清掉原本的指定
        #[arg(long)]
        agent: Option<String>,
    },
    /// 列出 agent 的提問 (`ask_human`；--all 含已回答)
    Questions {
        #[arg(long)]
        all: bool,
    },
    /// 回答提問：任務重新排隊給提問的 agent
    Answer {
        /// 提問的編號 (不是任務的編號；`uran task questions` 列出的 `question N`)
        #[arg(value_name = "QUESTION_ID")]
        id: i64,
        text: String,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ApprovalCmd {
    /// 列出等待核准的操作 (--all 含已處理)
    List {
        #[arg(long)]
        all: bool,
    },
    /// 一筆的完整內容 (含要送出的留言或 MR 描述的全文)
    Show { id: i64 },
    /// 核准
    Approve { id: i64 },
    /// 拒絕
    Deny { id: i64 },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ChatCmd {
    /// 列出未結束的對話 (--all 含 closed)
    List {
        #[arg(long)]
        all: bool,
    },
    /// 對話的事件
    Show { id: String },
    /// 停止執行中的回合
    Stop { id: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ScheduleCmd {
    /// 列出定期排程與等待中的稍後喚醒
    List,
    /// 新增定期排程 (例：uran schedule add main 晨間整理 "0 9 * * 1-5" "整理昨天的 MR")
    Add {
        agent: String,
        title: String,
        /// 5 欄 cron (分 時 日 月 星期)，主機的當地時間
        cron: String,
        /// 要 agent 做的事
        text: String,
        /// 接續上一次的對話 (預設每次開新對話)
        #[arg(long)]
        same_chat: bool,
        /// 錯過時不補跑 (預設補跑一次)
        #[arg(long)]
        no_catch_up: bool,
    },
    /// 暫停
    Pause { id: i64 },
    /// 啟用 (暫停的，或 agent 提出的)
    Resume { id: i64 },
    /// 立即執行一次
    Run { id: i64 },
    /// 刪除 (稍後喚醒為取消)
    Remove { id: i64 },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ImproveCmd {
    /// 列出最近的狀況 (次數多的在前) 與核准的檢討
    List {
        #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u32).range(1..=30))]
        days: u32,
    },
    /// 匯出 JSON 到標準輸出：只有狀況的種類、次數與用量，不含名稱、路徑與對話
    Export {
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=30))]
        days: u32,
        /// 附上這則檢討的文字 (`uran improve list` 的編號，可重複)
        #[arg(long = "lesson")]
        lessons: Vec<i64>,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum FlowCmd {
    /// 列出流程，與還沒結束和最近的執行
    List,
    /// 流程的步驟與連線
    Show {
        /// 流程的 id 或名稱
        flow: String,
    },
    /// 執行一次 (例：uran flow run 標準開發 "登入逾時改成 30 分鐘")
    Run {
        /// 流程的 id 或名稱
        flow: String,
        /// 任務
        text: String,
    },
    /// 停止一次執行 (id 見 uran flow list)；在 WebUI 可以繼續
    Stop { run: i64 },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ConfirmCmd {
    /// 列出還沒回答的
    List {
        /// 含最近處理過的
        #[arg(long)]
        all: bool,
    },
    /// 同意先採用的作法 (不是核准)
    Agree {
        #[arg(required = true)]
        ids: Vec<i64>,
    },
    /// 改成別的作法：daemon 送進原對話的下一個回合 (例：uran confirmations change 31 "60 分鐘，管理者維持 30")
    Change {
        id: i64,
        text: String,
        /// 對話已封存或任務已取消時，取消封存並重新開啟任務
        #[arg(long)]
        reopen: bool,
        /// 不能送回原對話時，帶進這個 agent 的新對話
        #[arg(long)]
        agent: Option<String>,
    },
    /// 之後再說 (不計入筆數，仍可回答)
    Later {
        #[arg(required = true)]
        ids: Vec<i64>,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum DecoyCmd {
    /// 列出被鎖住的 Environment (時間、誘餌檔、事件)
    List,
    /// 確認後解除鎖住：下一個 session 或任務回合再啟動這個 Environment
    Ack { environment: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum RepoCmd {
    /// 列出登記的 repo (--agent 只看一個 agent)
    List {
        #[arg(long)]
        agent: Option<String>,
    },
    /// 刪除一筆登記 (不刪除檔案；之後這個路徑不能 push，直到再次 checkout、clone 或 link_repo)
    Remove { agent: String, path: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum EnvCmd {
    /// 列出 Environment 與它的 Agent、實際的網域與套件數
    List,
    /// 新增 (網域與套件預設繼承全域)
    Add { name: String },
    /// 刪除 (還有 Agent 使用時拒絕)
    Remove { name: String },
    /// 改名 (容器沒在執行時；default 不可改名)：Agent、轉送與 CLAUDE.md、settings.json 跟著改
    Rename { name: String, new: String },
    /// 設定一個欄位：domains_mode、packages_mode (inherit、append、ignore)、domains、npm、nuget、pypi
    /// (以空白或 `,` 分隔)、package_requests (approve、deny)、lifecycle (idle、always)、idle_minutes、
    /// forwards (永久轉送的容器 port)
    Set {
        name: String,
        key: String,
        value: String,
        /// 放寬 (多了網域或套件、改為 append／ignore 等) 時確認
        #[arg(long)]
        yes: bool,
    },
    /// Environment 的 Claude 設定 (容器內的 ~/.claude/CLAUDE.md、settings.json)：狀態、讓 Agent 修改、檢視修改
    Claude {
        name: String,
        #[command(subcommand)]
        cmd: EnvClaudeCmd,
    },
    /// 環境元件 (Node.js、Python、Rust、.NET 的版本)：從官方 image 取出，不必重建 agent image 或中斷 session
    Components {
        name: String,
        #[command(subcommand)]
        cmd: EnvComponentsCmd,
    },
    /// 給 agent 的 secret：指令以環境變數使用，下一個回合或 session 生效
    #[command(subcommand)]
    Secret(EnvSecretCmd),
    /// 給 agent 的機密檔案 (.env、憑證、私鑰等)：agent 在唯讀的 /secrets/<檔名> 讀，立即生效
    #[command(subcommand)]
    SecretFile(EnvSecretFileCmd),
    /// agent 可接的 MCP Server (只收 https)，下一個回合或 session 生效；各 Agent 以 `uran agent <名稱> --mcp` 開放
    #[command(subcommand)]
    Mcp(EnvMcpCmd),
    /// 把 Agent 移到 Environment (下一個 session 生效)；新的 Environment 能連到更多網域或套件時需 --yes
    Assign {
        agent: String,
        env: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum EnvComponentsCmd {
    /// 列出元件與實際的版本 (--check 查詢有沒有更新)
    List {
        #[arg(long)]
        check: bool,
    },
    /// 加入 node、python、rust、dotnet、playwright 的版本 (例如 node@26 playwright@1)；同一種的第一個是預設版本
    Add {
        #[arg(required = true)]
        components: Vec<String>,
        /// 排到最前面 (成為預設版本)
        #[arg(long)]
        first: bool,
        /// 加入 rust 時一併允許連線 index.crates.io、static.crates.io (Portia 不支援 Cargo)
        #[arg(long)]
        crates_io: bool,
        /// 放行建立未滿 3 天的官方 image
        #[arg(long)]
        allow_recent: bool,
        /// 確認安裝
        #[arg(long)]
        yes: bool,
    },
    /// 移除
    Remove {
        #[arg(required = true)]
        components: Vec<String>,
    },
    /// 更新到官方 image 目前的內容 (也重新安裝遺失的)
    Update {
        #[arg(long)]
        allow_recent: bool,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum EnvSecretCmd {
    /// 列出名稱與說明 (不顯示值)
    List { env: String },
    /// 新增或換值；值從 stdin 或提示輸入，不放在參數
    Set {
        env: String,
        /// 環境變數的名稱，例如 SENTRY_TOKEN
        name: String,
        /// 給 agent 看的說明 (用途、權限)；省略時不變
        #[arg(long)]
        about: Option<String>,
    },
    /// 移除 (已啟動的程式仍保有值)
    Unset { env: String, name: String },
    /// 暫停：下一個回合起不交給 agent，值留著 (已啟動的程式仍保有值)
    Pause {
        env: String,
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// 恢復：下一個回合起再交給 agent
    Resume {
        env: String,
        #[arg(required = true)]
        names: Vec<String>,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum EnvSecretFileCmd {
    /// 列出檔名、大小與說明 (不顯示內容)
    List { env: String },
    /// 新增或更換；省略來源檔時只改說明與遮蔽的選擇
    Set {
        env: String,
        /// 容器內的檔名，例如 app.env
        name: String,
        /// 主機上的來源檔，最大 64 KiB
        file: Option<std::path::PathBuf>,
        /// 給 agent 看的說明 (用途、要放到哪裡)；省略時不變
        #[arg(long)]
        about: Option<String>,
        /// 另外要遮蔽的 key，可重複
        #[arg(long, value_name = "KEY")]
        mask: Vec<String>,
        /// 不要遮蔽的 key，可重複
        #[arg(long, value_name = "KEY")]
        plain: Vec<String>,
    },
    /// 移除 (已讀進記憶體的程式仍保有內容)
    Unset { env: String, name: String },
    /// 暫停：agent 立即讀不到，內容留著 (已讀過的程式仍保有內容)
    Pause {
        env: String,
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// 恢復：agent 立即讀得到
    Resume {
        env: String,
        #[arg(required = true)]
        names: Vec<String>,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum EnvMcpCmd {
    /// 列出名稱、網址、登入方式與可以使用的 Agent
    List { env: String },
    /// 新增 (放寬，需 --yes)：Server 的網域對整個 Environment 開放
    Add {
        env: String,
        /// 小寫英數與 `-`，例如 sentry
        name: String,
        /// `https://` 的網址 (Streamable HTTP)
        url: String,
        /// 登入用的 secret 名稱 (`uran env secret set`)，以 `Authorization: Bearer` 送出；要用瀏覽器登入 (OAuth) 或不用登入時省略
        #[arg(long, value_name = "NAME")]
        secret: Option<String>,
        #[arg(long)]
        yes: bool,
    },
    /// 以瀏覽器登入 (OAuth)：印出網址，登入後貼回瀏覽器最後的網址
    Login { env: String, name: String },
    /// 移除：收回它的網域，所有 Agent 不能再使用
    Remove { env: String, name: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum EnvClaudeCmd {
    /// 各層的位置與「讓 Agent 修改」的狀態
    Show,
    /// 讓 Agent 修改 (放寬，需 --yes)：等這個 Environment 沒有 session 才生效
    Edit {
        #[arg(long, default_value_t = 30)]
        minutes: u64,
        #[arg(long)]
        yes: bool,
    },
    /// 結束「讓 Agent 修改」(等沒有 session 才收回，之後檢視)
    Stop,
    /// 檢視 Agent 的修改：沒有旗標時顯示內容、差異與有風險的變更，`--apply` 套用、`--discard` 捨棄
    Review {
        #[arg(long, conflicts_with = "discard")]
        apply: bool,
        #[arg(long)]
        discard: bool,
        /// 確認套用有風險的變更 (hook、權限、env 等)
        #[arg(long, requires = "apply")]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum NetworkCmd {
    /// 列出白名單
    List,
    /// 允許網域；開頭加 `.` 含所有子網域 (需 --yes)
    Allow {
        domain: String,
        /// 確認大範圍的放寬
        #[arg(long)]
        yes: bool,
    },
    /// 從白名單移除
    Remove { domain: String },
    /// 暫停網域 (留在白名單上，但不允許連線)；有一個不能暫停就都不改
    Pause {
        #[arg(required = true)]
        domains: Vec<String>,
    },
    /// 恢復暫停的網域；含所有子網域的、`host:port` 與 IP 需 --yes
    Resume {
        #[arg(required = true)]
        domains: Vec<String>,
        /// 確認大範圍的放寬
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ScanCmd {
    /// 列出規則與檢查的工具
    List,
    /// 新增或修改規則；修改時省略的選項不變。放寬需 --yes
    Set {
        /// 規則的名稱，Agent 會看到：不要寫要擋的內容
        name: String,
        /// 要找的字串 (至少 4 個字，不分大小寫，含 %40、hex、base64 等寫法) 或 regex
        #[arg(long)]
        pattern: Option<String>,
        /// `--pattern` 是 regex (`--regex false` 改回字串)
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        regex: Option<bool>,
        /// block (預設)、ask (核准後才執行)、notify (執行並通知)
        #[arg(long)]
        action: Option<String>,
        /// 只給這個 Agent (可重複；`all` 為全部)
        #[arg(long = "agent")]
        agents: Option<Vec<String>>,
        /// 不算命中的寫法，例如 noreply@example.com (可重複；`none` 清空)
        #[arg(long)]
        except: Option<Vec<String>>,
        /// 只檢查這類工具：commands、scripts、web、mcp、posts、files (可重複；`shared` 跟著共用的設定)
        #[arg(long = "tool")]
        tools: Option<Vec<String>>,
        /// 檢查工具的結果，不是送出的內容 (`--results false` 改回)
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        results: Option<bool>,
        /// 確認放寬
        #[arg(long)]
        yes: bool,
    },
    /// 解除一段對話「讀到疑似指示後，對外的動作要核准」；省略時列出這些對話
    Release { chat: Option<String> },
    /// 移除規則
    Remove {
        name: String,
        /// 確認放寬
        #[arg(long)]
        yes: bool,
    },
    /// 暫停規則，內容留著
    Pause {
        name: String,
        /// 確認放寬
        #[arg(long)]
        yes: bool,
    },
    /// 恢復規則
    Resume { name: String },
    /// 試一段文字會不會命中這條規則
    Try { name: String, text: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum PermissionCmd {
    /// 列出動作與規則的模式 (目前、預設、風險)
    List,
    /// 設定模式：`<名稱>` 是動作 (`package`、`forward`、`transfer`) 或規則 (例：`Bash(tmux kill-*)`)；放寬需 --yes
    Set {
        name: String,
        /// deny、ask、notify、silent (動作不能 deny)
        mode: String,
        /// 確認放寬
        #[arg(long)]
        yes: bool,
    },
    /// 回到預設
    Unset {
        name: String,
        /// 確認放寬 (預設比目前寬時)
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Ecosystem {
    Npm,
    Nuget,
    Pypi,
}

impl Ecosystem {
    pub fn name(self) -> &'static str {
        match self {
            Ecosystem::Npm => "npm",
            Ecosystem::Nuget => "nuget",
            Ecosystem::Pypi => "pypi",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum PackageCmd {
    /// 列出白名單
    List,
    /// 允許套件；支援 `*` (含 `*` 時需 --yes)
    Allow {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// 從白名單移除
    Remove {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        name: String,
    },
    /// 暫停套件 (留在白名單上，但不允許安裝)；有一個不能暫停就都不改
    Pause {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// 恢復暫停的套件 (含 `*` 時需 --yes)
    Resume {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        #[arg(required = true)]
        names: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
    /// 學習模式：暫時允許所有套件並記錄，結束後確認加入白名單
    Learn {
        #[command(subcommand)]
        cmd: LearnCmd,
    },
    /// 上游 registry (npm、NuGet)：私有 registry 與公有 registry 的順序
    Upstream {
        #[command(subcommand)]
        cmd: UpstreamCmd,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum UpstreamCmd {
    /// 列出各生態系的上游 (依查詢順序)
    List,
    /// 加入私有 registry，排在最前面 (需 --yes)；--auth 不是 none 時從 stdin 讀憑證
    Add {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        /// 名稱 (小寫英數字與 -)；憑證存成秘密 registry-<名稱>
        name: String,
        /// npm：registry 根網址；nuget：service index (…/index.json)
        url: String,
        /// basic：帳號:密碼；bearer：token；apikey：X-NuGet-ApiKey (只限 nuget)
        #[arg(long, value_enum, default_value_t = crate::registry::Auth::None)]
        auth: crate::registry::Auth,
        /// 私有 CA 的 PEM 檔；設定後這個上游只信任它
        #[arg(long)]
        ca: Option<std::path::PathBuf>,
        /// 允許 http:// (明文，憑證也以明文傳送)
        #[arg(long)]
        allow_http: bool,
        /// 套件被 redirect 到公有 registry 時：deny 拒絕；next 視為沒有，改查下一個上游
        #[arg(long, value_enum, default_value_t = crate::registry::PublicRedirect::Deny)]
        public_redirect: crate::registry::PublicRedirect,
        #[arg(long)]
        yes: bool,
    },
    /// 私有 registry 把套件 redirect 到公有 registry 時的處理 (GitLab 的 package forwarding)；改成 next 需 --yes
    PublicRedirect {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        name: String,
        /// deny：拒絕；next：視為沒有這個套件，改查下一個上游
        #[arg(value_enum)]
        value: crate::registry::PublicRedirect,
        #[arg(long)]
        yes: bool,
    },
    /// 移除 (`public` 為公有 registry)；移除私有 registry 後它的套件改由公有 registry 解析時需 --yes
    Remove {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        name: String,
        #[arg(long)]
        yes: bool,
    },
    /// 調整順序：依新的順序列出所有名稱；`public` 排到私有 registry 之前時需 --yes
    Order {
        #[arg(value_enum)]
        ecosystem: Ecosystem,
        #[arg(required = true)]
        names: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum LearnCmd {
    /// 開始 (到期由 Portia 自動恢復阻擋)
    Start {
        /// 分鐘 (1..=60)
        #[arg(long, default_value_t = 15)]
        minutes: u64,
        #[arg(long)]
        yes: bool,
    },
    /// 提早結束，接著審查
    Stop {
        /// 不詢問，直接加入
        #[arg(long)]
        yes: bool,
    },
    /// 列出學到的套件，確認後加入白名單
    Review {
        /// 不詢問，直接加入
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum HostCmd {
    /// 名稱、位址、連線狀態
    List,
    /// 加入一台遠端的 uran。先不帶 --fingerprint 執行一次，核對印出的指紋
    Add {
        name: String,
        /// user@host[:port]
        destination: String,
        /// 核對過的 host key 指紋 (SHA256:…)
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// 移除並刪除它的私鑰
    Remove {
        name: String,
        /// 先清除那一台的 Secret、機密檔案、金鑰與 Claude 登入，並移除容器 (不能復原)；連不上時不移除
        #[arg(long)]
        wipe: bool,
        /// 不詢問
        #[arg(long, requires = "wipe")]
        yes: bool,
    },
    /// 在遠端執行：接受連線，並印出要加進 ~/.ssh/authorized_keys 的一行
    Allow {
        /// `uran host add` 印出的公鑰
        #[arg(required_unless_present = "stop")]
        key: Option<String>,
        /// 那台電腦在這裡的名稱：這裡的 Agent 以 <名稱>:<Agent> 指揮它的 Agent。不帶時沿用原本的，沒有時為 manager
        #[arg(long, requires = "key")]
        name: Option<String>,
        /// 這台的設定、白名單、Agent 與 Environment 跟著那台電腦 (取代這台的；秘密與金鑰除外)；不帶時各自設定
        #[arg(long, requires = "key")]
        follow: bool,
        /// 不再接受連線，並切斷現有的
        #[arg(long, conflicts_with = "key")]
        stop: bool,
    },
    /// 讓那台主機的主對話指揮這台電腦的 Agent (預設不行)
    #[command(group(clap::ArgGroup::new("who").required(true).multiple(true)))]
    Direct {
        name: String,
        /// 可以指揮的 Agent (可重複)；取代之前的。<主機>:<Agent> 為另一台主機的，由這台電腦轉送
        #[arg(long, group = "who")]
        agent: Vec<String>,
        /// 這台電腦全部的 Agent
        #[arg(long, group = "who")]
        all: bool,
        /// 不再讓它指揮
        #[arg(long, group = "who", conflicts_with_all = ["agent", "all"])]
        stop: bool,
    },
    /// 讓那台主機的 Agent 連這台電腦的 Agent 分享的 server (預設不行)
    #[command(group(clap::ArgGroup::new("where").required(true).multiple(true)))]
    ShareServer {
        name: String,
        /// 可以連哪個 Environment 分享的 (可重複)；取代之前的。<主機>:<Environment> 為另一台主機的，由這台電腦轉送
        #[arg(long, group = "where")]
        env: Vec<String>,
        /// 不再讓它連，連著的也切斷
        #[arg(long, group = "where", conflicts_with = "env")]
        stop: bool,
    },
    /// 由這台電腦提供對外網路給那台主機 (它的設定要跟著這台)：不帶參數時顯示現況
    Egress {
        name: String,
        /// 開啟：它的 Agent、套件與 connector 都從這台連出去，只能連這台白名單有的
        #[arg(long, conflicts_with = "off")]
        on: bool,
        /// 改回由它自己連
        #[arg(long, conflicts_with_all = ["allow", "revoke"])]
        off: bool,
        /// 另外只給它的網域或 host:port (可重複)，例如它的 GitLab、SSH 的目的地
        #[arg(long, value_name = "DOMAIN")]
        allow: Vec<String>,
        /// 移除 --allow 加過的 (可重複)
        #[arg(long, value_name = "DOMAIN")]
        revoke: Vec<String>,
    },
    /// 其他主機的 Agent 改過的記憶：不帶參數時列出等你決定的
    Memory {
        name: Option<String>,
        /// 顯示這個 Agent 的完整差異
        agent: Option<String>,
        /// 收進這台，再送到其他主機
        #[arg(long, requires = "agent")]
        accept: bool,
        /// 兩台都改過的檔案用那一台的 (可重複)；沒列出的留這台的
        #[arg(long, value_name = "FILE", requires = "accept")]
        theirs: Vec<String>,
        /// 不收；那一台留著自己的，再改過才會再問
        #[arg(long, requires = "agent", conflicts_with = "accept")]
        refuse: bool,
        /// 不再詢問
        #[arg(long, requires = "agent")]
        yes: bool,
        /// 那一台的記憶怎麼進這台：ask 等你決定、auto 直接收下、off 不同步
        #[arg(long, value_enum, requires = "name", conflicts_with = "agent")]
        mode: Option<crate::hosts::MemoryMode>,
    },
    /// 由 sshd 執行 (authorized_keys 的 command=)
    #[command(hide = true)]
    Serve { key: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum SshCmd {
    /// 名稱、Environment、目的地、fingerprint
    List,
    /// 加入一把 key，並放行它的目的地 (不必另外 `uran network allow`)
    Add {
        name: String,
        /// 可登入的 user@host[:port] (可重複)
        #[arg(long, required = true)]
        to: Vec<String>,
        /// 沒有密語的 OpenSSH 私鑰檔 (複製到 ~/.uran/secrets，不改動原檔)
        #[arg(long)]
        key: std::path::PathBuf,
        /// 含目的地 host key 的 known_hosts 檔
        #[arg(long)]
        known_hosts: std::path::PathBuf,
        /// 哪個 Environment 的 agent 可以使用
        #[arg(long, default_value = "default")]
        env: String,
        #[arg(long)]
        yes: bool,
    },
    /// 修改名稱、目的地或換 key，沒寫的不變
    Set {
        name: String,
        /// 新的名稱
        #[arg(long = "name", value_name = "NEW_NAME")]
        rename: Option<String>,
        /// 可登入的 user@host[:port] (可重複)，取代原本全部的
        #[arg(long)]
        to: Vec<String>,
        /// 換成這把沒有密語的 OpenSSH 私鑰 (複製到 ~/.uran/secrets，不改動原檔)
        #[arg(long)]
        key: Option<std::path::PathBuf>,
        /// 含目的地 host key 的 known_hosts 檔；有新的 host:port 時必填
        #[arg(long)]
        known_hosts: Option<std::path::PathBuf>,
        /// 確認放寬 (改名稱以外的修改)
        #[arg(long)]
        yes: bool,
    },
    /// 移除 key、收回放行並切斷既有連線
    Remove { name: String },
    /// 暫停 key：不能登入、收回放行並切斷既有連線；私鑰與設定留著
    Pause {
        #[arg(required = true)]
        names: Vec<String>,
    },
    /// 恢復暫停的 key (放寬，需 --yes)
    Resume {
        #[arg(required = true)]
        names: Vec<String>,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum SecretCmd {
    /// 列出名稱與是否已設定 (不顯示值)
    List,
    /// 從 stdin 讀入並寫入
    Set { name: String },
    /// 刪除
    Unset { name: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum EncryptCmd {
    /// 有沒有加密、金鑰在哪裡，以及這台的硬碟有沒有加密
    Status,
    /// 開始加密，並印出復原碼
    On {
        /// 加密這台遠端的 uran，由這台電腦解鎖
        #[arg(long)]
        host: Option<String>,
        /// 已抄下復原碼，不詢問
        #[arg(long)]
        yes: bool,
    },
    /// 改回不加密
    Off {
        /// 遠端的 uran
        #[arg(long)]
        host: Option<String>,
    },
    /// 以復原碼解鎖 (從 stdin 讀)
    Unlock {
        /// 以這台電腦存的金鑰解鎖遠端的 uran (平常會自動解鎖)
        #[arg(long)]
        host: Option<String>,
    },
    /// 換金鑰與復原碼，全部重新加密
    Rotate {
        /// 已抄下復原碼，不詢問
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ConfigCmd {
    /// 顯示設定 (省略 key 時全部)
    Get { key: Option<String> },
    /// 修改設定
    Set {
        key: String,
        value: String,
        /// 確認放寬：GitLab connector 的範圍 (啟用、網址、專案、作者、公開留言)、改變 agent 可寫的 workspace
        #[arg(long)]
        yes: bool,
    },
    /// 恢復預設值
    Unset {
        key: String,
        /// 確認放寬 (同 set)
        #[arg(long)]
        yes: bool,
    },
    /// 套用等待確認的設定遷移 (會放寬權限的，例如合併 GitLab 範圍)；不加 --yes 時只顯示內容
    Migrate {
        /// 確認套用
        #[arg(long)]
        yes: bool,
    },
    /// 用 $VISUAL／$EDITOR 編輯所有 agent 共用的 Claude 設定 (~/.uran/claude/)；存檔後檢查格式，下次 uran start 套用
    Edit { target: EditTarget },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ClaudeCmd {
    /// 列出已加入的項目
    List,
    /// 加入主機上的檔案或資料夾、GitHub 或 GitLab 的網址 (分支或 tag 解析成當下的 commit)、
    /// github:<owner>/<repo>@<commit SHA>[/<path>]，或 <plugin>@<marketplace> (有 .claude-plugin/plugin.json 的
    /// 資料夾自動視為 plugin，有 SKILL.md 的視為 skill，放了多個 skill 的資料夾一次全部加入)；列出內容，確認才寫入
    /// (含 hook、MCP 或二進位檔時要輸入來源的 repo)
    Add {
        path: String,
        /// 種類 (單一檔案時必填)
        #[arg(long = "as", value_enum)]
        kind: Option<ClaudeKind>,
        /// 名稱 (預設為檔名或資料夾名)
        #[arg(long)]
        name: Option<String>,
        /// 不詢問
        #[arg(long)]
        yes: bool,
    },
    /// 移除項目 (`uran claude list` 顯示的 <種類>/<名稱>)
    Remove {
        item: String,
        #[arg(long)]
        yes: bool,
    },
    /// 以分支或 tag 加入的項目 (含 marketplace 的 plugin)：重新解析成最新的 commit 再加入一次
    Update {
        item: String,
        #[arg(long)]
        yes: bool,
    },
    /// Plugin marketplace (Claude Code 的 .claude-plugin/marketplace.json)：登錄、瀏覽，以 <plugin>@<marketplace> 安裝
    Marketplace {
        #[command(subcommand)]
        cmd: MarketplaceCmd,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum MarketplaceCmd {
    /// 列出登錄的 marketplace
    List,
    /// 登錄 GitHub 或 GitLab 上的 marketplace (repo 的網址；分支會在每次瀏覽時取最新)
    Add {
        url: String,
        /// 名稱 (預設為 marketplace.json 的 name)
        #[arg(long)]
        name: Option<String>,
    },
    /// 移除登錄 (已安裝的 plugin 不受影響)
    Remove { name: String },
    /// 列出 marketplace 的 plugin 與安裝狀態
    Browse { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ClaudeKind {
    Skill,
    Rule,
    Command,
    Agent,
    OutputStyle,
    Hook,
    Plugin,
}

/// `uran config edit` 的對象
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EditTarget {
    /// ~/.uran/claude/CLAUDE.md (容器內的 ~/.claude/CLAUDE.md)
    Claude,
    /// ~/.uran/claude/settings.json (容器內的 ~/.claude/settings.json)
    ClaudeSettings,
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum BackupCmd {
    /// 這台、其他主機與 PostgreSQL 的備份
    List,
    /// 還原 (先執行 uran stop)。會先另存目前的資料
    Restore {
        /// uran backup list 印出的時間
        time: String,
        /// 還原到這台主機，用存在這裡的備份 (那一台先執行 uran stop)
        #[arg(long)]
        host: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum DbCmd {
    /// 啟用 (下次 uran start 生效)
    Enable,
    /// 停用
    Disable,
    /// 還原 PostgreSQL 的備份 (uran backup list)。會先另存目前的資料
    Restore {
        time: String,
        /// 只還原這一個 database；省略時還原那份備份的全部
        #[arg(long, value_name = "NAME")]
        database: Option<String>,
    },
    /// 讓另一台主機的 PostgreSQL 跟著這台複製；不加參數時列出兩台的狀況
    Standby {
        /// uran host list 的名稱。它現在的資料會被換掉 (先備份)
        host: Option<String>,
        /// 不再複製，兩台各用各的
        #[arg(long, conflicts_with = "host")]
        stop: bool,
        /// 不詢問
        #[arg(long)]
        yes: bool,
    },
    /// 連不上主庫時，把這台的備庫升為主庫
    Promote {
        /// 不詢問
        #[arg(long)]
        yes: bool,
    },
    /// 斷線時兩台都寫過：留下哪一台的資料，另一台先備份再換掉
    Keep {
        /// 主機的名稱；manager 是這台電腦
        host: String,
        /// 不詢問
        #[arg(long)]
        yes: bool,
    },
    /// 兩台都連著時換一台當主庫
    Switch {
        /// 主機的名稱；manager 是這台電腦
        host: String,
        /// 不詢問
        #[arg(long)]
        yes: bool,
    },
    /// 把 db 轉送到主機的 127.0.0.1 (給 TablePlus、DBeaver、psql 等工具)；Ctrl-C 結束
    Forward {
        /// 主機上的 port (1024 以上)
        #[arg(default_value_t = DB_FORWARD_PORT, value_parser = clap::value_parser!(u16).range(1024..))]
        host_port: u16,
    },
    /// 印出從主機連線的網址 (含 agent 帳號的密碼，只印到終端機)
    Url {
        /// `uran db forward` 用的主機 port
        #[arg(default_value_t = DB_FORWARD_PORT, value_parser = clap::value_parser!(u16).range(1024..))]
        host_port: u16,
    },
}

/// `uran logs` 的來源：容器服務或 core daemon (主機上的檔案)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogSource {
    Daemon,
    /// 使用者開始的任務回合的開始與結束
    Tasks,
    Service(Service),
    /// default 以外的 Environment 的 agent 容器 (compose 的服務 `agent-env-<名稱>`)
    Environment(String),
}

impl LogSource {
    /// 固定的來源 ([`ValueEnum::value_variants`]) 或 `agent-env-<Environment 名稱>` (名稱需合法；
    /// 是否存在由執行時的設定確認)
    pub fn parse(s: &str) -> std::result::Result<Self, String> {
        if let Some(v) = Self::value_variants()
            .iter()
            .find(|v| v.to_possible_value().is_some_and(|p| p.get_name() == s))
        {
            return Ok(v.clone());
        }
        match s.strip_prefix("agent-env-") {
            Some(env) if crate::agents::valid_name(env) && env != crate::agents::DEFAULT_ENV => {
                Ok(Self::Environment(env.to_string()))
            }
            _ => Err(format!(
                "unknown log source {s:?}: daemon, tasks, a service (egress, portia, audit, telemetry, miranda, oberon, \
                 egress-oberon, oberon-github, egress-github, cressida, egress-cressida, titania, umbriel, agent, db) or agent-env-<environment>"
            )),
        }
    }
}

impl ValueEnum for LogSource {
    fn value_variants<'a>() -> &'a [Self] {
        &[
            LogSource::Daemon,
            LogSource::Tasks,
            LogSource::Service(Service::Egress),
            LogSource::Service(Service::Portia),
            LogSource::Service(Service::Db),
            LogSource::Service(Service::DbRelay),
            LogSource::Service(Service::Audit),
            LogSource::Service(Service::Telemetry),
            LogSource::Service(Service::Miranda),
            LogSource::Service(Service::Oberon),
            LogSource::Service(Service::EgressOberon),
            LogSource::Service(Service::OberonGithub),
            LogSource::Service(Service::EgressGithub),
            LogSource::Service(Service::Titania),
            LogSource::Service(Service::Umbriel),
            LogSource::Service(Service::Uplink),
            LogSource::Service(Service::Outlet),
            LogSource::Service(Service::EgressHosts),
            LogSource::Service(Service::Agent),
        ]
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        Some(clap::builder::PossibleValue::new(match self {
            LogSource::Daemon => "daemon",
            LogSource::Tasks => "tasks",
            LogSource::Service(s) => s.name(),
            LogSource::Environment(_) => return None,
        }))
    }
}

/// `uran db forward`、`uran db url` 預設的主機 port
pub const DB_FORWARD_PORT: u16 = 15432;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Service {
    Egress,
    Portia,
    Db,
    /// 資料庫的轉接 (這台是備庫時)
    DbRelay,
    /// Squid access log 接收端 (Prospero)
    Audit,
    /// Claude Code OTel 接收端 (Prospero)
    Telemetry,
    /// agent 與 core 之間的訊息轉送 (MCP)
    Miranda,
    /// GitLab connector (gitlab.enabled 時)
    Oberon,
    /// oberon 專用的 egress (只放行 GitLab host)
    EgressOberon,
    /// GitHub connector (github.enabled 時；與 oberon 同一個 image)
    OberonGithub,
    /// oberon-github 專用的 egress (只放行 github.com 與 api.github.com)
    EgressGithub,
    /// 套件檢查 (sca.enabled 時)
    Cressida,
    /// cressida 專用的 egress (固定的白名單)
    EgressCressida,
    /// agent 容器
    Agent,
    /// WebUI (web.enabled 時)
    Titania,
    /// HTTPS 轉送 (有 HTTPS 轉送時)
    Umbriel,
    /// 對外網路經 manager 的 worker：交出去的那一端
    Uplink,
    /// manager：worker 的對外網路進來的那一端
    Outlet,
    /// worker 專用的 egress
    EgressHosts,
}

impl Service {
    /// 一律啟動的服務 (db 依設定另加)。agent 只接 `agents`，`audit` 不在其上 (agent 無法偽造網站紀錄)。
    pub const BASE: [Service; 6] = [
        Service::Audit,
        Service::Telemetry,
        Service::Egress,
        Service::Portia,
        Service::Miranda,
        Service::Agent,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Service::Egress => "egress",
            Service::Portia => "portia",
            Service::Db => "db",
            Service::DbRelay => "db-relay",
            Service::Audit => "audit",
            Service::Telemetry => "telemetry",
            Service::Miranda => "miranda",
            Service::Oberon => "oberon",
            Service::EgressOberon => "egress-oberon",
            Service::OberonGithub => "oberon-github",
            Service::EgressGithub => "egress-github",
            Service::Cressida => "cressida",
            Service::EgressCressida => "egress-cressida",
            Service::Agent => "agent",
            Service::Titania => "titania",
            Service::Umbriel => "umbriel",
            Service::Uplink => "uplink",
            Service::Outlet => "outlet",
            Service::EgressHosts => "egress-hosts",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, clap::Error> {
        Cli::try_parse_from(std::iter::once("uran").chain(args.iter().copied())).map(|c| c.command)
    }

    #[test]
    fn env_components_commands() {
        assert_eq!(
            parse(&[
                "env",
                "components",
                "web",
                "add",
                "node@26",
                "rust@1.100",
                "--crates-io",
                "--yes"
            ])
            .unwrap(),
            Command::Env {
                cmd: EnvCmd::Components {
                    name: "web".into(),
                    cmd: EnvComponentsCmd::Add {
                        components: vec!["node@26".into(), "rust@1.100".into()],
                        first: false,
                        crates_io: true,
                        allow_recent: false,
                        yes: true
                    }
                }
            }
        );
        for bad in [
            &["env", "components", "web"][..],
            &["env", "components", "web", "add"],
            &["env", "components", "web", "remove"],
            &["env", "components", "web", "update", "node@26"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn web_cert_needs_both_files_or_remove() {
        assert_eq!(
            parse(&["web", "cert", "c.pem", "k.pem"]).unwrap(),
            Command::Web {
                cmd: WebCmd::Cert {
                    cert: Some("c.pem".into()),
                    key: Some("k.pem".into()),
                    remove: false
                }
            }
        );
        assert_eq!(
            parse(&["web", "cert", "--remove"]).unwrap(),
            Command::Web {
                cmd: WebCmd::Cert {
                    cert: None,
                    key: None,
                    remove: true
                }
            }
        );
        for bad in [
            &["web", "cert"][..],
            &["web", "cert", "c.pem"],
            &["web", "cert", "c.pem", "k.pem", "--remove"],
            &["web", "cert", "c.pem", "--remove"],
            &["web", "cert", "a", "b", "c"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn subcommands() {
        assert_eq!(parse(&["start"]).unwrap(), Command::Start { rebuild: false });
        assert_eq!(
            parse(&["start", "--rebuild"]).unwrap(),
            Command::Start { rebuild: true }
        );
        for bad in [
            &["start", "--rebuild=yes"][..],
            &["start", "--REBUILD"],
            &["start", "rebuild"],
            &["down", "--rebuild"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(parse(&["down"]).unwrap(), Command::Down);
        assert_eq!(parse(&["stop"]).unwrap(), Command::Stop);
        assert_eq!(
            parse(&["env", "set", "web", "domains", "github.com", "--yes"]).unwrap(),
            Command::Env {
                cmd: EnvCmd::Set {
                    name: "web".into(),
                    key: "domains".into(),
                    value: "github.com".into(),
                    yes: true
                }
            }
        );
        assert_eq!(
            parse(&["task", "add", "--mr", "g/p!3", "--agent", "amend"]).unwrap(),
            Command::Task {
                cmd: TaskCmd::Add {
                    title: None,
                    body_file: None,
                    mr: Some("g/p!3".into()),
                    issue: None,
                    agent: Some("amend".into())
                }
            }
        );
        assert_eq!(
            parse(&["logs", "tasks"]).unwrap(),
            Command::Logs {
                follow: false,
                service: Some(LogSource::Tasks)
            }
        );
        assert!(parse(&["env", "claude", "web", "review", "--apply", "--yes"]).is_ok());
        assert!(parse(&["env", "claude", "web", "review", "--yes"]).is_err());
        assert_eq!(
            parse(&["forward", "3000"]).unwrap(),
            Command::Forward {
                container_port: 3000,
                host_port: None,
                env: "default".into(),
                https: None,
            }
        );
        assert_eq!(
            parse(&["forward", "80", "8080"]).unwrap(),
            Command::Forward {
                container_port: 80,
                host_port: Some(8080),
                env: "default".into(),
                https: None,
            }
        );
        for bad in [
            &["forward"][..],
            &["forward", "0"],
            &["forward", "65536"],
            &["forward", "-1"],
            &["forward", "3000", "80"],
            &["forward", "3000", "1023"],
            &["forward", "3000", "8080", "x"],
            &["forward", "0x50"],
            &["forward", "127.0.0.1:3000"],
            &["forward", "3000", "0.0.0.0:3000"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse(&["stop", "--yes"]).is_err());
        assert_eq!(parse(&["status"]).unwrap(), Command::Status);
        assert_eq!(
            parse(&["package", "learn", "start"]).unwrap(),
            Command::Package {
                cmd: PackageCmd::Learn {
                    cmd: LearnCmd::Start {
                        minutes: 15,
                        yes: false
                    }
                }
            }
        );
        assert_eq!(
            parse(&["package", "learn", "stop", "--yes"]).unwrap(),
            Command::Package {
                cmd: PackageCmd::Learn {
                    cmd: LearnCmd::Stop { yes: true }
                }
            }
        );
        assert!(parse(&["package", "learn", "start", "--minutes", "-1"]).is_err());
        assert_eq!(
            parse(&["audit", "--since", "week", "--json"]).unwrap(),
            Command::Audit {
                args: ["--since", "week", "--json"].map(String::from).to_vec()
            }
        );
        assert_eq!(
            parse(&["logs", "-f", "agent"]).unwrap(),
            Command::Logs {
                follow: true,
                service: Some(LogSource::Service(Service::Agent))
            }
        );
        assert_eq!(
            parse(&["logs", "daemon"]).unwrap(),
            Command::Logs {
                follow: false,
                service: Some(LogSource::Daemon)
            }
        );
        // 每個服務都能指定 (名稱與 compose 的 service 相同)
        for v in LogSource::value_variants() {
            let name = v.to_possible_value().unwrap().get_name().to_string();
            assert_eq!(
                parse(&["logs", &name]).unwrap(),
                Command::Logs {
                    follow: false,
                    service: Some(v.clone())
                }
            );
        }
        assert!(parse(&["logs", "nope"]).is_err());
        // default 以外的 Environment 的 agent 容器；名稱不合法的拒絕
        assert_eq!(
            parse(&["logs", "-f", "agent-env-web"]).unwrap(),
            Command::Logs {
                follow: true,
                service: Some(LogSource::Environment("web".into()))
            }
        );
        for bad in [
            "agent-env-",
            "agent-env-Web",
            "agent-env-../x",
            "agent-env-default",
            "agent-env-a b",
        ] {
            assert!(parse(&["logs", bad]).is_err(), "{bad}");
        }
        // --utc 可以放在任何子指令前後；audit 的參數 (含 --tz) 原樣交給報表
        for args in [
            &["--utc", "task", "list"][..],
            &["task", "list", "--utc"],
            &["approval", "list", "--utc"],
        ] {
            let c = Cli::try_parse_from(std::iter::once("uran").chain(args.iter().copied())).unwrap();
            assert!(c.utc, "{args:?}");
        }
        let c = Cli::try_parse_from(["uran", "task", "list"]).unwrap();
        assert!(!c.utc);
        assert_eq!(
            parse(&["network", "allow", ".example.com", "--yes"]).unwrap(),
            Command::Network {
                cmd: NetworkCmd::Allow {
                    domain: ".example.com".into(),
                    yes: true
                }
            }
        );
        assert_eq!(
            parse(&["package", "allow", "npm", "@types/*"]).unwrap(),
            Command::Package {
                cmd: PackageCmd::Allow {
                    ecosystem: Ecosystem::Npm,
                    name: "@types/*".into(),
                    yes: false
                }
            }
        );
        assert_eq!(
            parse(&["secret", "set", "claude-oauth-token"]).unwrap(),
            Command::Secret {
                cmd: SecretCmd::Set {
                    name: "claude-oauth-token".into()
                }
            }
        );
        assert_eq!(
            parse(&["config", "set", "agent.memory", "4g"]).unwrap(),
            Command::Config {
                cmd: ConfigCmd::Set {
                    key: "agent.memory".into(),
                    value: "4g".into(),
                    yes: false
                }
            }
        );
        assert_eq!(
            parse(&["config", "unset", "workspace"]).unwrap(),
            Command::Config {
                cmd: ConfigCmd::Unset {
                    key: "workspace".into(),
                    yes: false
                }
            }
        );
        assert_eq!(parse(&["db", "enable"]).unwrap(), Command::Db { cmd: DbCmd::Enable });
        assert!(parse(&["db", "standby", "vm", "--stop"]).is_err());
        assert!(parse(&["db", "keep"]).is_err() && parse(&["db", "switch"]).is_err());
        assert_eq!(
            parse(&["db", "standby", "vm", "--yes"]).unwrap(),
            Command::Db {
                cmd: DbCmd::Standby {
                    host: Some("vm".into()),
                    stop: false,
                    yes: true
                }
            }
        );
        assert_eq!(
            parse(&["db", "forward"]).unwrap(),
            Command::Db {
                cmd: DbCmd::Forward { host_port: 15432 }
            }
        );
        assert_eq!(
            parse(&["db", "url", "25432"]).unwrap(),
            Command::Db {
                cmd: DbCmd::Url { host_port: 25432 }
            }
        );
        for bad in [
            &["db", "forward", "1023"][..],
            &["db", "forward", "0"],
            &["db", "forward", "65536"],
            &["db", "forward", "0.0.0.0:15432"],
            &["db", "forward", "15432", "x"],
            &["db", "url", "-1"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            parse(&["task", "add", "review MR", "--body-file", "b.md"]).unwrap(),
            Command::Task {
                cmd: TaskCmd::Add {
                    title: Some("review MR".into()),
                    body_file: Some("b.md".into()),
                    mr: None,
                    issue: None,
                    agent: None
                }
            }
        );
        assert_eq!(
            parse(&["approval", "approve", "4"]).unwrap(),
            Command::Approval {
                cmd: ApprovalCmd::Approve { id: 4 }
            }
        );
        assert!(parse(&["approval", "approve"]).is_err());
        assert_eq!(
            parse(&["task", "list", "--all"]).unwrap(),
            Command::Task {
                cmd: TaskCmd::List { all: true }
            }
        );
        assert_eq!(
            parse(&["task", "cancel", "3"]).unwrap(),
            Command::Task {
                cmd: TaskCmd::Cancel { id: 3 }
            }
        );
        assert!(parse(&["task", "cancel", "x"]).is_err());
        assert_eq!(
            parse(&["task", "requeue", "3"]).unwrap(),
            Command::Task {
                cmd: TaskCmd::Requeue { id: 3, agent: None }
            }
        );
        assert_eq!(
            parse(&["task", "requeue", "3", "--agent", "dev"]).unwrap(),
            Command::Task {
                cmd: TaskCmd::Requeue {
                    id: 3,
                    agent: Some("dev".into())
                }
            }
        );
        assert_eq!(
            parse(&["chat", "list", "--all"]).unwrap(),
            Command::Chat {
                cmd: ChatCmd::List { all: true }
            }
        );
        assert_eq!(
            parse(&["chat", "stop", "0f8fad5b-d9cb-469f-a165-70867728950e"]).unwrap(),
            Command::Chat {
                cmd: ChatCmd::Stop {
                    id: "0f8fad5b-d9cb-469f-a165-70867728950e".into()
                }
            }
        );
        assert!(
            parse(&["chat", "start", "main"]).is_err(),
            "only the WebUI starts chats"
        );
        assert!(parse(&["chat", "send", "x", "hi"]).is_err());
        assert_eq!(
            parse(&["repo", "list", "--agent", "main"]).unwrap(),
            Command::Repo {
                cmd: RepoCmd::List {
                    agent: Some("main".into())
                }
            }
        );
        assert_eq!(
            parse(&["repo", "remove", "main", "gitlab/g/p/-/repo"]).unwrap(),
            Command::Repo {
                cmd: RepoCmd::Remove {
                    agent: "main".into(),
                    path: "gitlab/g/p/-/repo".into()
                }
            }
        );
        assert!(parse(&["repo", "remove", "main"]).is_err());
        assert!(
            parse(&["repo", "add", "main", "x"]).is_err(),
            "registration is by the agent only"
        );
        assert!(parse(&["handover", "accept", "1"]).is_err(), "read-only");
        assert_eq!(parse(&["daemon"]).unwrap(), Command::Daemon);
    }

    #[test]
    fn agent_files_are_moved_alone() {
        for (at, ok) in [
            ("vm", true),
            ("mac", true),
            ("VM", false),
            ("linux", false),
            ("", false),
        ] {
            assert_eq!(parse(&["agent", "dev", "--files", at]).is_ok(), ok, "{at}");
        }
        assert!(parse(&["agent", "dev", "--files", "vm", "--yes"]).is_ok());
        // 要指定 Agent，也不和其他設定或 session 一起
        for bad in [
            &["agent", "--files", "vm"][..],
            &["agent", "dev", "--files", "vm", "--model", "opus"],
            &["agent", "dev", "--files", "vm", "--remote"],
            &["agent", "dev", "--files", "vm", "--remove"],
            &["agent", "dev", "--files", "vm", "--", "-p", "x"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn agent_name_and_passthrough_args() {
        assert_eq!(
            parse(&["agent"]).unwrap(),
            Command::Agent {
                name: None,
                shell: false,
                remote: false,
                edit_claude: false,
                no_ask: false,
                remove: false,
                rename: None,
                model: None,
                permission_mode: None,
                coordinate: None,
                mcp: None,
                modes: None,
                thread_depth: None,
                effort: None,
                parallel: None,
                subagent_model: None,
                compact: None,
                pending_approvals: None,
                pending_per_action: None,
                files: None,
                yes: false,
                args: vec![]
            }
        );
        assert_eq!(
            parse(&["agent", "reviewer", "--", "-p", "fix the bug", "--model", "x"]).unwrap(),
            Command::Agent {
                name: Some("reviewer".into()),
                shell: false,
                remote: false,
                edit_claude: false,
                no_ask: false,
                remove: false,
                rename: None,
                model: None,
                permission_mode: None,
                coordinate: None,
                mcp: None,
                modes: None,
                thread_depth: None,
                effort: None,
                parallel: None,
                subagent_model: None,
                compact: None,
                pending_approvals: None,
                pending_per_action: None,
                files: None,
                yes: false,
                args: ["-p", "fix the bug", "--model", "x"].map(OsString::from).to_vec()
            }
        );
        assert_eq!(
            parse(&["agent", "--shell", "--", "npm", "test"]).unwrap(),
            Command::Agent {
                name: None,
                shell: true,
                remote: false,
                edit_claude: false,
                no_ask: false,
                remove: false,
                rename: None,
                model: None,
                permission_mode: None,
                coordinate: None,
                mcp: None,
                modes: None,
                thread_depth: None,
                effort: None,
                parallel: None,
                subagent_model: None,
                compact: None,
                pending_approvals: None,
                pending_per_action: None,
                files: None,
                yes: false,
                args: ["npm", "test"].map(OsString::from).to_vec()
            }
        );
        // --remote：參數交給 remote-control；不能與 shell、設定的選項一起
        assert!(matches!(
            parse(&["agent", "lead", "--remote", "--", "--capacity", "8"]).unwrap(),
            Command::Agent { name: Some(n), remote: true, shell: false, args, .. } if n == "lead" && args.len() == 2
        ));
        assert!(matches!(
            parse(&["agent", "--remote"]).unwrap(),
            Command::Agent {
                name: None,
                remote: true,
                ..
            }
        ));
        for other in [
            &["--shell"][..],
            &["--edit-claude"],
            &["--remove"],
            &["--rename", "x"],
            &["--model", "opus"],
            &["--permission-mode", "plan"],
            &["--parallel", "2"],
            &["--yes"],
        ] {
            let all = [&["agent", "lead", "--remote"][..], other].concat();
            assert!(parse(&all).is_err(), "{all:?}");
        }
        // --model 要有名稱，不能與 session 的選項一起
        assert!(matches!(
            parse(&["agent", "lead", "--model", "opus"]).unwrap(),
            Command::Agent { model: Some(m), .. } if m == "opus"
        ));
        assert!(parse(&["agent", "--model", "opus"]).is_err());
        assert!(parse(&["agent", "lead", "--permission-mode", "plan"]).is_ok());
        assert!(parse(&["agent", "--permission-mode", "plan"]).is_err());
        assert!(parse(&["agent", "lead", "--permission-mode", "plan", "--shell"]).is_err());
        assert!(parse(&["agent", "lead", "--permission-mode", "plan", "--", "-p", "x"]).is_err());
        assert!(parse(&["agent", "lead", "--model", "opus", "--shell"]).is_err());
        assert!(parse(&["agent", "lead", "--model", "opus", "--", "-p", "x"]).is_err());
        assert!(matches!(
            parse(&["agent", "lead", "--coordinate", "dev,reviewer"]).unwrap(),
            Command::Agent { coordinate: Some(c), .. } if c == "dev,reviewer"
        ));
        assert!(parse(&["agent", "--coordinate", "dev"]).is_err(), "needs a name");
        assert!(matches!(
            parse(&["agent", "lead", "--modes", "chat,coordinate", "--thread-depth", "2", "--effort", "high"]).unwrap(),
            Command::Agent { modes: Some(m), thread_depth: Some(2), effort: Some(e), .. } if m == "chat,coordinate" && e == "high"
        ));
        assert!(parse(&["agent", "--modes", "tasks"]).is_err(), "needs a name");
        assert!(matches!(
            parse(&["agent", "lead", "--parallel", "3", "--subagent-model", "sonnet", "--compact", "off"]).unwrap(),
            Command::Agent { parallel: Some(3), subagent_model: Some(m), compact: Some(c), .. } if m == "sonnet" && c == "off"
        ));
        assert!(parse(&["agent", "lead", "--compact", "50"]).is_err());
        assert!(parse(&["agent", "--parallel", "2"]).is_err(), "needs a name");
        assert!(matches!(
            parse(&[
                "agent",
                "lead",
                "--pending-approvals",
                "50",
                "--pending-per-action",
                "10",
                "--yes"
            ])
            .unwrap(),
            Command::Agent {
                pending_approvals: Some(50),
                pending_per_action: Some(10),
                yes: true,
                ..
            }
        ));
        for bad in ["256", "-1", "x"] {
            assert!(parse(&["agent", "lead", "--pending-approvals", bad]).is_err(), "{bad}");
        }
        assert!(matches!(
            parse(&["forward", "3000", "--env", "web"]).unwrap(),
            Command::Forward { env, .. } if env == "web"
        ));
        assert!(parse(&["agent", "lead", "--thread-depth", "x"]).is_err());
        assert!(parse(&["agent", "lead", "--thread-depth", "-1"]).is_err());
        assert!(parse(&["agent", "lead", "--effort", "high", "--shell"]).is_err());
        assert!(parse(&["agent", "lead", "--coordinate", "dev", "--remove"]).is_err());
        // `--` 之前的未知選項不會被當成 claude 參數
        assert!(parse(&["agent", "-p", "x"]).is_err());
        // --remove 要有名稱，不能與 --shell、參數一起
        assert!(matches!(
            parse(&["agent", "reviewer", "--remove"]).unwrap(),
            Command::Agent { remove: true, .. }
        ));
        assert!(parse(&["agent", "--remove"]).is_err());
        assert!(parse(&["agent", "reviewer", "--remove", "--shell"]).is_err());
        assert!(parse(&["agent", "reviewer", "--remove", "--", "x"]).is_err());
        // --rename 要有名稱與新名稱，不能與 --remove、--shell 一起
        assert!(matches!(
            parse(&["agent", "reviewer", "--rename", "dev"]).unwrap(),
            Command::Agent { rename: Some(n), .. } if n == "dev"
        ));
        assert!(parse(&["agent", "--rename", "dev"]).is_err());
        assert!(parse(&["agent", "reviewer", "--rename"]).is_err());
        assert!(parse(&["agent", "reviewer", "--rename", "dev", "--remove"]).is_err());
        assert!(parse(&["agent", "reviewer", "--rename", "dev", "--shell"]).is_err());
        assert!(matches!(
            parse(&["env", "rename", "web", "api"]).unwrap(),
            Command::Env { cmd: EnvCmd::Rename { name, new } } if name == "web" && new == "api"
        ));
    }

    #[test]
    fn update_checks_by_default() {
        assert_eq!(parse(&["update"]).unwrap(), Command::Update { what: None });
        assert_eq!(
            parse(&["update", "claude"]).unwrap(),
            Command::Update {
                what: Some(UpdateTarget::Claude)
            }
        );
    }

    #[test]
    fn invalid_commands_are_rejected() {
        for args in [
            &["logs", "egress-job"][..],
            &["logs", "EGRESS"],
            &["claude"],
            &["shell"],
            &["stop", "agent"],
            &["update", "uran"],
            &["update", "claude", "2.1.353"],
            &["update", "--rebuild"],
            &["build"],
            &["up"],
            &["project", "list"],
            &["worker", "run"],
            &["agent", "a", "b"],
            &["network"],
            &["network", "deny", "x"],
            &["package", "allow", "cargo", "x"],
            &["secret", "set"],
            &["secret", "set", "claude-oauth-token", "value-on-argv"],
            &["db", "on"],
            &["nope"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
