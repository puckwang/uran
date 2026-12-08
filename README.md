<p align="center"><img src="docs/assets/uran-logo.svg" width="160" alt="uran logo"></p>

# uran

給 AI agent 的沙箱：`uran start` 啟動整個系統，`uran agent` 就在隔離的容器內開一個 Claude Code session。

> 名稱取自天王星 (Ouranos)，周邊服務以其衛星命名，見下方的衛星表。

## 快速開始

```sh
# 從 GitHub Release 下載 uran-macos-arm64.tar.gz 並驗證 (見 docs/development.md)，或在 macOS VM 內 cargo build --release --locked
uran secret set anthropic-api-key    # 或在容器內 /login
uran start                           # 第一次會建置 image (數分鐘)，再啟動所有容器
uran agent                           # agent「main」，工作目錄 ~/uran-workspace/main (workspace 可設定)
uran agent reviewer                  # 另一個 agent (預設在同一個 Environment 的容器)
uran task add "整理 README" < note.md  # Task List：agent 以 MCP 取得並完成
uran auto rule add reviewer --kind mr  # Auto 規則：reviewer 處理範圍內的 MR
uran auto start reviewer --yes       # 一段時間內無人看管地處理符合規則的任務
uran network allow example.com       # 允許網站 (預設只有 api.anthropic.com、platform.claude.com)
uran network allow github.com        # agent 要用 GitHub 時，另需 uran secret set github
uran package allow npm react         # 允許套件
uran audit --since week              # 稽核報表
```

## 文件地圖

| 想知道 | 文件 |
|---|---|
| 系統怎麼組成、信任邊界、已知風險 | [架構](docs/architecture.md) |
| 有哪些指令 | [CLI](docs/cli.md) |
| 資料目錄、設定、秘密 | [設定](docs/configuration.md) |
| 網頁管理介面 | [WebUI](docs/web.md) |
| agent 的 LSP 與敏感呼叫清單 | [程式分析工具](docs/code-analysis.md) |
| 怎麼編譯、測試、取得 binary、釋出版本 | [開發](docs/development.md) |
| 各版本的變更 | [CHANGELOG](CHANGELOG.md) |
| 尚未實作的項目 | [Roadmap](docs/roadmap.md) |
| 每次變更講定的決定與實作規格 | [開發紀錄](.teiso/changes/) |

| 衛星 | 用途 | 文件 |
|---|---|---|
| [Ariel](moons/ariel) | egress | [架構](moons/ariel/docs/architecture.md)、[設定](moons/ariel/docs/configuration.md)、[稽核紀錄](moons/ariel/docs/audit-log.md)、[開發](moons/ariel/docs/development.md) |
| [Portia](moons/portia) | 套件 | [架構](moons/portia/docs/architecture.md)、[設定](moons/portia/docs/configuration.md)、[稽核紀錄](moons/portia/docs/audit-log.md)、[部署](moons/portia/docs/deployment.md)、[開發](moons/portia/docs/development.md) |
| [Prospero](moons/prospero) | 稽核 | [架構](moons/prospero/docs/architecture.md)、[設定](moons/prospero/docs/configuration.md)、[稽核紀錄](moons/prospero/docs/audit-log.md)、[開發](moons/prospero/docs/development.md) |
| [Miranda](moons/miranda) | agent 與 core 之間的訊息轉送 | [架構](moons/miranda/docs/architecture.md)、[協定](moons/miranda/docs/protocol.md)、[開發](moons/miranda/docs/development.md) |
| [Oberon](moons/oberon) | 選用的 GitLab connector | [架構](moons/oberon/docs/architecture.md)、[協定](moons/oberon/docs/protocol.md)、[開發](moons/oberon/docs/development.md) |
| [Titania](moons/titania) | 選用的 WebUI | [架構](moons/titania/docs/architecture.md)、[協定](moons/titania/docs/protocol.md)、[開發](moons/titania/docs/development.md) |

## 授權

[Apache-2.0](LICENSE)
