# Uran System 架構

給 AI agent 安全執行的環境。核心是 `core/` 的 `uran`：主機 CLI 與 core daemon，負責管理容器、管控 Task List。周邊服務放在 `moons/`，以天王星的衛星命名。

## 全貌

先看三層：使用者只在主機上操作。agent 關在沒有對外網路的容器裡。對外連線都經衛星把關並留下稽核，只有 core daemon 每天[查 uran 新版](#agent-容器)的連線例外。

```mermaid
flowchart LR
  subgraph HOST["主機"]
    U["使用者<br/>uran CLI、瀏覽器"]
    CORE["core daemon<br/>Task List、驗證、核准"]
  end
  subgraph SANDBOX["容器"]
    AG["agent 容器<br/>Claude Code"]
    SAT["衛星<br/>egress、portia、miranda、稽核"]
  end
  EXT["外部<br/>Anthropic API、白名單網站、套件 registry"]

  U --> CORE
  U -- "uran agent" --> AG
  AG -- "MCP、網路、套件" --> SAT
  SAT -- "MCP 請求" --> CORE
  SAT -- "白名單內" --> EXT
```

### 對外連線

agent 容器只在 internal network，對外一律經 egress 或 portia。GitLab 與 GitHub 各有自己的 egress，白名單只有那個服務。每個 egress 的 access log 都送到稽核。

```mermaid
flowchart LR
  subgraph IN["internal network"]
    AG["agent 容器"]
    OB["oberon<br/>選用"]
    OBG["oberon-github<br/>選用"]
    GF["github-fetch<br/>一次性"]
    CR["cressida<br/>套件檢查"]
  end
  subgraph GATE["把關"]
    EG["egress<br/>Environment 的網域與 host:port 白名單"]
    PO["portia<br/>Environment 的套件白名單"]
    EGO["egress-oberon<br/>只有 GitLab host"]
    EGG["egress-github<br/>github.com、api.github.com"]
    EGF["egress-github-fetch<br/>只有 github.com"]
    EGC["egress-cressida<br/>套件 registry、deps.dev、OSV"]
  end
  subgraph EXT["外部"]
    WEB["api.anthropic.com<br/>白名單網站"]
    REG["npm、NuGet、PyPI<br/>deps.dev、OSV"]
    GL["GitLab"]
    GH["GitHub"]
  end
  AUD["audit (Prospero)"]

  AG --> EG --> WEB
  AG --> PO --> REG
  OB --> EGO --> GL
  OBG --> EGG --> GH
  GF --> EGF --> GH
  CR --> EGC --> REG
  EG -- "access log" --> AUD
  EGO -- "access log" --> AUD
  EGG -- "access log" --> AUD
  EGF -- "access log" --> AUD
```

worker 的對外網路可以改由 manager 提供，見[對外網路經 manager](#對外網路經-manager)。各 network 的成員見[網路](#網路)。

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
    UM["umbriel<br/>HTTPS 轉送，無網路"]
    OBG["oberon-github<br/>GitHub"]
    GF["github-fetch<br/>一次性"]
  end
  AG["agent 容器"]

  AG -- "HTTP" --> MIR
  CORE -- "exec -i" --> MIR
  CORE -- "exec -i" --> OB
  BR -- "HTTPS：loopback" --> CORE
  CORE -- "exec -i：轉送連線" --> TI
  CORE -- "exec -i：TLS 與明文各一條" --> UM
  CORE -- "exec -i：dev server 的 port" --> AG
  CORE -- "exec -i" --> OBG
  CORE -- "compose run" --> GF
```

對話、任務、記憶與設定每 15 分鐘備份一次，見[備份與還原](backup.md)。

其他電腦上的 uran 由 core daemon 以主機的 `ssh` 連線，見[遠端的 uran](hosts.md#運作)。存在硬碟的 Secret 與私鑰可以[加密](encryption.md)。

### 資料

主機上的資料只以掛載交給容器。agent 只能寫 workspace 與自己的 home，設定唯讀。uran 的秘密不掛給它，只掛你給那個 Environment 的機密檔案。

```mermaid
flowchart LR
  subgraph HOST["主機"]
    DATA[("~/.uran<br/>設定、秘密、agent home")]
    WS[("workspace<br/>每個 agent 一個資料夾")]
    MRR[("~/.uran/mirrors<br/>GitLab 的 bare mirror")]
    MRG[("~/.uran/mirrors-github<br/>GitHub 的 bare mirror")]
    HO[("~/.uran/handoff<br/>Agent 之間交接的檔案")]
    UP[("~/.uran/uploads<br/>使用者附加的檔案、GitLab 的圖片")]
    SF[("~/.uran/secret-files<br/>給 agent 的機密檔案")]
    BK[("~/.uran/backups<br/>備份，不掛給任何容器")]
  end
  AG["agent 容器"]
  OB["oberon"]
  OBG["oberon-github"]
  subgraph AUDIT["稽核"]
    VOL[("稽核 volume")]
    REP["audit-report<br/>無網路、唯讀"]
  end

  DATA -. "home 可寫；Claude 設定唯讀" .-> AG
  WS -. "/workspace 可寫" .-> AG
  MRR -. "/mirrors 唯讀" .-> AG
  MRG -. "/mirrors-github 唯讀" .-> AG
  HO -. "/handoff 唯讀" .-> AG
  UP -. "/uploads 唯讀" .-> AG
  SF -. "/secrets 唯讀" .-> AG
  OB -. "寫入 repo" .-> WS
  OB -. "fetch" .-> MRR
  OBG -. "寫入 repo" .-> WS
  OBG -. "fetch" .-> MRG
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
| | | Agent 工作時阻止 macOS 閒置休眠，見[工作中不休眠](configuration.md#工作中不休眠) |
| miranda | [`moons/miranda`](../moons/miranda) | 以 MCP over HTTP 提供 Task List 給 agent |
| | | 接收 hook 的用量回報，轉給 core；回合進行中等著的訊息由 hook 來拿 |
| titania | [`moons/titania`](../moons/titania) | 選用的 WebUI，資料與操作都經 core，見 [WebUI](web/README.md) |
| umbriel | [`moons/umbriel`](../moons/umbriel) | 以 `https://<名稱>.localhost` 開啟容器內 dev server 的 reverse proxy，見 [HTTPS 轉送](#https-轉送) |
| | | 有 HTTPS 轉送時才由 core daemon 建置與啟動，最後一個停止後移除 |
| oberon | [`moons/oberon`](../moons/oberon) | 選用的 GitLab connector，唯一持有 bot token 的元件 |
| | | 有 Agent 開了任務佇列時輪詢 bot 的 To-Do 寫入 Task List (core 以 `init` 的 `poll`、`set_poll` 開關)，clone MR／Issue 並發留言 |
| oberon-github | [`moons/oberon`](../moons/oberon)：`oberon serve-github` | 選用的 [GitHub connector](#github-connector-oberon-github)：以 GitHub App 的身分 clone、push、開 PR |
| github-fetch | [`moons/oberon`](../moons/oberon)：`oberon github-fetch` | `uran claude add github:…` 時的一次性容器，不持有 token |
| agent image、compose、設定 | [`runtime/`](../runtime) | 內嵌在 binary，寫到 `~/.uran/build` |
| egress | [`moons/ariel`](../moons/ariel) | 網域白名單 (Squid)，access log 送稽核 |
| `uran-ssh-<Environment>` | agent image 的 `ssh-agent` | 持有 SSH 私鑰，只替指定的帳號與主機簽章，見 [`uran ssh`](cli/ssh.md#運作) |
| | | 只有設定了 SSH 金鑰的 Environment 才有 |
| vm-owner、vm-files | agent image | 一次性容器：準備 volume、在 workspace 與 volume 之間[搬移 Agent 的檔案](#檔案放在虛擬機)。都沒有網路 |
| env-store、env-owner、env-tags | agent image | 一次性容器：寫入[環境元件](#環境元件)、修正 volume 的擁有者、查詢官方 image 的版本 |
| portia | [`moons/portia`](../moons/portia) | npm、NuGet、PyPI 套件白名單與稽核 |
| cressida | [`moons/cressida`](../moons/cressida) | [套件檢查](packages.md)：漏洞、授權、來源；`sca.enabled` 關閉時沒有 |
| telemetry、audit、audit-report | [`moons/prospero`](../moons/prospero) | 稽核接收、保存 90 天、報表 |

## 名詞

英文文件與翻譯一律用「英文」欄的寫法。

| 名詞 | 英文 | 意思 |
|---|---|---|
| Agent | Agent | 有名稱的 Claude Code 工作者，有自己的資料夾 `/workspace/<名稱>` 與 Tool 權限 |
| Environment (環境) | Environment | 一個 agent 容器與它的網域、套件白名單<br>多個 Agent 可以共用，預設是 `default` |
| Session | Session | `uran agent`、對話或任務回合的一次執行 |
| 對話 | Chat | 在 WebUI 與 Agent 的一段[對話](web/chats.md)，由一個以上的回合組成 |
| 回合 | Turn | Agent 處理一句訊息，從開始到停下 |
| 指揮 | Coordinator mode | [工作模式](web/modes.md)之一，讓對話把工作分給自己或其他 Agent，設定值 `coordinate` |
| 主對話 | Coordinator chat | 開出 Thread 的那段對話 |
| Thread | Thread | 主對話分出去的一件[工作](web/threads.md)，本身也是一段對話 |
| 喚醒 | Wake | Thread 停下時，uran 自動替主對話開始一個回合 |
| Task List | Task List | 交給 agent 的任務，存在主機的 core |
| 任務佇列 | Task queue | 工作模式之一，讓 Agent [接單](tasks.md#任務佇列)，設定值 `tasks` |
| 任務回合 | Task turn | 使用者開始的任務：core daemon 以 Agent 的名義以 `claude -p` 處理一個任務 |
| 核准 | Approval | agent 的高風險操作停下，等使用者放行 |
| 待辦 | Inbox | 等你的事：提問、通知、審核、追認，見[待辦](web/inbox.md) |
| 審核 | Review | Agent 的留言、label 與 reviewer 在送出前[由你決定](web/reviews.md) |
| 追認 | Confirmation | Agent 先做、之後請你[追認](web/confirmations.md)的決定 |
| 白名單 | Allowlist | 放行的網域或套件，不在其中的一律擋下 |
| 稽核 | Audit log | 連線、套件下載、tool 呼叫與設定變更的紀錄 |
| workspace | Workspace | 主機上掛給 agent 的工作區，預設 `~/uran-workspace` |
| 衛星 | Moon | `moons/` 下的周邊服務 |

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
- `handoff/`：權限 0700，不可是 symlink
    - 只有 core daemon 寫入：[`share_files`](mcp-tools.md#交接檔案) 在來源 Agent 的容器內以 agent 的身分讀檔，檢查後寫成 `<id>/<檔名>`
    - 不在主機上讀 workspace：agent 可以在檢查後把目錄換成 symlink，讓主機讀到 workspace 以外的檔案
- `uploads/`：權限 0700，不可是 symlink
    - 只有 core daemon 寫入：使用者在 WebUI [附加的檔案](web/chats.md#附加檔案)，每個 Environment 一個目錄，只掛給它的 agent 容器
    - 目錄以 Environment 的編號命名；編號分給新的 Environment 之前先清空
- `artifacts/`：權限 0700，不可是 symlink
    - 只有 core daemon 寫入：Agent 以 `show_artifact` 或回覆中的連結交出、與你在對話中點開的 HTML 檔案，讀檔方式同 `handoff/`，不掛給任何容器
    - titania 只轉送內容；瀏覽器在另一個網域顯示，見 [Artifact 的隔離](web/artifacts.md#隔離)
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
    - 不符時再檢查 3 次 (隔 1、2、4 秒)，仍不符就重建一次；再不符則移除容器，fail closed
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
    - 有永久轉送、WebUI 暫時轉送或執行中的 `uran forward` 的 Environment 不算閒置
    - 停止前取得全域鎖重查，其他 uran 指令持有時下一分鐘再試
    - `lifecycle = always`：由 `uran start` 啟動
- **session**：`uran agent <名稱>` 在 Agent 所屬 Environment 的容器開 claude
    - WebUI [對話](web/chats.md)的每一回合也是一個 session，由 core daemon 啟動
    - 主對話開的 [Thread](web/threads.md) 也是對話，在 Thread Agent 的 Environment 執行；Agent 之間只經 core 交換文字
    - [排程](web/schedules.md)：core daemon 到時間開始新對話 (定期排程) 或在原本的對話開喚醒回合 (稍後喚醒、盯的 MR 有變動)；等待期間沒有程序在執行
    - [大廳](web/lobby.md) (預設關閉)：core daemon 把你 `@` 的訊息送到每個 Agent 在那個話題的對話，並收回每個回合的結論；Agent 之間以 `mention_agent` 接力
    - [流程](web/flows.md)：core daemon 依你畫的步驟與連線開始每一步的對話，收齊結果後選下一步；步驟之間沒有程序在執行
    - [追認](web/confirmations.md)：回合中以 `confirm_later` 記到 `tasks.db`；你的「修改」由 core daemon 送回原對話開新回合
    - [自我改善](improve.md)：core daemon 由回合的輸出記下失敗與用量的狀況，不順時請 Agent 提出檢討；你核准後寫進 `~/.uran/agents/<名稱>/lessons.md`，由 `SessionStart` hook 載入新的 session，也可以[整理到它的 `CLAUDE.md`](improve.md#整理到-claudemd)
    - 每段 Thread 都有一個任務 (MR、Issue 或自訂)：core 在開始 Thread 前建立 (MR、Issue 經 oberon 讀取並檢查範圍與信任)，由 Thread claim；Thread 封存時結束。Thread 在層數上限內可以再開 Thread
    - 每個 Agent 的[工作模式](web/modes.md) (對話、指揮、任務佇列) 決定它能不能開 Thread、從佇列接單；miranda 的 tool 清單向 core 問模式
    - 工作目錄是 `/workspace/<名稱>`
    - 帶入 Agent 的 Tool 權限、LSP 與使用者加入的 plugin，對話與任務回合也一樣
    - plugin 名稱只接受英數與 `._-`
- **規則**：`runtime/workspace/CLAUDE.md` 唯讀掛為 managed memory，managed-settings 也唯讀
    - 內建的 [`uran` Skill](claude-settings.md#內建的-uran-skill) (`runtime/skills/uran/` 加上白名單內的 `docs/`) 唯讀掛為 managed Skill；內容改變時重建 agent 容器
    - managed-settings 的 env 限制輸出：Bash 15000 字元 (`BASH_MAX_OUTPUT_LENGTH`)、MCP tool 12000 token (`MAX_MCP_OUTPUT_TOKENS`)，超過的由 Claude Code 截斷或存成檔案
    - 並以 `CLAUDE_CODE_SHELL_PREFIX` 讓 Bash 的輸出先[換掉 secret](security.md#秘密的比對)
    - 並打開 Task 工具 (`CLAUDE_CODE_ENABLE_TODO_TOOLS`)：Claude Code 對新的模型預設不提供，WebUI 的[計畫](web/chats.md#計畫)需要它
    - 各層的規則見[層級](claude-settings.md)
    - 主機上改了 managed 設定，執行中的容器立即看得到
    - 「讓 Agent 修改」生效中的 Environment，改用允許編輯 `~/.claude/CLAUDE.md` 的版本
- **重建**：image、內嵌設定、managed-settings、token、路徑、其他 compose 變數改變時重建
    - 使用者層級的 Claude 設定改變時不重建：容器[看得到新的內容](claude-settings.md)
    - 掛載配置不符，或容器內的 managed 設定與主機不同時也重建
    - 每個 Environment 的容器各自判斷
    - 仍有該 Environment 的 session 時只警告
    - 但掛載配置或 managed 設定不符 (隔 1、2、4 秒再檢查都不符，排除主機忙碌等暫時的失敗) 時，拒絕開新 session，並寫主機稽核 `agent_container_mismatch`。排入的回合留著，session 結束後重建並[自動開始](web/chats.md#回合)
    - 依賴的服務都在執行時，只建立這個 Environment 的容器，不重建其他服務
- **其他服務的重建** (`uran start`、`uran agent`)：只重建設定改變的服務，開關 db 或 connector 時不動其他的；miranda 只在 uran 的版本改變時重建
    - 只換了版本而仍有回合執行中時，服務與 core daemon 都沿用舊版，回合結束後再執行 `uran start`，或在 WebUI [套用並重啟](web/README.md#重啟)才換
- **Claude Code 版本**：不鎖定，建置時經 npm registry 安裝 `latest`，見 [CLI](cli/README.md#uran-start---rebuild-與-claude-code-版本)
    - 版本字串只接受完整的 `latest` 或 x.y.z
    - Claude Code 裝在費時的步驟之後，`uran update claude` 只重跑它與之後的步驟，見 [CLI](cli/README.md#uran-update)
- **新版的檢查**：core daemon 每天查一次，只通知，`updates.check` 可關閉
    - Claude Code：在 portia 容器執行 `portia latest`，查 `registry.npmjs.org` 的公開 metadata，不經代理的路由，不寫 Portia 稽核
    - uran：主機的 `/usr/bin/curl` 對 `github.com/puckwang/uran/releases/latest` 送 `HEAD`，從 redirect 的網址讀出版本，不跟隨
    - 送出的內容不含版本、帳號或任何識別
- **建置時的安裝腳本**：`npm install --ignore-scripts`：套件的 lifecycle script 不在建置時以 root 執行
    - Claude Code 的原生 binary 由 uran 的建置腳本複製到定位
    - 只複製對應平台、版本相符、不是 symlink 的 binary
- **額外 Ubuntu 套件**：`agent.apt_packages` 在建置時從 Ubuntu 官方套件庫安裝
    - 不經 egress，來源與簽章驗證不變
    - 規則與風險見 [configuration.md](configuration.md#agentapt_packages)
- **程式分析工具**：LSP 依 `agent.lsp` 安裝，ast-grep、`uran-sinks` 與專案地圖骨架 `uran-map` 一律安裝，見 [code-analysis.md](code-analysis.md)
    - 建置時從 `registry.npmjs.org` 下載 TypeScript、pyright、ast-grep
    - 有 `csharp` 時另從 `api.nuget.org` 下載 roslyn-language-server
    - 版本與 SHA-256 固定，不符就建置失敗，不受 npm 冷卻期影響
- **Claude Code 對外流量**：使用統計、錯誤回報、自動更新預設關閉
    - `agent.telemetry` 只開啟使用統計，egress 白名單不變，見 [configuration.md](configuration.md#agent-容器)
- **套件 proxy 的 HTTPS**：agent 經 `https://portia:8443` 安裝套件，因為 NuGet 要求 HTTPS
    - 憑證由 uran 產生，CA 有名稱限制，只能簽 `portia`、`registry.npmjs.org` 與設定的 npm registry 的主機
        - 這些主機改變時換新的 CA 與憑證
    - CA 私鑰只在 `~/.uran/tls`
    - Portia 只拿到自己的憑證與私鑰
    - agent 只拿到 CA 的公開憑證 `/etc/uran/ca`
    - 沒有 `PIP_TRUSTED_HOST` 等不驗證憑證的例外
- **npm 冷卻期**：Claude Code 與其 npm 相依只裝發佈夠久的版本
    - 天數是 `agent.npm_min_age_days`，預設 3 天
    - 用來避開剛發佈、尚未被發現的惡意版本
    - 安全修補也延後同樣天數
    - 縮短要加 `--yes`
    - Portia 不做冷卻期：agent 執行期安裝的套件只受名稱白名單限制

### 檔案放在虛擬機

macOS 的容器引擎在虛擬機裡執行，主機的資料夾經 virtiofs 掛進去：每開一個檔案多約 1 ms，`npm ci`、`git status`、build 這類讀寫大量小檔案的工作因此變慢。虛擬機自己的硬碟 (volume) 沒有這段路。uran 分兩層使用它：

| | 放在虛擬機的內容 | 設定 | 預設 |
|---|---|---|---|
| 套件快取 | npm、NuGet、pip、uv、Cargo 下載的套件，與 Cargo 的編譯中間檔 | [`agent.vm_cache`](configuration.md#agent-容器) | macOS 開啟，Linux 關閉 |
| Agent 的檔案 | 一個 Agent 的整個資料夾 | [`agents.<名稱>.files`](configuration.md#agents名稱) | `mac`，在 workspace |

**套件快取**

- volume `uran-agent-cache` 掛在每個 agent 容器的 `/cache`，以環境變數告訴各工具。關閉後各工具回到 agent home，volume 留著
- Cargo 的 registry 以 `~/.cargo/registry` 的 symlink 指過去。已有這個資料夾時不動，要改用快取就自己刪除它
- `node_modules` 仍在 repo 裡：npm 會把 symlink 換成一般資料夾，掛載點又不能刪除，所以沒辦法單獨搬
- Cargo 的 `target` 只剩最後的成品 (Cargo 1.91 起)
- 由[自動清理](configuration.md#cleanup)清空

**Agent 的檔案**

- 每個 Agent 一個 volume `uran-files-<名稱>-<8 位 hex>`，掛在每個 agent 容器的 `/workspace/<名稱>`，蓋住 workspace 裡同名的資料夾。oberon 與 oberon-github 也掛，checkout 與 push 照常
- 設定的是「想放在哪裡」，實際的位置記在 `~/.uran/state/vm-files.toml`。這個檔案讀不到或內容不對時拒絕啟動，不當成在 workspace
- 兩者不同時，下次 `uran start` (含 WebUI 的重啟) 搬移：
    1. 終端機的 `uran agent` 或使用中的遠端控制還開著時不搬，照原來的位置啟動。原因印在終端機，也顯示在 WebUI 的 Agent 頁；之後會一直提示要重啟
    2. 停止 daemon 與掛著 workspace 的容器，執行中的回合會中斷
    3. 一次性容器 vm-files 複製，再讀回來比對內容、執行權限與 symlink
    4. 都相同才換過去；任何一步失敗都維持原來的位置，原因列在 Agent 頁
- 搬進去後，原來的資料夾留在 `<workspace>/.moved/<名稱>-<時間>/`，uran 不刪除；原處只留一個 `README.txt`
- 搬回來時，只差大小寫或 Unicode 組合方式的檔名在 Mac 分不出來，會列出並拒絕。核對完才刪除 volume
- volume 由 uran 建立，compose 只引用 (`external`)：不見時拒絕啟動，`down -v` 也不會刪除它
- 容器建立後以 mountinfo 核對來源是那個 volume，不符就拒絕開 session

主機看不到 volume 的內容，需要時在容器內以 agent 的身分執行 `vm-files`：

| 功能 | 檔案在虛擬機時 |
|---|---|
| repo 的 push 狀態與大小 | 每分鐘在背景問一次容器 |
| 刪除沒有使用的 mirror | 先問容器哪些還在用；問不到就不刪 |
| 開啟對話中的檔案 | 讀出內容，以 App 開啟的是唯讀的副本 |
| 刪除 Agent | 檔案留在 volume，之後仍可搬回 |
| 改名 | 拒絕，要先搬回 workspace |
| 備份 | 每天一份 push 救不回來的部分，見 [backup.md](backup.md#虛擬機裡的檔案) |
| 和其他主機同步記憶 | `CLAUDE.md`、`CLAUDE.local.md` 不同步；其他記憶照常 |

### 環境元件

每個 Environment 可以選 Node.js、Python、Rust、.NET SDK 與 Playwright 的 Chromium 的版本 (可多個)。image 只內建 Node.js 與 Python，其他要加入才有。檔案取自官方 container image，不重建 agent image，執行中的 session 立即可用。

```mermaid
flowchart LR
  subgraph HOST["主機"]
    CORE["uran"]
    ENG["容器引擎"]
  end
  OFF["官方 image<br/>node、python、rust、dotnet/sdk、playwright"]
  ST["env-store<br/>一次性、無網路"]
  VOL[("env-components volume")]
  AG["agent 容器"]

  CORE --> ENG
  ENG -- "1. pull，解析 digest" --> OFF
  ENG -- "2. 不啟動，只取出檔案" --> ST
  ST -- "3. 寫入" --> VOL
  VOL -. "4. /opt/env 唯讀" .-> AG
```

- **來源**：`docker.io/library/node`、`python`、`rust` 的 `bookworm-slim` 版，與 `mcr.microsoft.com/dotnet/sdk`、`mcr.microsoft.com/playwright` 的 `noble` 版
    - pull 後只用解析到的 digest；digest、完整版本與時間記在 `state/env-components.toml` 與主機稽核 `env_component_install`
    - image 建立未滿 3 天時拒絕，`--allow-recent` 或 WebUI 勾選後放行
    - 只有更新 (`--rebuild` 時含 Playwright) 才換成新的 digest，uran 不自動更新
    - pull 前主機沒有的 image，用完即移除
- **Rust**：官方 image 沒有 clippy、rustfmt，所以在它的容器內執行 `rustup component add` 補裝
    - 這是唯一會執行官方 image 內程式的步驟：非 root、沒有掛載與 capability，只經 `egress-components` 連 `static.rust-lang.org`
- **Playwright**：只取 Chromium、headless shell、ffmpeg，與 Chromium 用到的函式庫和字型；Firefox、WebKit 不取。官方 image 下載約 1 GB，留下約 850 MB
    - `playwright@1`、`playwright@1.66` 選涵蓋的最新版；最新的建立未滿 3 天時用前一個
    - 瀏覽器在 `/opt/env/e/<slot>/browsers` (`PLAYWRIGHT_BROWSERS_PATH`)。每版 Playwright 只認自己的 Chromium，所以元件要與專案的 `playwright` 套件同版本；可以同時裝多版
    - `uran-browser` 用第一個 1.60 以上的版本內建的 `playwright cli`
    - 函式庫與字型由 `chromium-view.sh` 在啟動時指定，只給瀏覽器用
    - 官方 image 沒有 npm 套件：`playwright` 指令以 `npx` 執行同版本的套件，經 Portia 安裝
- **補裝**：設定裡有、還沒安裝的元件由 core daemon 在背景安裝，失敗時一小時後再試，實際的錯誤顯示在環境頁，完整的輸出在 `uran logs daemon`。官方目前的 image 建立未滿 3 天時，用它涵蓋的前一個完整版本
    - `uran start --rebuild` 也更新 Playwright，因為舊的 Chromium 有已知漏洞；已是最新的不重新下載
- **volume 的擁有者**：Podman 5.0 到 5.2 第一次掛載時，會把擁有者設成 agent，env-store 因此寫不進去。這時 uran 執行一次 env-owner 改回 root，再重試一次；使用者不必處理，現有的檔案不變
- **共用**：相同的 `<種類>@<版本>` 只存一份，更新時所有使用它的 Environment 一起變
    - 沒有 Environment 使用的版本，在沒有 session 與程式使用時清除
    - volume 被刪除時，下次建立 agent 容器會警告，要立刻重新安裝時用 `uran env components <名稱> update --yes`
- **選用版本**：`/opt/env/e/<slot>/bin` 在 PATH 中排在 uran 的指令與 agent 自己安裝的之後、image 內建的之前
    - 從目前目錄往上找 `.nvmrc`、`.node-version`、`.python-version`、`rust-toolchain.toml`、`rust-toolchain`，選清單中符合的版本 (`26` 符合 `26.3.0`)
    - 版本檔只接受數字與 `.`；其他寫法 (`lts/*`、`stable`) 視為沒有指定，用清單中同種的第一個
    - .NET 的各版本合併在同一個目錄，由 `dotnet` 依 `global.json` 選，沒有時用最新的
    - 名稱帶版本的指令 (`python3.13`) 用那個版本；cargo 呼叫的 rustc 與它同版本
    - 清單中沒有、但 image 內建的符合時 (Node.js、Python)，用內建的
    - 都沒有時，指令以 127 結束，並提示用 [`request_component`](mcp-tools.md) 申請
- **限制**
    - Python 更新後，用舊版本建立的 venv 可能要重建；`tkinter` 不能用
    - Portia 不支援 Cargo：下載 crate 要另外開放 `index.crates.io`、`static.crates.io`

## Task List

任務、核准、用量回報、稽核的 hook、大檔 Read 的關卡、誘餌檔、訂閱配額、Repo 的狀態的設計見 [tasks.md](tasks.md)。WebUI 的[用量分析](web/screens.md#用量分析)由 core 讀 agent 的 transcript (只取 metadata，見 [security.md](security.md))。

## GitLab connector (oberon)

見 [gitlab/architecture.md](gitlab/architecture.md)。

## GitHub connector (oberon-github)

使用方式見 [github/README.md](github/README.md)，oberon 內部見 [oberon 架構](../moons/oberon/docs/architecture.md#github)。

```
core daemon ─ 簽 JWT ─ exec -i ─▶ oberon-github ─▶ egress-github ─▶ api.github.com、github.com
                                       ├─ ~/.uran/mirrors-github/<id>.git (bare mirror；agent 唯讀)
                                       └─ ~/uran-workspace/<agent>/… (agent 的 repo)
```

一次請求的憑證分三層，越靠近外部的越短命：

| 憑證 | 在哪裡 | 有效時間 |
|---|---|---|
| App 的私鑰 | 主機的 `~/.uran/secrets`，只有 core 讀取 | 直到你在 GitHub 刪除 |
| JWT | core 每個請求簽一次，交給 oberon-github | 最多 10 分鐘 |
| installation token | oberon-github 的記憶體，請求結束即丟棄 | 1 小時；只含一個 repo 與這次需要的權限 |

- **與 oberon 分開**：同一個 image，另一個容器、網路、egress 與 mirror 目錄。兩邊拿不到對方的憑證與 mirror
- **啟動條件**：`github.enabled`、`github.app_id` 與 `github-app-key` 都有
- **專案 id**：GitHub 的 repo id 加上 2^52，不會和 GitLab 的 id 相同。登記的 repo、核准與 mirror 都以它區分
- **改名與轉移**：不跟隨 redirect，並以 id 核對。同名的另一個 repo 不能頂替
- **公開的 repo**：oberon 在每次 push 與開 PR 前重查。變成公開而沒有核准時拒絕

## Claude 設定的 GitHub 來源 (github-fetch)

`uran claude add` 的來源是 GitHub 時才執行：網址、`github:<owner>/<repo>@<commit SHA>` 或 `:<分支或 tag>`、marketplace 的 plugin。指令見 [CLI](cli/claude.md#uran-claude)。oberon 內部見 [oberon 架構](../moons/oberon/docs/architecture.md#github-fetch)。

```
core ─ compose run --rm github-fetch <spec> ─▶ github-fetch ─▶ egress-github-fetch ─▶ github.com
                                                    │ 只寫一般檔案
                                                    ▼
core ◀─ 讀取、列出內容、使用者確認 ── ~/.uran/github/<隨機>/ (讀完即刪除)
```

- **容器**：與 oberon 同一個 image，一次性執行，結束即移除
    - egress-github-fetch 由 core 移除，不讓使用者等它：CLI 在顯示預覽前交給另一個程序移除，WebUI 閒置 60 秒後移除，接著的取得沿用同一個；取得失敗時立即移除，取得途中被中斷時由下一次取得或 daemon 啟動後移除
    - 不放任何 token，不掛 workspace、mirror、Claude 設定
    - 只把 0700 的空輸出目錄 `~/.uran/github/<隨機>/` 掛為 `/out`
    - 根檔案系統唯讀、`/tmp` 為 tmpfs、cap_drop ALL、非 root
- **網路**：只在 internal 的 `github-fetch-net`，對外只經 egress-github-fetch
    - egress-github-fetch 的白名單固定只有 `github.com`
    - 與 agent、oberon、oberon-github 的 egress 分開，access log 送稽核
- **參數**：spec 不經 shell，core 與 oberon 各檢查一次
    - `@<commit SHA>`：只接受完整的 40 位小寫 SHA
    - `:<分支或 tag>`：先解析成 commit SHA，之後同 `@`，core 確認與記錄解析出的 SHA
    - 同名時分支優先於 tag
- **取得**：只取指定 commit 的清單與路徑底下的內容，先檢查全部項目再寫出
    - 有 symlink、submodule、非 UTF-8 或不安全的路徑、大小寫衝突時整個拒絕
    - 超過 4096 個檔案、單檔 8 MiB、總計 64 MiB、32 層時也整個拒絕
- **寫入 Claude 設定**：之後同本機路徑：core 檢查、列出內容，使用者確認才寫入 `~/.uran/claude/`
    - 含 hook 或 MCP server 時要完整輸入來源的 `owner/repo`
- **稽核**：主機稽核 `claude_github_fetch`：`source`、`ok`
    - egress-github-fetch 的連線記在 Squid access log

## Claude 設定的 GitLab 來源

`uran claude add gitlab:<專案>@<commit SHA>[/<路徑>]`、`:<分支或 tag>`、GitLab 的網址與 WebUI 的新增，都由既有的 oberon 連線取得，不另開容器。

```
uran CLI、WebUI ─▶ core daemon ─▶ oberon ─▶ egress-oberon ─▶ GitLab
core ◀─ 檢查、列出內容、使用者確認 ── 暫存目錄 (讀完即刪除)
```

- **條件**：`gitlab.enabled`、`gitlab.allow.clone`
    - oberon 與 core 各檢查一次範圍，扣除排除的專案與群組
- **分支與 tag**：先解析成 commit SHA，規則同 GitHub
- **取得**：oberon 以 bot token 用 git 讀取指定的 commit，不逐檔呼叫 API
    - 先取檔案清單並檢查，再一次下載路徑底下的內容；不抓歷史，也不下載其他資料夾
    - 不經 mirror：mirror 含全部歷史，而且 agent 讀得到
    - Git LFS 的檔案只有 pointer，預覽會提示
    - 只接受一般檔案，拒絕 symlink、submodule
    - 上限單檔 8 MiB、4096 個檔案、總計 64 MiB；內容分段傳給 core，每段 256 KiB
    - core 再檢查路徑、每個檔案的大小與總大小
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
        - db，啟用時才有；db-relay 共用它的 network namespace
        - portia 固定為 `10.231.0.9`
        - 固定 IP 以外從 `10.231.0.128/25` 動態分配
    - npm registry 的主機：agent 容器把 `registry.npmjs.org` 與每個 npm 上游的主機指到 portia (`extra_hosts` 與 `NO_PROXY`)
        - 專案的 `.npmrc` 為 scope 指定 registry、lock 檔記著私有 registry 的網址時，npm 仍經 portia 安裝
        - 網域白名單已放行的主機除外：照舊直接經 egress 連線
        - portia 依 `Host` 找出上游，另外監聽這些 registry 的 port ([moons/portia](../moons/portia/docs/configuration.md#server))
        - 主機改變時，沒有開著的 session 才重建 agent 容器
    - 對外：無，internal
- `outbound`
    - 成員：egress、portia、egress-oberon、egress-github、egress-github-fetch、egress-cressida、egress-components；提供對外網路給其他主機時另有 egress-hosts
    - 對外：有
        - [對外網路經 manager](#對外網路經-manager) 的 worker：換成沒有對外路由的 `uran_uplink` (`10.231.1.0/24`)，多一個 `uplink`
        - portia 另連到使用者以 `uran package upstream add` 設定的私有 registry，可在區域網路
- `audit`
    - 成員：egress、egress-oberon、egress-github、egress-github-fetch、egress-cressida、egress-components、egress-hosts、audit
    - 對外：無，internal
- `oberon-net`
    - 成員：oberon、egress-oberon
    - 對外：無，internal
- `oberon-github-net`
    - 成員：oberon-github、egress-github，只在 GitHub connector 啟用時
    - 對外：無，internal
- `github-fetch-net`
    - 成員：github-fetch、egress-github-fetch，只在 `uran claude add github:…` 時 (egress-github-fetch 最多多留 60 秒)
    - 對外：無，internal
- `cressida-net`
    - 成員：cressida、egress-cressida，`sca.enabled` 關閉時沒有
    - 對外：無，internal；egress-cressida 的白名單固定為 `osv-vulnerabilities.storage.googleapis.com`、`api.deps.dev`、`registry.npmjs.org`、`pypi.org`、`api.nuget.org`
- `components-net`
    - 成員：env-tags (查版本)、env-rust (補裝 Rust 元件)、egress-components，都是一次性的
    - 對外：無，internal；egress-components 的白名單固定為 `registry-1.docker.io`、`auth.docker.io`、`mcr.microsoft.com`、`static.rust-lang.org`
- `hosts-net`
    - 成員：outlet、egress-hosts，只在[提供對外網路](hosts.md#對外網路)給其他主機時
    - 對外：無，internal
- **無：`network_mode: none`**
    - 成員：titania、umbriel、`uran-ssh-<Environment>`、env-store、env-owner、vm-owner、vm-files
    - 對外：無
        - 瀏覽器的連線由 core 經 `exec` 轉送

### HTTPS 轉送

[`uran forward --https`](cli/agents.md#uran-forward)、WebUI 或 `request_forward` 給了名稱時，以 `https://<名稱>.localhost:<web.dev_port>` 開啟容器的 port。

```mermaid
flowchart LR
  BR["瀏覽器<br/>https://app.localhost:1782"]
  CORE["core daemon<br/>監聽 127.0.0.1、::1"]
  UM["umbriel<br/>解開 TLS、比對 Host"]
  AG["agent 容器<br/>127.0.0.1:5173"]
  BR -- "TLS" --> CORE
  CORE -- "exec：TLS" --> UM
  UM -- "exec：HTTP" --> CORE
  CORE -- "exec" --> AG
```

- **所有名稱共用一個主機 port**：umbriel 依 Host 決定名稱，再請 core 接到 dev server；core 只依自己的清單決定目的地，不採用 umbriel 給的位址
- **憑證**：WebUI 的[本機 CA](web/README.md#設定與資料) 簽發 (其他電腦連上時由[它的 CA](hosts.md#轉送) 簽發)，只涵蓋目前的名稱；私鑰每次重新產生，只在 core 與 umbriel 的記憶體
- **連不到時**：umbriel 回應說明的頁面，例如「容器的 port 5173 沒有程式在聽」
- **WebSocket** (HMR) 可用；只有 HTTP/1.1
- **上限**：100 個名稱，同時 96 條連線

### 資料庫的一主一備

兩台主機的 PostgreSQL [一主一備](hosts.md#資料庫)時，Agent 照舊連 `db:5432`。備庫那台由轉接容器 `db-relay` 決定接到哪裡。

```mermaid
flowchart LR
  subgraph S["備庫那台"]
    AG["agent 容器"]
    RE["db-relay<br/>db:5432"]
    SB["PostgreSQL<br/>只聽 127.0.0.1"]
    C1["core daemon"]
  end
  subgraph P["主庫那台"]
    C2["core daemon"]
    PR["PostgreSQL"]
  end
  AG --> RE
  SB -- "複製" --> RE
  RE -- "exec" --> C1
  C1 -- "SSH" --> C2
  C2 -- "exec" --> PR
  RE -. "斷線時，唯讀" .-> SB
```

- `db-relay` 與 umbriel 同一個 image，和 db 共用 network namespace，只在這台是備庫時執行。它沒有自己的網路，不讀內容，也不知道密碼
- 複製到一半時，它不接受 Agent 的連線
- 兩台各自在 `state/db-pair.toml` 記下自己的角色。加入主機的那台決定何時複製、交換，另一台只做它要求的事
- 換成另一台的內容時，在同一個 volume 以 `pg_basebackup` 複製完整份，再換過去。中途失敗時原本的資料還在

### 對外網路經 manager

[開啟後](hosts.md#對外網路)，worker 的每個 egress 與 portia 都把連線交給 `uplink`，由兩台的 core 經 SSH 送到 manager，再從 `egress-hosts` 出去。

```mermaid
flowchart LR
  subgraph W["worker"]
    AG["agent 容器"]
    EG["egress、portia<br/>先用同步來的白名單擋"]
    UP["uplink"]
    C1["core daemon"]
  end
  subgraph M["manager"]
    C2["core daemon<br/>決定是哪一台"]
    OU["outlet<br/>標明是哪一台"]
    EH["egress-hosts<br/>依那一台的規則放行"]
  end
  WEB["外部、manager 的內網與 VPN"]
  AG --> EG -- "HTTP proxy" --> UP
  C1 -- "exec" --> UP
  C1 -- "SSH" --> C2
  C2 -- "exec" --> OU --> EH --> WEB
```

- worker 的對外網路換成沒有路由的，所以漏掉的服務只會連不出去，不會繞過 manager
- egress 以 `never_direct` 交給 `uplink`。任一段沒接上時立刻關閉連線
- `uplink`、`outlet` 與 umbriel 同一個 image，不解析 HTTP，也不解開 TLS
- `outlet` 在每條連線最前面寫一行 [PROXY protocol](https://www.haproxy.org/download/1.8/doc/proxy-protocol.txt)，來源 `10.231.2.(10 + 編號)` 代表哪一台，不是真的位址。`egress-hosts` 的 port 5140 只收有這一行的
- DNS 由 manager 查。`dst` 的檢查 (loopback、link-local、uran 的網段) 在 manager 做
- 和這台自己的 egress 分開：各自的容器與規則，一邊重新載入不影響另一邊
- 建置 image 與 pull 官方 image 不在內：由 worker 的容器引擎直接下載，所以兩台的 CPU 架構可以不同
- 同時的連線：每台 worker 256 條，超過的排隊；manager 上合計 1024 條，超過的關閉

### 白名單的套用

網域 (`uran network`、`uran env`、WebUI) 與套件改變時，core 寫入 `~/.uran/build/config` 後立即套用到執行中的服務：

- **egress**：重新載入，不重建：已建立的連線不中斷
    - 白名單檔在唯讀掛載的目錄 `config/egress/` (全域 `_global.txt`、每個 Environment 一個 `<名稱>.txt`)，以 rename 原子寫入
    1. 確認容器內 `access.conf` 的 SHA-256 與主機相同 (單檔掛載看不到新檔：不同就直接重建，不等待)，再確認每個白名單檔的 SHA-256 都與主機相同，最多等 6 秒
    2. 送 SIGHUP 給 Squid (`kill -HUP 1`，以 image 的非 root 使用者執行)
    3. Squid 的 log 出現新的 `Reconfiguring Squid Cache` 與 `Accepting HTTP Socket connections`，再確認一次檔案
    - 任一步失敗或逾時就改為重建 egress；重建也失敗時回報錯誤，不回報成功
    - `access.conf` 在 Environment 增減時改變，因此 Environment 增減一律重建
    - `host:port` 與 IP 的規則在 `config/egress/ports.conf`；移除、暫停它們或 SSH 金鑰時 `access.conf` 的 `ports-revision` 加一，因此重建，切斷既有的連線
    - 重新載入前已建立的 CONNECT tunnel 到關閉前不受新白名單影響
- **portia**：沒有重新載入，重建
    - WebUI 一次移除多個套件是一個操作，只重建一次
- **上次套用的紀錄** (`state/services.stamp`)：設定檔的內容改變前先標為未套用，套用成功才更新。引擎沒有回應或中途失敗時，之後改回原設定也會再套用

## 安全

信任邊界、憑證的交付與已知風險見 [security.md](security.md)。
