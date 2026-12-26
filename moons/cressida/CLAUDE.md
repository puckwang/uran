# moons/cressida Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. `docs/`：架構與協定；修改程式前先讀 `architecture.md` 的安全設計。

## Active Technologies

- Rust 2024 edition (MSRV 1.89)；reqwest (rustls)、serde、tokio、toml；測試用 tempfile、wiremock
- OSV-Scanner 2.3.8 (Alpine 3.24 的 `osv-scanner` 套件)，base image 以 digest 鎖定

## Project Structure

- `src/`
    - `main.rs`：子指令 `serve`、`scan`、`info`、`health`
    - `scan.rs`：比較新舊 lockfile；`info.rs`：一個套件的資料
    - `lockfile.rs`：認得的檔案、來源、hash、相依關係；`license.rs`：授權的分類
    - `lookup.rs`：registry 與 deps.dev；`db.rs`：漏洞資料的下載；`scanner.rs`：執行 OSV-Scanner
- `tests/`：`lockfile.rs` (各種格式)、`scan.rs` (假的 registry 與 OSV-Scanner)、`image.sh` (實際啟動 image)
- `docs/`：文件資料夾
- `Containerfile`、`compose.yml`：image 與容器化的開發環境

## Commands

在本目錄執行，與 CI (根目錄 `.github/workflows/ci.yml`) 相同：

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check
podman build -f Containerfile -t cressida:ci . && sh tests/image.sh podman cressida:ci
```

## Rules

- 只陳述查到的事實；要不要提醒、核准或擋下由 core 依設定決定。
- 已核准端點：`osv-vulnerabilities.storage.googleapis.com`、`api.deps.dev`、`registry.npmjs.org`、`pypi.org`、`api.nuget.org`。改動時同步 `runtime/config/allowlist-cressida.txt` 與文件，新的端點需申請。
- 輸入與查到的資料都不可信。修改 `lockfile.rs`、`lookup.rs` 時，必須附上繞過攻擊的測試案例 (例如路徑穿越、編碼變形、指到別的套件、redirect)。
- 沒有檢查到的一律標明原因，不當成沒有問題。更新 OSV-Scanner 時，以實際的 image 確認四個生態系都掃得出來。
- 協定有變更時，同步更新 `docs/protocol.md` 與 `core/src/sca.rs`。
