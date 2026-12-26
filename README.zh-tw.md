<p align="center"><img src="docs/assets/uran-logo.svg" width="160" alt="uran logo"></p>

# uran

[English](README.md) | 台灣中文

> [!WARNING]
> uran 目前是測試中的版本，指令、設定與行為在版本之間可能大幅變動。
> WebUI 與 `docs/` 的文件以台灣中文撰寫。英文目前只有 README 與[快速開始](docs/quickstart.en.md)。

讓 Claude Code 在你 Mac 上的沙箱裡工作。你在瀏覽器下指令、看進度，高風險的操作由你核准。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/screenshots/hero-dark.png">
  <img src="docs/assets/screenshots/hero-light.png" alt="主對話把三件工作分給三個 Agent，右側列出每段 Thread 的進度">
</picture>

> 名稱取自天王星 (Ouranos)，周邊服務以其衛星命名，見下方的衛星表。

## Features

- **隔離**：Agent 在沒有對外網路的容器內執行，你的專案中只看得到放進 workspace 的。連外只能到白名單內的網站。
- **權控**：每個 Agent 有自己的 Tool 權限。clone、push、留言等 Git 操作各自設成允許、詢問或拒絕，要詢問的停下等你核准。
- **安全**：GitLab token、GitHub App 私鑰與私有 registry 憑證不進 agent 容器。連線、套件下載與 tool 呼叫都留下稽核。
- **整合**：處理 GitLab 的 MR 與 Issue，在 GitHub 上 clone、push、開 PR。npm、NuGet、PyPI 與私有 registry 只裝得到白名單內的套件。
- **指揮**：一段對話把工作分給多個 Agent 同時進行，每件工作是一段 Thread。做完或卡住時，它看過結果再回報給你。

<p>
  <img src="docs/assets/screenshots/approvals.png" width="49%" alt="待辦頁：一張套件申請與一張改到 CI 的推送">
  <img src="docs/assets/screenshots/audit.png" width="49%" alt="稽核紀錄：被封鎖的網站可以直接允許">
</p>

運作方式見[架構](docs/architecture.md)，信任邊界與已知風險見[安全](docs/security.md)。

## 快速開始

需要 macOS (Apple Silicon) 或 Linux，以及 Podman 或 Docker。macOS 以 Homebrew 安裝 (`brew install puckwang/tap/uran`)；Linux 見[安裝](docs/installation.md)。

```sh
uran web passwd                          # 設定 WebUI 密碼 (帳號 uran)
uran config set web.enabled true --yes
uran start                               # 第一次會建置 image (數分鐘)
uran web trust                           # 照著顯示的指令信任本機 CA (一次性)
uran web open                            # https://uran.localhost:1781
```

接著設定 Claude 的認證，按「新增對話」就能下第一個指令。完整步驟見[快速開始](docs/quickstart.md)。習慣終端機時，用 `uran agent` 直接開 Claude Code session。

## 文件地圖

| 想知道 | 文件 |
|---|---|
| 怎麼安裝、升級、移除 | [安裝](docs/installation.md) |
| 怎麼跑起第一個 agent | [快速開始](docs/quickstart.md) |
| 怎麼對話、讓一段對話指揮多段 Thread | [對話](docs/web/chats.md)、[Thread](docs/web/threads.md) |
| 系統怎麼組成 | [架構](docs/architecture.md)、[名詞的中英對照](docs/architecture.md#名詞) |
| Task List、核准、用量、誘餌檔 | [Task List](docs/tasks.md) |
| 信任邊界、憑證、已知風險 | [安全](docs/security.md) |
| 有哪些指令 | [CLI](docs/cli/README.md)：[Agent 與 Environment](docs/cli/agents.md)、[任務與核准](docs/cli/tasks.md)、[網路與套件](docs/cli/policy.md)、[SSH](docs/cli/ssh.md)、[Claude 設定](docs/cli/claude.md) |
| 備份與還原 | [備份與還原](docs/backup.md) |
| 連到其他電腦上的 uran | [遠端的 uran](docs/hosts.md) |
| 加密 Secret 與金鑰、撤銷主機 | [加密](docs/encryption.md) |
| 資料目錄、設定、秘密 | [設定](docs/configuration.md) |
| Claude 設定的層級 | [Claude 設定](docs/claude-settings.md) |
| 網頁管理介面 | [WebUI](docs/web/README.md)、[資料驗證](docs/web/validation.md)、[共用元件](docs/web/components.md)、[GitLab 頁](docs/web/gitlab.md) |
| 看 agent 給的頁面、圖表與開發中的網站 | [Artifact 與專案網站](docs/web/artifacts.md) |
| 自訂多個 agent 的工作流程 | [流程](docs/web/flows.md) |
| 在一個頁面用 `@` 指揮所有 agent | [對話大廳](docs/web/lobby.md) |
| 讓 agent 定期或稍後工作 | [排程](docs/web/schedules.md) |
| 審核 agent 送到 GitLab 的留言與 label | [送出前的審核](docs/web/reviews.md) |
| 追認 agent 先做的決定 | [追認](docs/web/confirmations.md) |
| Agent 從不順的回合學到的作法、重複發生的狀況 | [自我改善](docs/improve.md) |
| 讓 agent 在 GitHub clone、push、開 PR，不給 token | [GitHub](docs/github/README.md)、[建立 GitHub App](docs/github/README.md#建立-github-app) |
| 讓 agent 處理 GitLab 的 MR 與 Issue | [GitLab](docs/gitlab/README.md)、[建立 bot token](docs/gitlab/README.md#建立-bot-token) |
| 讓 agent 使用外部的 MCP Server | [MCP Server](docs/mcp-servers.md) |
| agent 經 MCP 能做什麼、哪些要你核准 | [MCP tool](docs/mcp-tools.md) |
| 檢查改到的套件：漏洞、授權、剛發佈的版本 | [套件檢查](docs/packages.md) |
| agent 的 LSP 與敏感呼叫清單 | [程式分析工具](docs/code-analysis.md) |
| 怎麼編譯、測試、釋出版本 | [開發](docs/development.md) |
| 各版本的變更 | [CHANGELOG](CHANGELOG.md) (0.2.0 以前：[CHANGELOG-archive](CHANGELOG-archive.md)) |
| 尚未實作的項目 | [Roadmap](docs/roadmap.md) |
| 每次變更講定的決定與實作規格 | [開發紀錄](.teiso/changes/) |

| 衛星 | 用途 | 文件 |
|---|---|---|
| [Ariel](moons/ariel) | egress | [架構](moons/ariel/docs/architecture.md)、[設定](moons/ariel/docs/configuration.md)、[稽核紀錄](moons/ariel/docs/audit-log.md)、[開發](moons/ariel/docs/development.md) |
| [Portia](moons/portia) | 套件 | [架構](moons/portia/docs/architecture.md)、[設定](moons/portia/docs/configuration.md)、[稽核紀錄](moons/portia/docs/audit-log.md)、[部署](moons/portia/docs/deployment.md)、[開發](moons/portia/docs/development.md) |
| [Prospero](moons/prospero) | 稽核 | [架構](moons/prospero/docs/architecture.md)、[設定](moons/prospero/docs/configuration.md)、[稽核紀錄](moons/prospero/docs/audit-log.md)、[開發](moons/prospero/docs/development.md) |
| [Miranda](moons/miranda) | agent 與 core 之間的訊息轉送 | [架構](moons/miranda/docs/architecture.md)、[協定](moons/miranda/docs/protocol.md)、[開發](moons/miranda/docs/development.md) |
| [Cressida](moons/cressida) | 套件檢查：漏洞、授權、來源 | [架構](moons/cressida/docs/architecture.md)、[協定](moons/cressida/docs/protocol.md) |
| [Oberon](moons/oberon) | 選用的 GitLab 與 GitHub connector | [架構](moons/oberon/docs/architecture.md)、[協定](moons/oberon/docs/protocol.md)、[開發](moons/oberon/docs/development.md) |
| [Titania](moons/titania) | 選用的 WebUI | [架構](moons/titania/docs/architecture.md)、[協定](moons/titania/docs/protocol.md)、[開發](moons/titania/docs/development.md) |
| [Umbriel](moons/umbriel) | 以 HTTPS 網址開啟容器內的 dev server | [架構](moons/umbriel/docs/architecture.md)、[協定](moons/umbriel/docs/protocol.md)、[開發](moons/umbriel/docs/development.md) |

## 回報問題

請開 Issue，目前不接受外部 PR，見 [CONTRIBUTING.md](CONTRIBUTING.md)。漏洞請私下回報，見 [SECURITY.md](SECURITY.md)。

## 授權

[Apache-2.0](LICENSE)
