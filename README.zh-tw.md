<p align="center"><img src="docs/assets/uran-logo.svg" width="160" alt="uran logo"></p>

# uran

[English](README.md) | 台灣中文

> [!WARNING]
> uran 目前是測試中的版本，指令、設定與行為在版本之間可能大幅變動。
> `docs/` 的文件以台灣中文撰寫，英文翻譯進行中。

給 AI agent 的沙箱：`uran start` 啟動整個系統，`uran agent` 就在隔離的容器內開一個 Claude Code session。

> 名稱取自天王星 (Ouranos)，周邊服務以其衛星命名，見下方的衛星表。

## 防護

| agent 想做的事 | uran 的處理 |
|---|---|
| 連外 | 經 egress，只放行網域白名單 |
| 安裝套件 | 經 Portia，只放行套件白名單 |
| 改規則與設定 | managed 設定唯讀掛載 |
| 拿 GitLab token、GitHub App 私鑰、私有 registry 憑證 | 不進 agent 容器 |
| 改 CI、force push、接手別人的任務 | 停下等使用者核准 |
| 連線、下載套件、呼叫 tool | 留下稽核 |

細節與已知風險見[安全](docs/security.md)。

## 快速開始

需要 macOS (Apple Silicon) 與 Podman 或 Docker。以 Homebrew 安裝 (`brew install puckwang/tap/uran`)，或見[安裝](docs/installation.md)。

```sh
uran web passwd                          # 設定 WebUI 密碼 (帳號 uran)
uran config set web.enabled true --yes
uran start                               # 第一次會建置 image (數分鐘)
uran web trust                           # 照著顯示的指令信任本機 CA (一次性)
uran web open                            # https://uran.localhost:1781
```

之後在 WebUI 設定認證、建立 Agent、交任務、放行網站與套件、核准申請、查稽核。也可以用 `uran agent` 在終端機直接開 Claude Code session。完整步驟見[快速開始](docs/quickstart.md)。

## 文件地圖

| 想知道 | 文件 |
|---|---|
| 怎麼安裝、升級、移除 | [安裝](docs/installation.md) |
| 怎麼跑起第一個 agent | [快速開始](docs/quickstart.md) |
| 系統怎麼組成 | [架構](docs/architecture.md) |
| Task List、核准、用量、誘餌檔 | [Task List](docs/tasks.md) |
| 信任邊界、憑證、已知風險 | [安全](docs/security.md) |
| 有哪些指令 | [CLI](docs/cli/README.md)：[Agent 與 Environment](docs/cli/agents.md)、[任務與核准](docs/cli/tasks.md)、[網路與套件](docs/cli/policy.md)、[SSH](docs/cli/ssh.md)、[Claude 設定](docs/cli/claude.md) |
| 資料目錄、設定、秘密 | [設定](docs/configuration.md) |
| Claude 設定的層級 | [Claude 設定](docs/claude-settings.md) |
| 網頁管理介面 | [WebUI](docs/web/README.md)、[資料驗證](docs/web/validation.md)、[共用元件](docs/web/components.md)、[GitLab 頁](docs/web/gitlab.md) |
| 自訂多個 agent 的工作流程 | [流程](docs/web/flows.md) |
| 讓 agent 定期或稍後工作 | [排程](docs/web/schedules.md) |
| 追認 agent 先做的決定 | [待確認](docs/web/confirmations.md) |
| Agent 從不順的回合學到的作法、重複發生的狀況 | [自我改善](docs/improve.md) |
| 讓 agent 在 GitHub clone、push、開 PR，不給 token | [GitHub](docs/github/README.md)、[建立 GitHub App](docs/github/README.md#建立-github-app) |
| 讓 agent 處理 GitLab 的 MR 與 Issue | [GitLab](docs/gitlab/README.md)、[建立 bot token](docs/gitlab/README.md#建立-bot-token) |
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

## 回報問題

請開 Issue，目前不接受外部 PR，見 [CONTRIBUTING.md](CONTRIBUTING.md)。漏洞請私下回報，見 [SECURITY.md](SECURITY.md)。

## 授權

[Apache-2.0](LICENSE)
