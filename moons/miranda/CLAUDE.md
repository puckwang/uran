# moons/miranda Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. `docs/`：架構、協定與開發環境文件；修改程式前先讀 `architecture.md` 的信任邊界。

## Active Technologies

- Rust 2024 edition (MSRV 1.89)
- axum 0.8、tokio 1、serde、serde_json

## Project Structure

- `src/`：原始碼資料夾
    - `main.rs`：`serve` (容器主程序)、`control` (core 以 `exec -i` 執行)、`health`
    - `lib.rs`：常數與 agent 名稱檢查
    - `server.rs`：HTTP 入口 (`POST /mcp`、`GET /healthz`) 與 header 檢查
    - `conn.rs`：連線數上限與逾時 (`moons/portia` 有同樣的一份，兩份一起改)
    - `mcp.rs`：MCP (JSON-RPC 2.0) 與 tool 參數檢查
    - `relay.rs`：與 core 的控制通道 (一行一個 JSON)
- `tests/`：整合測試 (實際啟動 HTTP server 與假的 core)
- `docs/`：文件資料夾
- `Containerfile`、`compose.yml`：image 建置與容器化開發環境

## Commands

在本目錄執行，與 CI (根目錄 `.github/workflows/ci.yml`) 相同：

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check
```

主機沒有 Rust 工具鏈時，改用容器 (`podman compose` 與 `docker compose` 可互換)：

```sh
podman compose --profile dev run --rm dev
```

## Rules

### 架構

- 只負責傳輸：轉送、格式與大小檢查。任務狀態、權限與決定一律在 core，不在此實作。
- 不持有任何秘密、不連外；只在 internal 的 agent network 上。
- 新增 tool：更新 `src/mcp.rs` 的 `tools()` 與參數檢查、core 的對應處理 (`core/src/daemon.rs`)、`docs/protocol.md`，並在 `src/mcp.rs` 與 `tests/server.rs` 加入案例。

### 安全

- 程式只能連線到經過核准的端點；miranda 沒有任何對外連線。
- 修改 HTTP 入口 (header、body 上限、content-type、Origin)、tool 參數檢查、控制通道 (行長度、格式)、`Containerfile` 時，必須附上繞過攻擊的測試案例 (例如偽造 header、重複 header、編碼變形、超過上限、型別混淆、未知欄位)，證明修改後仍無法繞過。
- 不可削弱 schema 檢查 (`deny_unknown_fields`)、大小上限、非 root、唯讀根檔案系統；任何放寬行為都需在 PR「待核准」段落列出。
