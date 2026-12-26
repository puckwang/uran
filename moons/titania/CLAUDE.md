# moons/titania Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. 行為規格是根目錄的 `docs/web/README.md`；本目錄的 `docs/`：架構、協定與開發環境。修改程式前先讀 `docs/architecture.md` 的信任邊界。

## Active Technologies

- Rust 2024 edition (MSRV 1.89)
- axum 0.8 (Body)、hyper 1 + hyper-util (HTTP/1.1)、tokio 1、tokio-rustls 0.26 (ring)、serde、serde_json、sha2 (SRI)、argon2 0.6 (只驗證密碼)、getrandom 0.2
- `proto/` (`uran-web-proto`)：與 core 共用的驗證規則與控制通道訊息
- `web/`：前端 (React + Vite，另有規則與測試)

## Project Structure

- `src/`：原始碼資料夾
    - `main.rs`：`serve` (容器主程序)、`control` (core 以 `exec -i` 執行)、`pipe` (每條瀏覽器連線)、`health`
    - `server.rs`：控制 socket、TLS 與 HTTP/1.1 連線、連線上限
    - `api.rs`：請求檢查的順序與前端 API
    - `routes.rs`：路徑與 method 白名單、body 上限
    - `checks.rs`：Host、Sec-Fetch-Site、Origin、Content-Type、查詢字串
    - `session.rs`：session、cookie、登入失敗退避
    - `security.rs`：安全 header (CSP 等)
    - `page.rs`：前端靜態檔、index.html 的 nonce 與 SRI
    - `artifact.rs`：Artifact 專用網域的固定檔案與 header (`docs/web/artifacts.md`「隔離」)
    - `control.rs`：與 core 的控制通道 (init、請求與回覆、排隊)
    - `stream.rs`：即時更新 (SSE 串流、所有分頁共用的抓取)
    - `base64.rs`、`random.rs`
- `tests/`：整合測試 (`server.rs` 啟動伺服器與假的 core；`cli.rs` 執行 binary)；`fixtures/` 為測試用的 CA、憑證與前端檔案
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

- 只負責 HTTPS、登入、session、CSRF、header、靜態檔與前端 API (彙整、分頁、格式檢查)；資料與操作一律經控制通道請 core 執行 op，不碰主機上的資料。
- 驗證規則放在 `proto/`，titania 與 core 共用；不在 `src/` 重寫規則。
- 回給前端的 JSON 以 struct 序列化 (固定結構)，不轉送 core 的整包結果；core 的錯誤訊息先限制長度並換掉隱藏字元。
- 新增 API：更新 `src/routes.rs` 的白名單與 body 上限、`src/api.rs`、`docs/protocol.md`、根目錄 `docs/web/README.md`，並在 `tests/server.rs` 加入案例；需要新的 op 時同時修改 `proto/` 與 core。
- 改畫面或文字時，依根目錄 `docs/web/design.md` 的規範設計，並走完它的流程。
- 前端的說明文字一律放在說明 icon (`InfoTip` 的 ⓘ、`Tip` 的 `i` 或 `!`，hover 或 focus 顯示)，不在頁面、表單、對話框或空狀態寫說明段落；確認對話框列出的後果 (`facts`) 不算說明。
    - 例外：設定選到會降低防護的值時，後果直接顯示在欄位下方 (`docs/web/design.md` 的 B5)。
    - 例外：條款風險 (以 Claude 訂閱執行他人的請求) 的提示要一直看得到，以 `Callout` (同 GitHub 的 alert：說明、注意、警告) 顯示在頁面上。

### 安全

- 不持有秘密以外的資料：只在記憶體保存密碼雜湊、TLS 私鑰與 session；不寫入任何檔案 (控制 socket 除外)。
- 不連外 (`network_mode: none`)；HTTPS 只在容器內的 loopback，由 core 經 `exec` 轉送。
- 修改請求檢查 (Host、Sec-Fetch-Site、Origin、CSRF、Content-Type、body 上限)、安全 header、cookie、session、登入退避、靜態檔、控制通道、`Containerfile` 時，必須附上繞過攻擊的測試案例 (例如大小寫、尾點、重複 header、編碼變形、路徑穿越、型別混淆、未知欄位、重複的 key)，證明修改後仍無法繞過。
- 比對一律位元組完全相等，不做正規化；預設拒絕 (fail closed)。
- 不可削弱 CSP、安全 header、cookie 屬性、CSRF、op 白名單、非 root 與唯讀根檔案系統；任何放寬行為都需在 PR「待核准」段落列出。
