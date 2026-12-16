# Uran System 架構

給 AI agent 安全執行的環境。核心是 `core/` 的 `uran`：主機 CLI 與 core daemon，負責管理容器、管控 Task List。周邊服務放在 `moons/`，以天王星的衛星命名。

## 全貌

以 [C4 model](https://c4model.com/) 的兩層說明：System Context 看 Uran System 與外部的關係，Container 看系統內每個可執行單元與所用技術。各通道的細節見後面的[對外連線](#對外連線)、[控制通道](#控制通道)、[資料](#資料)。

### System Context

使用者只在主機上操作。對外連線都經 Uran System 把關並留下稽核。

```mermaid
flowchart LR
  U["👤 使用者<br/>[Person]<br/>以 CLI、瀏覽器派工與核准"]
  URAN["Uran System<br/>[Software System]<br/>在容器內安全執行 Claude Code agent"]
  ANT["Anthropic API<br/>[External]<br/>api.anthropic.com、platform.claude.com"]
  WEB["白名單網站<br/>[External]<br/>使用者以 uran network allow 加入"]
  REG["套件 registry<br/>[External]<br/>npm、NuGet、PyPI、私有 registry"]
  GL["GitLab<br/>[External，選用]<br/>MR、Issue、bot To-Do"]
  GH["github.com<br/>[External，選用]<br/>Claude plugin、skill"]

  U -- "uran CLI、HTTPS loopback" --> URAN
  URAN -- "HTTPS：模型呼叫" --> ANT
  URAN -- "HTTPS：經網域白名單" --> WEB
  URAN -- "HTTPS：經套件白名單" --> REG
  URAN -- "HTTPS：bot token" --> GL
  URAN -- "HTTPS：一次性下載" --> GH
```

### Container

方括號內是技術。Rust 衛星的 image 都是 multi-stage、非 root，base image 以 digest 鎖定。

```mermaid
flowchart TB
  U["👤 使用者"]
  subgraph HOST["主機 (macOS)"]
    CLI["uran CLI<br/>[Rust、clap]<br/>建置、啟動、設定"]
    CORE["core daemon<br/>[Rust、uran daemon]<br/>Task List、驗證、核准"]
    DB[("~/.uran<br/>[SQLite tasks.db、TOML、檔案]<br/>設定、秘密、Task List")]
    WS[("workspace<br/>[檔案]")]
  end
  subgraph CT["容器 (Podman 或 Docker compose)"]
    subgraph CTRL["經 core 控制"]
      MIR["miranda<br/>[Rust、axum]<br/>MCP over HTTP、hook"]
      TI["titania<br/>[Rust、axum、hyper、rustls＋React 19、Vite]<br/>WebUI，選用，無網路"]
      OB["oberon<br/>[Rust、tokio、reqwest、git]<br/>GitLab connector，選用"]
    end
    AG["agent<br/>[Ubuntu 24.04、Claude Code (Node.js)、<br/>ast-grep、LSP、Playwright]"]
    PG[("db<br/>[PostgreSQL 17]<br/>選用")]
    subgraph GATE["把關"]
      EG["egress 群<br/>[Squid、Alpine]<br/>egress、egress-oberon、egress-github"]
      PO["portia<br/>[Rust、axum、reqwest、rustls]<br/>套件 proxy"]
    end
    PR["prospero<br/>[OpenTelemetry Collector＋Rust]<br/>telemetry、audit、audit-report"]
  end
  EXT["外部系統"]

  U --> CLI
  U -- "HTTPS" --> CORE
  CLI --> CORE
  CORE --- DB
  CORE -- "exec -i" --> CTRL
  WS -. "掛載" .-> AG
  AG -- "MCP" --> MIR
  AG --- PG
  AG -- "proxy、registry" --> GATE
  OB -- "proxy" --> EG
  AG -- "OTLP" --> PR
  GATE -- "access log、稽核" --> PR
  GATE --> EXT
```

### 對外連線

agent 容器只在 internal network，對外一律經 egress 或 portia。GitLab 與 GitHub 各有自己的 egress，白名單只有那個 host。每個 egress 的 access log 都送到稽核。

```mermaid
flowchart LR
  subgraph IN["internal network"]
    AG["agent 容器"]
    OB["oberon<br/>選用"]
    OBG["oberon-github<br/>一次性"]
  end
  subgraph GATE["把關"]
    EG["egress<br/>Environment 的網域白名單"]
    PO["portia<br/>Environment 的套件白名單"]
    EGO["egress-oberon<br/>只有 GitLab host"]
    EGG["egress-github<br/>只有 github.com"]
  end
  subgraph EXT["外部"]
    WEB["api.anthropic.com<br/>白名單網站"]
    REG["npm、NuGet、PyPI"]
    GL["GitLab"]
    GH["github.com"]
  end
  AUD["audit (Prospero)"]

  AG --> EG --> WEB
  AG --> PO --> REG
  OB --> EGO --> GL
  OBG --> EGG --> GH
  EG -- "access log" --> AUD
  EGO -- "access log" --> AUD
  EGG -- "access log" --> AUD
```

各 network 的成員見[網路](#網路)。

### 控制通道

core 不開網路 port 給容器。它以 `exec -i` 連進衛星，衛星收到的請求都由 core 再驗證。

```mermaid
flowchart LR
  BR["瀏覽器"]
  CORE["core daemon"]
  subgraph C["容器"]
    MIR["miranda<br/>agent 的 MCP、hook"]
    OB["oberon<br/>GitLab"]
    TI["titania<br/>WebUI，無網路"]
    OBG["oberon-github<br/>一次性"]
  end
  AG["agent 容器"]

  AG -- "HTTP" --> MIR
  CORE -- "exec -i" --> MIR
  CORE -- "exec -i" --> OB
  BR -- "HTTPS：loopback" --> CORE
  CORE -- "exec -i：轉送連線" --> TI
  CORE -- "compose run" --> OBG
```

### 資料

主機上的資料只以掛載交給容器。agent 只能寫 workspace 與自己的 home，設定唯讀，秘密不掛給它。

```mermaid
flowchart LR
  subgraph HOST["主機"]
    DATA[("~/.uran<br/>設定、秘密、agent home")]
    WS[("workspace<br/>每個 agent 一個資料夾")]
    MRR[("~/.uran/mirrors<br/>GitLab 的 bare mirror")]
  end
  AG["agent 容器"]
  OB["oberon"]
  subgraph AUDIT["稽核"]
    VOL[("稽核 volume")]
    REP["audit-report<br/>無網路、唯讀"]
  end

  DATA -. "home 可寫；Claude 設定唯讀" .-> AG
  WS -. "/workspace 可寫" .-> AG
  MRR -. "/mirrors 唯讀" .-> AG
  OB -. "寫入 repo" .-> WS
  OB -. "fetch" .-> MRR
  VOL -. "唯讀" .-> REP
```

可寫與唯讀的完整清單見 [security.md](security.md#信任邊界) 的「資料目錄」。

## 元件

| 元件 | 目錄 | 角色 |
|---|---|---|
| uran CLI | [`core/`](../core) | 建置、啟動與停止整個系統 |
| | | 只在主機執行，不放進任何 image |
| core daemon | [`core/`](../core)：`uran daemon` | 管控 Task List、驗證 agent 的請求、稽核 |
| | | 執行對話與任務回合的 headless agent，停止閒置的 Environment 容器 |
| miranda | [`moons/miranda`](../moons/miranda) | 以 MCP over HTTP 提供 Task List 給 agent |
| | | 接收 hook 的用量回報，轉給 core |
| titania | [`moons/titania`](../moons/titania) | 選用的 WebUI，資料與操作都經 core，見 [WebUI](web/README.md) |
| oberon | [`moons/oberon`](../moons/oberon) | 選用的 GitLab connector，唯一持有 bot token 的元件 |
| | | 輪詢 bot 的 To-Do 寫入 Task List，clone MR／Issue 並發留言 |
| oberon-github | [`moons/oberon`](../moons/oberon)：`oberon github-fetch` | `uran claude add github:…` 時的一次性容器，不持有 token |
| agent image、compose、設定 | [`runtime/`](../runtime) | 內嵌在 binary，寫到 `~/.uran/build` |
| egress | [`moons/ariel`](../moons/ariel) | 網域白名單 (Squid)，access log 送稽核 |
| portia | [`moons/portia`](../moons/portia) | npm、NuGet、PyPI 套件白名單與稽核 |
| telemetry、audit、audit-report | [`moons/prospero`](../moons/prospero) | 稽核接收、保存 90 天、報表 |

## 名詞

| 名詞 | 意思 |
|---|---|
| Agent | 有名稱的 Claude Code 工作者，有自己的資料夾 `/workspace/<名稱>`、Tool 權限 |
| Environment | 一個 agent 容器與它的網域、套件白名單 |
| | 多個 Agent 可以共用，預設是 `default` |
| Session | `uran agent`、對話或任務回合的一次執行 |
| Task List | 交給 agent 的任務，存在主機的 core |
| 任務回合 | 使用者開始的任務：core daemon 以 Agent 的名義以 `claude -p` 處理一個任務 |
| 核准 | agent 的高風險操作停下，等使用者放行 |
| workspace | 主機上掛給 agent 的工作區，預設 `~/uran-workspace` |
| 衛星 | `moons/` 下的周邊服務 |

## 安裝與資料

- **安裝**：只有 binary，安全基準以 binary 為準
    - compose、預設設定、agent Containerfile、衛星原始碼都內嵌，執行時寫到 `~/.uran/build`
- **衛星**：原始碼以白名單內嵌，在本機容器內編譯
    - `FROM`、`--from=` 要以 digest 鎖定
- **啟動**：`uran start` 建置缺少或過期的 image，再啟動所有容器，`uran agent` 時也自動做
    - 任一步驟失敗就中止
- **compose**：在 `~/.uran/build` 執行，所有變數由 CLI 設定
    - 不讀 `.env` 或 override 檔
- **資料目錄**：`~/.uran` 權限 0700，內容見 [configuration.md](configuration.md#資料目錄)
    - 設定、秘密、狀態等信任資料，與 agent 可寫的 `agent/home` 分開
- `mirrors/`：權限 0700，不可是 symlink
    - 只有 oberon 寫入，agent 唯讀，主機從不在其中執行 git
- **`agent/home` 內建目錄**：每一層都不可是 symlink，實際位置要在 `agent/home` 內
    - 遇到競態時拒絕
- **workspace 檢查**：設定時與每次 `uran start`、`uran agent` 前都檢查，設定方式見 [configuration.md](configuration.md#workspace)
    - 要是絕對路徑，每一層都不是 symlink
    - 擁有者是目前使用者
    - 與 `~/.uran` 互不包含
    - 不可是系統目錄、`$HOME` 本身或其上層
    - 不可是 `$HOME` 底下的隱藏目錄或 `~/Library`
    - 上層不存在時拒絕，只建最後一層
- **Claude 設定**：managed 層 `/etc/claude-code/` 由 uran 決定
    - 使用者層級與 plugin 來自 `~/.uran/claude/`，唯讀掛給 agent，見[層級](claude-settings.md)
- `~/.claude`：獨立的掛載點，來源是 `~/.uran/agent/claude`，agent 換不掉來源
    - 建立容器後以 root 讀 mountinfo 驗證掛載
    - 不符時移除容器，fail closed
- **實例**：一個容器引擎只服務一個資料目錄，以 `io.uran.home` 標籤區分

## agent 容器

```
Agent (名稱、資料夾 /workspace/<名稱>、Tool 權限)
  └─ 屬於一個 Environment ── 一個容器：default 為 uran-agent，其他為 uran-agent-<名稱>
       └─ Session：uran agent、對話或任務回合的一次執行
```

- **容器**：每個 Environment 一個，各有固定 IP，見[網路](#網路)
    - `default` 的容器 `uran-agent` 由 `uran start` 啟動
    - 其他 Environment 沿用 `default` 的設定，只換容器名稱、固定 IP 與 Claude 設定
    - 設定見 [configuration.md](configuration.md#agent-與-environment)
- **生命週期**：`uran agent`、對話、任務回合使用前啟動
    - `lifecycle = idle`：沒有 session 超過 `idle_minutes` 後由 daemon 停止
    - 有永久轉送或 WebUI 暫時轉送的 Environment 不算閒置
    - `lifecycle = always`：由 `uran start` 啟動
- **session**：`uran agent <名稱>` 在 Agent 所屬 Environment 的容器開 claude
    - WebUI [對話](web/chats.md)的每一回合也是一個 session，由 core daemon 啟動
    - 主對話開的 [Thread](web/threads.md) 也是對話，在 Thread Agent 的 Environment 執行；Agent 之間只經 core 交換文字
    - 工作目錄是 `/workspace/<名稱>`
    - 帶入 Agent 的 Tool 權限、LSP 與使用者加入的 plugin，對話與任務回合也一樣
    - plugin 名稱只接受英數與 `._-`
- **規則**：`runtime/workspace/CLAUDE.md` 唯讀掛為 managed memory，managed-settings 也唯讀
    - managed-settings 的 env 限制輸出：Bash 15000 字元 (`BASH_MAX_OUTPUT_LENGTH`)、MCP tool 12000 token (`MAX_MCP_OUTPUT_TOKENS`)，超過的由 Claude Code 截斷或存成檔案
    - 各層的規則見[層級](claude-settings.md)
    - 主機上改了 managed 設定，執行中的容器立即看得到
    - 「讓 Agent 修改」生效中的 Environment，改用允許編輯 `~/.claude/CLAUDE.md` 的版本
- **重建**：image、內嵌設定、managed-settings、token、路徑、其他 compose 變數改變時重建
    - 使用者層級的 Claude 設定改變時也重建
    - 掛載配置不符，或容器內的 managed 設定與主機不同時也重建
    - 每個 Environment 的容器各自判斷
    - 仍有該 Environment 的 session 時只警告
    - 但掛載配置或 managed 設定不符時，拒絕開新 session，並寫主機稽核 `agent_container_mismatch`
- **Claude Code、Playwright 版本**：不鎖定，建置時經 npm registry 安裝 `latest`，見 [CLI](cli/README.md#uran-start---rebuild-與-claude-code-版本)
    - 版本字串只接受完整的 `latest` 或 x.y.z
- **建置時的安裝腳本**：`npm install --ignore-scripts`：套件的 lifecycle script 不在建置時以 root 執行
    - Claude Code 的原生 binary 由 uran 的建置腳本複製到定位
    - 只複製對應平台、版本相符、不是 symlink 的 binary
    - Chromium 由 `playwright install` 從 `cdn.playwright.dev` 下載，備援 `playwright.download.prss.microsoft.com`
    - 只在建置時連線
- **額外 Ubuntu 套件**：`agent.apt_packages` 在建置時從 Ubuntu 官方套件庫安裝
    - 不經 egress，來源與簽章驗證不變
    - 規則與風險見 [configuration.md](configuration.md#agentapt_packages)
- **程式分析工具**：LSP 依 `agent.lsp` 安裝，ast-grep 與 `uran-sinks` 一律安裝，見 [code-analysis.md](code-analysis.md)
    - 建置時從 `registry.npmjs.org` 下載 TypeScript、pyright、ast-grep
    - 有 `csharp` 時另從 `api.nuget.org` 下載 roslyn-language-server
    - 版本與 SHA-256 固定，不符就建置失敗，不受 npm 冷卻期影響
- **Claude Code 對外流量**：使用統計、錯誤回報、自動更新預設關閉
    - `agent.telemetry` 只開啟使用統計，egress 白名單不變，見 [configuration.md](configuration.md#agent-容器)
- **套件 proxy 的 HTTPS**：agent 經 `https://portia:8443` 安裝套件，因為 NuGet 要求 HTTPS
    - 憑證由 uran 產生，CA 有名稱限制，只能簽 `portia`
    - CA 私鑰只在 `~/.uran/tls`
    - Portia 只拿到自己的憑證與私鑰
    - agent 只拿到 CA 的公開憑證 `/etc/uran/ca`
    - 沒有 `PIP_TRUSTED_HOST` 等不驗證憑證的例外
- **npm 冷卻期**：Claude Code、Playwright、其 npm 相依與 Chromium 只裝發佈夠久的版本
    - 天數是 `agent.npm_min_age_days`，預設 3 天
    - 用來避開剛發佈、尚未被發現的惡意版本
    - 安全修補也延後同樣天數
    - 縮短要加 `--yes`
    - Portia 不做冷卻期：agent 執行期安裝的套件只受名稱白名單限制

## Task List

任務、核准、用量回報、稽核的 hook、誘餌檔、訂閱配額、Repo 的狀態與 Supervisor 的設計見 [tasks.md](tasks.md)。

## GitLab connector (oberon)

見 [gitlab/architecture.md](gitlab/architecture.md)。

## GitHub connector (oberon-github)

`uran claude add` 的來源是 GitHub 時才執行：網址、`github:<owner>/<repo>@<commit SHA>` 或 `:<分支或 tag>`、marketplace 的 plugin。指令見 [CLI](cli/claude.md#uran-claude)。oberon 內部見 [oberon 架構](../moons/oberon/docs/architecture.md#github-fetch)。

```
core ─ compose run --rm oberon-github github-fetch <spec> ─▶ oberon-github ─▶ egress-github ─▶ github.com
                                                                   │ 只寫一般檔案
                                                                   ▼
core ◀─ 讀取、列出內容、使用者確認 ── ~/.uran/github/<隨機>/ (讀完即刪除)
```

- **容器**：與 oberon 同一個 image，一次性執行，結束即移除
    - egress-github 用完由 core 移除
    - 不放任何 token，不掛 workspace、mirror、Claude 設定
    - 只把 0700 的空輸出目錄 `~/.uran/github/<隨機>/` 掛為 `/out`
    - 根檔案系統唯讀、`/tmp` 為 tmpfs、cap_drop ALL、非 root
- **網路**：只在 internal 的 `github-net`，對外只經 egress-github
    - egress-github 的白名單固定只有 `github.com`
    - 與 agent、oberon 的 egress 分開，access log 送稽核
- **參數**：spec 不經 shell，core 與 oberon 各檢查一次
    - `@<commit SHA>`：只接受完整的 40 位小寫 SHA
    - `:<分支或 tag>`：先解析成 commit SHA，之後同 `@`，core 確認與記錄解析出的 SHA
    - 同名時分支優先於 tag
- **取得**：只取指定 commit，先檢查全部項目再寫出
    - 有 symlink、submodule、非 UTF-8 或不安全的路徑、大小寫衝突時整個拒絕
    - 超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、16 層時也整個拒絕
- **寫入 Claude 設定**：之後同本機路徑：core 檢查、列出內容，使用者確認才寫入 `~/.uran/claude/`
    - 含 hook 或 MCP server 時要完整輸入來源的 `owner/repo`
- **稽核**：主機稽核 `claude_github_fetch`：`source`、`ok`
    - egress-github 的連線記在 Squid access log

## Claude 設定的 GitLab 來源

`uran claude add gitlab:<專案>@<commit SHA>[/<路徑>]`、`:<分支或 tag>`、GitLab 的網址與 WebUI 的新增，都由既有的 oberon 連線取得，不另開容器。

```
uran CLI、WebUI ─▶ core daemon ─▶ oberon ─▶ egress-oberon ─▶ GitLab
core ◀─ 檢查、列出內容、使用者確認 ── 暫存目錄 (讀完即刪除)
```

- **條件**：`gitlab.enabled`、`gitlab.allow.clone`
    - oberon 與 core 各檢查一次範圍，扣除排除的專案與群組
- **分支與 tag**：先解析成 commit SHA，規則同 GitHub
- **取得**：oberon 以 bot token 依 commit SHA 讀取
    - 只接受一般檔案，拒絕 symlink、submodule
    - 上限單檔 256 KiB、1024 個檔案
    - core 再檢查路徑與大小
- **寫入 Claude 設定**：同 `github:`：core 檢查、列出內容，確認才寫入
    - 含 hook 或 MCP server 時要完整輸入 oberon 回報的專案路徑，不是數字 ID
- **WebUI**：來源只接受網址、`github:`、`gitlab:` 與 marketplace 的 plugin，不能讀主機上的路徑
    - 預覽的內容最多保留 4 筆、10 分鐘、只用一次
    - 確認時寫入的就是預覽過的內容
- **稽核**：`claude_gitlab_fetch`：`source`、`ok`
    - WebUI 另記 `claude_add_preview`、`claude_update_preview`、`claude_added`、`claude_removed`

## Claude 設定的網址、分支與 marketplace

使用者貼的網址與 marketplace 的內容都只轉成上面兩種來源，不新增連線的端點。

- **網址**：core 轉成 `github:`、`gitlab:`
    - 只接受 `https`，不可帶帳密
    - host 要與 `github.com`、`www.github.com` 或 `gitlab.url` 的 host 完全相同
    - 每段只能有英數與 `._-`，不解碼 `%`，拒絕 `.`、`..`
    - 查詢字串與 `#` 之後忽略
- **固定**：分支與 tag 在預覽前解析成 commit SHA
    - 使用者確認、寫入與記錄的都是同一個 SHA 的內容
- **追蹤**：`claude-sources.toml` 另記追蹤的分支或 `<plugin>@<marketplace>`
    - `update` 重新解析，走同樣的預覽與確認
    - 解析出的項目不同時拒絕
- **Marketplace**：最多登錄 32 個
    - `.claude-plugin/marketplace.json` 上限 1 MiB、500 個 plugin
    - plugin 的 `source` 是相對路徑時，留在同一個 repo 與 commit
    - 其他來源經同樣的網址檢查，不是 GitHub 或範圍內 GitLab 的拒絕
    - `npm` 等其他種類不支援
    - 名稱、說明與版本是外部文字：遮蔽秘密、限制長度，輸出到終端機時換掉控制字元
- **稽核**：`claude_marketplace_add`、`claude_marketplace_remove`，取得內容同 `claude_github_fetch`、`claude_gitlab_fetch`

## 網路

- **`agents`：`10.231.0.0/24`**
    - 成員：agent 容器：每個 Environment 一個，固定 IP `10.231.0.(10 + slot)`
        - `default` 是 `10.231.0.10`
        - 編輯容器、egress、portia、telemetry、miranda
        - db，啟用時才有
        - 固定 IP 以外從 `10.231.0.128/25` 動態分配
    - 對外：無，internal
- `outbound`
    - 成員：egress、portia、egress-oberon、egress-github
    - 對外：有
        - portia 另連到使用者以 `uran package upstream add` 設定的私有 registry，可在區域網路
- `audit`
    - 成員：egress、egress-oberon、egress-github、audit
    - 對外：無，internal
- `oberon-net`
    - 成員：oberon、egress-oberon
    - 對外：無，internal
- `github-net`
    - 成員：oberon-github、egress-github，只在 `uran claude add github:…` 時
    - 對外：無，internal
- **無：`network_mode: none`**
    - 成員：titania
    - 對外：無
        - 瀏覽器的連線由 core 經 `exec` 轉送

### 白名單的套用

網域 (`uran network`、`uran env`、WebUI) 與套件改變時，core 寫入 `~/.uran/build/config` 後立即套用到執行中的服務：

- **egress**：重新載入，不重建：已建立的連線不中斷
    - 白名單檔在唯讀掛載的目錄 `config/egress/` (全域 `_global.txt`、每個 Environment 一個 `<名稱>.txt`)，以 rename 原子寫入
    1. 確認容器內 `access.conf` 的 SHA-256 與主機相同 (單檔掛載看不到新檔：不同就直接重建，不等待)，再確認每個白名單檔的 SHA-256 都與主機相同，最多等 6 秒
    2. 送 SIGHUP 給 Squid (`kill -HUP 1`，以 image 的非 root 使用者執行)
    3. Squid 的 log 出現新的 `Reconfiguring Squid Cache` 與 `Accepting HTTP Socket connections`，再確認一次檔案
    - 任一步失敗或逾時就改為重建 egress；重建也失敗時回報錯誤，不回報成功
    - `access.conf` 在 Environment 增減時改變，因此 Environment 增減一律重建
    - 重新載入前已建立的 CONNECT tunnel 到關閉前不受新白名單影響
- **portia**：沒有重新載入，重建
    - WebUI 一次移除多個套件是一個操作，只重建一次

## 安全

信任邊界、憑證的交付與已知風險見 [security.md](security.md)。
