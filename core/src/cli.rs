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

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// 啟動整個系統 (image 缺少或過期時先建置)：egress、portia、稽核、agent 容器，db 依設定
    Start {
        /// agent image 不用快取重建 (取得最新的 Claude Code) 並重建 agent 容器；有 session 時拒絕
        #[arg(long)]
        rebuild: bool,
    },
    /// 停止 core daemon 與所有容器；容器保留，下次 `uran start` 沿用 (設定改變時重建)
    Stop,
    /// 停止並移除所有容器與網路 (image、volume、workspace 與設定保留；下次 `uran start` 重建)
    Down,
    /// 在 agent 容器內開一個 session (claude)；每個名稱有自己的資料夾 `<workspace>/<name>/` (預設 `~/uran-workspace`)
    Agent {
        /// agent 名稱 (小寫英數與 `-`，英文字母開頭)；省略時為 `main`
        name: Option<String>,
        /// 開 bash 而不是 claude
        #[arg(long)]
        shell: bool,
        /// 在專用的編輯容器內修改使用者層級的 Claude 設定 (~/.uran/claude)：結束後檢查、顯示差異，確認才套用
        #[arg(long, conflicts_with_all = ["name", "shell", "args"])]
        edit_claude: bool,
        /// 編輯容器內 agent 改檔或執行指令前不先詢問 (結束後仍需確認差異)
        #[arg(long, requires = "edit_claude")]
        no_ask: bool,
        /// 刪除這個 Agent (設定與 Tool 權限；workspace 的資料夾保留)。有 session、Auto 開啟或持有任務時拒絕
        #[arg(long, requires = "name", conflicts_with_all = ["shell", "args", "edit_claude"])]
        remove: bool,
        /// 改名：搬移 workspace 的資料夾與 Tool 權限；有 session、Auto 開啟、持有任務或待核准時拒絕
        #[arg(long, value_name = "NEW", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove"])]
        rename: Option<String>,
        /// 設定 Agent 的模型 (claude 的 `--model`，例：opus、sonnet)；`default` 清除。下一個 session 生效
        #[arg(long, value_name = "MODEL", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        model: Option<String>,
        /// 設定 Agent 的 permission mode (default、acceptEdits、plan、auto、dontAsk；不含 bypassPermissions)；
        /// `inherit` 清除 (沿用 settings.json 的 defaultMode)。session 與 Auto 都適用，下一個 session 生效
        #[arg(long, value_name = "MODE", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        permission_mode: Option<String>,
        /// 設定 Agent 監督的 Agent (以逗號分隔；空字串清除)：只能觀察與給建議，最多兩層
        #[arg(long, value_name = "AGENTS", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        supervise: Option<String>,
        /// 設定這個 Agent 的對話能開 Thread 指揮的 Agent (以逗號分隔；空字串清除)，見 docs/web/threads.md
        #[arg(long, value_name = "AGENTS", requires = "name", conflicts_with_all = ["shell", "args", "edit_claude", "remove", "rename"])]
        coordinate: Option<String>,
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
    /// 需要你核准的 agent 操作 (改 CI 設定的 push、approve、相關 MR)
    Approval {
        #[command(subcommand)]
        cmd: ApprovalCmd,
    },
    /// agent 自己的 todo (唯讀)
    Todo {
        #[command(subcommand)]
        cmd: TodoCmd,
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
    /// 其他設定
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// 逐筆確認 WebUI 提出的 workspace、gitlab.url 變更 (只在終端機；輸入 yes 才套用)
    Confirm,
    /// 一段時間內由 core daemon 自動啟動 agent 處理 GitLab 任務
    Auto {
        #[command(subcommand)]
        cmd: AutoCmd,
    },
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
        /// 指定給 Agent (只有它能 claim，Auto 只交給它)；--mr、--issue 省略時由 Auto 的規則挑選
        #[arg(long)]
        agent: Option<String>,
    },
    /// 列出未結束的任務 (--all 含已結束)
    List {
        #[arg(long)]
        all: bool,
    },
    /// 取消任務 (queued 或 claimed)
    Cancel { id: i64 },
    /// 失敗或取消的任務送回佇列 (同一個任務；舊的結果留在事件)
    Requeue { id: i64 },
    /// 列出 agent 的提問 (`ask_human`；--all 含已回答)
    Questions {
        #[arg(long)]
        all: bool,
    },
    /// 回答提問：任務重新排隊給提問的 agent
    Answer { id: i64, text: String },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ApprovalCmd {
    /// 列出等待核准的操作 (--all 含已處理)
    List {
        #[arg(long)]
        all: bool,
    },
    /// 核准
    Approve { id: i64 },
    /// 拒絕
    Deny { id: i64 },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum TodoCmd {
    /// 列出未完成的 todo (--all 含 done；--agent 只看一個 agent)
    List {
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        all: bool,
    },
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
pub enum DecoyCmd {
    /// 列出被鎖住的 Environment (時間、誘餌檔、事件)
    List,
    /// 確認後解除鎖住：下一個 session 或 Auto 再啟動這個 Environment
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
    /// (以空白或 `,` 分隔)、package_requests (approve、deny)、lifecycle (idle、always)、idle_minutes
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
    /// 把 Agent 移到 Environment (下一個 session 生效)；新的 Environment 能連到更多網域或套件時需 --yes
    Assign {
        agent: String,
        env: String,
        #[arg(long)]
        yes: bool,
    },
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
    /// 檢視 Agent 的修改：沒有旗標時顯示，`--apply` 套用、`--discard` 捨棄
    Review {
        #[arg(long, conflicts_with = "discard")]
        apply: bool,
        #[arg(long)]
        discard: bool,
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
pub enum SecretCmd {
    /// 列出名稱與是否已設定 (不顯示值)
    List,
    /// 從 stdin 讀入並寫入
    Set { name: String },
    /// 刪除
    Unset { name: String },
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
pub enum AutoCmd {
    /// 開啟一個 Agent 的 Auto (無人看管：claim 並處理符合它的規則的 queued 任務)
    Start {
        agent: String,
        /// 分鐘 (1..=1440；預設 auto.duration_minutes)
        #[arg(long)]
        minutes: Option<u64>,
        #[arg(long)]
        yes: bool,
    },
    /// 關閉 (執行中的 session 一併停止)
    Stop {
        agent: Option<String>,
        /// 全部的 Agent
        #[arg(long)]
        all: bool,
    },
    /// 開啟中的 Agent 與執行中的任務
    Status,
    /// Agent 的 Auto 規則與上限
    Rule {
        #[command(subcommand)]
        cmd: AutoRuleCmd,
    },
    /// 分派順序 (同一個任務符合多個 Agent 時交給前面的；沒列出的依名稱排在後面)
    Order { agents: Vec<String> },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum AutoRuleCmd {
    /// 列出 (指定 Agent 時只列它的)
    List { agent: Option<String> },
    /// 新增規則：任務類型 (mr、issue、task，可重複)、專案 (id 或 group/project) 與群組 (都沒有時為 GitLab 範圍內的全部)
    Add {
        agent: String,
        #[arg(long, required = true)]
        kind: Vec<String>,
        #[arg(long)]
        project: Vec<String>,
        #[arg(long)]
        group: Vec<String>,
    },
    /// 刪除第 n 條 (從 1 開始)
    Remove { agent: String, index: usize },
    /// 並行數 (1..=4，互動 session 也佔一個) 與每個任務的分鐘數 (1..=120)
    Limits {
        agent: String,
        #[arg(long)]
        concurrency: Option<u32>,
        #[arg(long)]
        task_minutes: Option<u32>,
    },
}

#[derive(Debug, PartialEq, Eq, Subcommand)]
pub enum ClaudeCmd {
    /// 列出已加入的項目
    List,
    /// 加入主機上的檔案或資料夾、GitHub 或 GitLab 的網址 (分支或 tag 解析成當下的 commit)、
    /// github:<owner>/<repo>@<commit SHA>[/<path>]，或 <plugin>@<marketplace> (有 .claude-plugin/plugin.json 的
    /// 資料夾自動視為 plugin，有 SKILL.md 的視為 skill)；列出內容，確認才寫入 (含 hook 或 MCP 時要輸入來源的 repo)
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
pub enum DbCmd {
    /// 啟用 (下次 uran start 生效)
    Enable,
    /// 停用
    Disable,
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
    /// `uran auto` 的 agent 輸出
    Auto,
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
                "unknown log source {s:?}: daemon, auto, a service (egress, portia, audit, telemetry, miranda, oberon, \
                 egress-oberon, titania, agent, db) or agent-env-<environment>"
            )),
        }
    }
}

impl ValueEnum for LogSource {
    fn value_variants<'a>() -> &'a [Self] {
        &[
            LogSource::Daemon,
            LogSource::Auto,
            LogSource::Service(Service::Egress),
            LogSource::Service(Service::Portia),
            LogSource::Service(Service::Db),
            LogSource::Service(Service::Audit),
            LogSource::Service(Service::Telemetry),
            LogSource::Service(Service::Miranda),
            LogSource::Service(Service::Oberon),
            LogSource::Service(Service::EgressOberon),
            LogSource::Service(Service::Titania),
            LogSource::Service(Service::Agent),
        ]
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        Some(clap::builder::PossibleValue::new(match self {
            LogSource::Daemon => "daemon",
            LogSource::Auto => "auto",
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
    /// agent 容器
    Agent,
    /// WebUI (web.enabled 時)
    Titania,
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
            Service::Audit => "audit",
            Service::Telemetry => "telemetry",
            Service::Miranda => "miranda",
            Service::Oberon => "oberon",
            Service::EgressOberon => "egress-oberon",
            Service::Agent => "agent",
            Service::Titania => "titania",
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
            parse(&["auto", "start", "reviewer", "--minutes", "45", "--yes"]).unwrap(),
            Command::Auto {
                cmd: AutoCmd::Start {
                    agent: "reviewer".into(),
                    minutes: Some(45),
                    yes: true
                }
            }
        );
        assert!(parse(&["auto", "start"]).is_err(), "the agent is required");
        assert_eq!(
            parse(&["auto", "stop", "reviewer"]).unwrap(),
            Command::Auto {
                cmd: AutoCmd::Stop {
                    agent: Some("reviewer".into()),
                    all: false
                }
            }
        );
        assert_eq!(
            parse(&["auto", "stop", "--all"]).unwrap(),
            Command::Auto {
                cmd: AutoCmd::Stop { agent: None, all: true }
            }
        );
        assert!(parse(&["auto", "stop", "--yes"]).is_err());
        assert!(parse(&["auto", "start", "x", "--minutes", "-5"]).is_err());
        assert_eq!(
            parse(&["auto", "rule", "add", "reviewer", "--kind", "mr", "--group", "team"]).unwrap(),
            Command::Auto {
                cmd: AutoCmd::Rule {
                    cmd: AutoRuleCmd::Add {
                        agent: "reviewer".into(),
                        kind: vec!["mr".into()],
                        project: vec![],
                        group: vec!["team".into()]
                    }
                }
            }
        );
        assert!(
            parse(&["auto", "rule", "add", "reviewer"]).is_err(),
            "a kind is required"
        );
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
            parse(&["logs", "auto"]).unwrap(),
            Command::Logs {
                follow: false,
                service: Some(LogSource::Auto)
            }
        );
        assert_eq!(
            parse(&["forward", "3000"]).unwrap(),
            Command::Forward {
                container_port: 3000,
                host_port: None
            }
        );
        assert_eq!(
            parse(&["forward", "80", "8080"]).unwrap(),
            Command::Forward {
                container_port: 80,
                host_port: Some(8080)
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
            parse(&["secret", "set", "github"]).unwrap(),
            Command::Secret {
                cmd: SecretCmd::Set { name: "github".into() }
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
                cmd: TaskCmd::Requeue { id: 3 }
            }
        );
        assert_eq!(
            parse(&["todo", "list", "--agent", "main", "--all"]).unwrap(),
            Command::Todo {
                cmd: TodoCmd::List {
                    agent: Some("main".into()),
                    all: true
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
        assert!(parse(&["todo", "add", "x"]).is_err(), "read-only");
        assert!(parse(&["handover", "accept", "1"]).is_err(), "read-only");
        assert_eq!(parse(&["daemon"]).unwrap(), Command::Daemon);
    }

    #[test]
    fn agent_name_and_passthrough_args() {
        assert_eq!(
            parse(&["agent"]).unwrap(),
            Command::Agent {
                name: None,
                shell: false,
                edit_claude: false,
                no_ask: false,
                remove: false,
                rename: None,
                model: None,
                permission_mode: None,
                supervise: None,
                coordinate: None,
                args: vec![]
            }
        );
        assert_eq!(
            parse(&["agent", "reviewer", "--", "-p", "fix the bug", "--model", "x"]).unwrap(),
            Command::Agent {
                name: Some("reviewer".into()),
                shell: false,
                edit_claude: false,
                no_ask: false,
                remove: false,
                rename: None,
                model: None,
                permission_mode: None,
                supervise: None,
                coordinate: None,
                args: ["-p", "fix the bug", "--model", "x"].map(OsString::from).to_vec()
            }
        );
        assert_eq!(
            parse(&["agent", "--shell", "--", "npm", "test"]).unwrap(),
            Command::Agent {
                name: None,
                shell: true,
                edit_claude: false,
                no_ask: false,
                remove: false,
                rename: None,
                model: None,
                permission_mode: None,
                supervise: None,
                coordinate: None,
                args: ["npm", "test"].map(OsString::from).to_vec()
            }
        );
        // --model、--supervise 要有名稱，不能與 session 的選項一起
        assert!(matches!(
            parse(&["agent", "lead", "--model", "opus", "--supervise", "a,b"]).unwrap(),
            Command::Agent { model: Some(m), supervise: Some(s), .. } if m == "opus" && s == "a,b"
        ));
        assert!(parse(&["agent", "--model", "opus"]).is_err());
        assert!(parse(&["agent", "lead", "--permission-mode", "plan"]).is_ok());
        assert!(parse(&["agent", "--permission-mode", "plan"]).is_err());
        assert!(parse(&["agent", "lead", "--permission-mode", "plan", "--shell"]).is_err());
        assert!(parse(&["agent", "lead", "--permission-mode", "plan", "--", "-p", "x"]).is_err());
        assert!(parse(&["agent", "lead", "--model", "opus", "--shell"]).is_err());
        assert!(parse(&["agent", "lead", "--model", "opus", "--", "-p", "x"]).is_err());
        assert!(parse(&["agent", "lead", "--supervise", "a", "--remove"]).is_err());
        assert!(matches!(
            parse(&["agent", "lead", "--coordinate", "dev,reviewer"]).unwrap(),
            Command::Agent { coordinate: Some(c), .. } if c == "dev,reviewer"
        ));
        assert!(parse(&["agent", "--coordinate", "dev"]).is_err(), "needs a name");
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
    fn invalid_commands_are_rejected() {
        for args in [
            &["logs", "egress-job"][..],
            &["logs", "EGRESS"],
            &["claude"],
            &["shell"],
            &["stop", "agent"],
            &["update"],
            &["build"],
            &["up"],
            &["project", "list"],
            &["worker", "run"],
            &["agent", "a", "b"],
            &["network"],
            &["network", "deny", "x"],
            &["package", "allow", "cargo", "x"],
            &["secret", "set"],
            &["secret", "set", "github", "value-on-argv"],
            &["db", "on"],
            &["nope"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
