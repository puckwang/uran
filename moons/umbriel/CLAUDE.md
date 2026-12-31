# moons/umbriel Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. `docs/`：架構、協定與開發環境文件；修改程式前先讀 `architecture.md` 的信任邊界。

## Active Technologies

- Rust 2024 edition (MSRV 1.89)
- hyper 1 (http1)、hyper-util、tokio 1、tokio-rustls (ring)、serde、serde_json

## Project Structure

- `src/`：原始碼資料夾
    - `main.rs`：`serve` (容器主程序)、`control`、`pipe`、`attach` (core 以 `exec -i` 執行)、`health`、`relay` (資料庫的轉接)、`uplink` 與 `outlet` (其他主機的對外網路)
    - `lib.rs`：socket 的路徑
    - `server.rs`：三個 unix socket、TLS、連線上限與逾時
    - `control.rs`：與 core 的控制通道、名稱與 Host 的比對、等待接入的連線
    - `proxy.rs`：轉送請求、改寫 header、重複使用連線、WebSocket
    - `page.rs`：錯誤頁
    - `outbound.rs`：其他主機的對外網路 (`uplink`、`outlet`)；`mux.rs`：它的分流，frame 的格式與 `core/src/commands/host_forward.rs` 相同
    - `relay.rs`：資料庫的轉接：接受 agent 的連線，接到 core 接進來的主庫或這台的備庫
- `tests/`：整合測試 (假的 core 與 dev server)；`fixtures/` 為只給測試用的憑證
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

- 只負責解開 TLS、比對 Host、轉送 HTTP。名稱、權限與目的地一律由 core 決定，不在此實作。
- `relay` 不看也不改 PostgreSQL 的內容；接到哪裡由 core 決定。改它的控制通道時，同步更新 `core/src/commands/db_pair.rs`。
- `uplink`、`outlet` 不解析內容。改 `mux.rs` 的 frame、上限或編號時，同步更新 `core/src/commands/host_forward.rs`、`core/src/uplink.rs`、`docs/protocol.md` 與 `core/tests/protocol.rs`。
- 不改寫 dev server 的內容，不記錄流量。
- 名稱的規則與 `moons/titania/proto` 的 `HttpsName`、`moons/miranda` 的 `https_name_ok` 相同，一起改。
- 改控制通道時，同步更新 core 的 `core/src/commands/https_forward.rs`、`docs/protocol.md` 與 `core/tests/protocol.rs`。

### 安全

- `relay`、`outlet` 以外的程式沒有任何對外連線，不可加入。`outlet` 只連 `egress-hosts:5140`，第一行一定是 core 給的編號。`relay` 只連 `127.0.0.1:5432` (同一個 network namespace 的備庫)，不可連其他位址。流量來自瀏覽器與 agent 的 dev server，兩邊都不可信。
- 修改 Host 的比對、請求形式的檢查、header 的改寫、WebSocket、控制通道、`Containerfile` 時，必須附上繞過攻擊的測試案例 (例如偽造與重複的 Host、絕對網址、request smuggling、超過上限、未知欄位)，證明修改後仍無法繞過。
- 不可削弱 Host 的完全比對、TLS 1.3、大小與連線上限、非 root、唯讀根檔案系統、沒有網路 (`relay` 為只有 db 的 network namespace，`uplink`、`outlet` 為 internal network)；任何放寬行為都需在 PR「待核准」段落列出。
