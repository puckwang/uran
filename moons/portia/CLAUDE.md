# moons/portia Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. `docs/`：架構、設定、稽核紀錄、部署與開發環境文件；修改程式前先讀 `architecture.md` 的請求流程與安全設計。

## Active Technologies

- Rust 2024 edition (MSRV 1.89)
- axum 0.8、tokio 1、reqwest 0.12 (rustls)
- serde、toml、tracing
- wiremock 0.6 (整合測試)

## Project Structure

- `src/`：原始碼資料夾
    - `main.rs`：讀設定、啟動 server、停止 (有期限)、`health`；`latest.rs`：`portia latest` (Claude Code 可安裝的最新版本)
    - `config.rs`：TOML 設定
    - `proxy.rs`：共通轉發流程、路由、網址改寫、host 轉發
    - `conn.rs`：連線數上限與逾時 (`moons/miranda` 有同樣的一份，兩份一起改)；`tls.rs`：HTTPS
    - `slots.rs`：整份讀入記憶體的 metadata 的名額
    - `policy.rs`：白名單與 `*` 比對
    - `audit.rs`：稽核紀錄寫入 stdout 與每日檔案
    - `adapters/`：`Adapter` trait、`Hosts`，以及 npm、NuGet、PyPI 的協定細節
    - `upstream.rs`：多個上游 (`upstreams`)：範圍、憑證、CA、NuGet service index 的資源
- `tests/`：整合測試 (wiremock 模擬上游；`upstreams.rs` 為多個上游，`registry_hosts.rs` 為依 `Host` 找上游，`common/` 為共用的 proxy 啟動)
- `config/`：設定檔範例 (`portia.example.toml`) 與開發用設定 (`portia.dev.toml`)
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
podman compose run --rm dev
podman compose run --rm dev sh -c "rustup component add rustfmt clippy && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings"
```

## Rules

### 架構

- 新增生態系步驟
    - 在 `src/adapters/<ecosystem>.rs` 實作 `Adapter`。
    - 新增 `Ecosystem` 並在 `proxy::Entry::new` 註冊。
    - 在 `src/config.rs` 新增設定欄位，並更新 `config/portia.example.toml` 與 `config/portia.dev.toml`。
    - 更新 `docs/architecture.md` 與 `docs/configuration.md`。
    - 在 `tests/proxy.rs` 新增整合測試。
- 設定欄位或稽核欄位有變更時，同步更新 `docs/configuration.md` 或 `docs/audit-log.md`。

### 安全

- 程式只能連線到經過核准的端點，新的端點需申請。
- 不可包含惡意程式、洩漏資料的程式，或嘗試存取本目錄以外資料的程式。
- 已核准端點：`registry.npmjs.org`、`api.nuget.org`、`pypi.org`、`files.pythonhosted.org`，以及使用者在設定檔指定的 upstream、`hosts` 與 `upstreams` (私有 registry，可在區域網路)。
- 修改 `src/policy.rs`、`src/adapters/`、`src/proxy.rs` (路由、網址改寫、host 轉發)、`src/upstream.rs` (上游的範圍、憑證、順序) 時，必須附上繞過攻擊的測試案例 (例如編碼變形、大小寫、路徑穿越、redirect)，證明修改後仍無法繞過。
- 不可削弱白名單、稽核紀錄、網址改寫、`hosts` 限制、不跟隨 redirect、上游的憑證範圍與只在 404 (或設了 `public_redirect = "next"` 時 redirect 到公有 registry 的同一個套件) 才往下查的順序；任何放寬行為都需在 PR「待核准」段落列出。
