<p align="center"><img src="docs/assets/uran-logo.svg" width="160" alt="uran logo"></p>

# uran

給 AI agent 的沙箱：`uran start` 啟動整個系統，`uran agent` 就在隔離的容器內開一個 Claude Code session。

> 名稱取自天王星 (Ouranos)；周邊服務以其衛星命名：[Ariel](moons/ariel) (egress)、[Portia](moons/portia) (套件)、[Prospero](moons/prospero) (稽核)、[Miranda](moons/miranda) (agent 與 core 之間的訊息轉送)、[Oberon](moons/oberon) (GitLab connector，選用)。

```
uran CLI + core daemon (主機，Task List)
 └─ 容器引擎 (Podman 或 Docker)
    ├─ uran-agent ── agent-net (internal)：多個 session，各自的資料夾 <workspace>/<agent>
    ├─ miranda ◀─MCP─ agent；core 以 exec 連入 (Task List)
    ├─ oberon ── oberon-net ─▶ egress-oberon ─▶ GitLab (選用；MR review、Issue 回覆寫入 Task List)
    ├─ egress ────▶ 白名單網站
    ├─ portia ────▶ npm、NuGet、PyPI
    └─ audit、telemetry ◀ 稽核
```

## 使用

```sh
# 從 GitHub Release 下載 uran-macos-arm64.tar.gz 並驗證 (見 docs/development.md)，或在 macOS VM 內 cargo build --release --locked
uran secret set anthropic-api-key    # 或在容器內 /login
uran start                           # 第一次會建置 image (數分鐘)，再啟動所有容器
uran agent                           # agent「main」，工作目錄 ~/uran-workspace/main (workspace 可設定)
uran agent reviewer                  # 另一個 agent (同一個容器、不同 session)
uran task add "整理 README" < note.md  # Task List：agent 以 MCP 取得並完成
uran network allow example.com       # 允許網站 (預設只有 api.anthropic.com、platform.claude.com)
uran network allow github.com        # agent 要用 GitHub 時，另需 uran secret set github
uran package allow npm react         # 允許套件
uran audit --since week              # 稽核報表
```

| 指令 | 用途 |
|---|---|
| `start`、`down`、`agent`、`status`、`audit`、`logs` | 執行與狀態 |
| `task` | Task List |
| `network`、`package` | 網站與套件白名單 |
| `secret`、`config`、`db` | 設定 |

設定與秘密在 `~/.uran`；agent 的工作區預設在 `~/uran-workspace` (`uran config set workspace` 可改)。

| 目錄 | 內容 |
|---|---|
| `core/` | uran CLI (Rust) |
| `moons/` | 衛星：Ariel、Portia、Prospero、Miranda、Oberon |
| `runtime/` | 內嵌在 binary 的 compose、agent image、設定 |
| `docs/` | 文件 |

## 文件

| 文件 | 內容 |
|---|---|
| [CLI](docs/cli.md) | 指令 |
| [設定](docs/configuration.md) | 資料目錄、設定、秘密 |
| [架構](docs/architecture.md) | 全貌圖、信任邊界 |
| [開發](docs/development.md) | 編譯與測試 |
| [Roadmap](docs/roadmap.md) | 尚未實作的項目 |

## 授權

[Apache-2.0](LICENSE)
