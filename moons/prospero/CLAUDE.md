# moons/prospero Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. `docs/`：架構、設定、稽核紀錄與開發環境文件；修改設定或程式前先讀 `architecture.md` 的資料流與安全設計。

## Active Technologies

- OpenTelemetry Collector contrib (官方 image，以 digest 鎖定)
- Rust 2024 edition (MSRV 1.89)；serde_json，測試用 tempfile
- Podman 或 Docker compose；冒煙測試使用 `busybox:1.36` 與 POSIX sh

## Project Structure

- `src/`：報表程式 `prospero`
    - `main.rs`：`report`、`records`、`health` 子指令；`lib.rs`：模組 (供整合測試呼叫)
    - `source.rs`：OTLP JSON、Squid access log、Portia JSONL 解析
    - `report.rs`：讀檔、區間篩選、彙總、Markdown 與 JSON 輸出
    - `records.rs`：`records` 子指令 (WebUI 稽核頁的逐筆紀錄：參數檢查、篩選、分頁、JSON 輸出，不含 prompt)
    - `time.rs`：日期換算、時區位移、查詢區間
- `config/`：collector 設定 (`egress.yaml`：Squid TCP log；`telemetry.yaml`：Claude Code OTLP)
- `tests/`：整合測試 (`report.rs`、`records.rs`) 與冒煙測試 (`smoke.sh`、`smoke/`)
- `docs/`：文件資料夾
- `Containerfile`、`compose.yml`：image 與開發、冒煙測試環境

## Commands

在本目錄執行，與 CI (根目錄 `.github/workflows/ci.yml`) 相同 (`podman compose` 與 `docker compose` 可互換)：

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check
podman compose build egress && sh tests/smoke.sh
```

主機沒有 Rust 工具鏈時，改用容器：

```sh
podman compose --profile dev run --rm dev
```

## Rules

### 架構

- 只負責稽核：接收、保存、報表。過濾與放行屬於 Ariel 與 Portia，不在此重複實作。
- 接收端分開：Squid log 接收端 (`egress.yaml`) 只接 egress 所在的 network；Claude Code OTLP 接收端 (`telemetry.yaml`) 才接 agent 的 network，agent 不可偽造網站紀錄。
- 稽核 volume 只掛給 collector (讀寫) 與報表 (唯讀)，不可掛給 agent。
- 報表輸出到主機終端機前必須清除控制字元；只記錄 host，不輸出網址路徑與 query。
- 新增來源或報表欄位：更新 `src/source.rs`、`src/report.rs`、`docs/audit-log.md`，並在 `tests/report.rs` 加入案例。
- 設定或掛載點有變更時，同步更新 `docs/configuration.md`。

### 安全

- 程式只能連線到經過核准的端點，新的端點需申請。collector 與報表都不對外連線。
- 不可包含惡意程式、洩漏資料的程式，或嘗試存取本目錄以外資料的程式。
- 修改 `config/`、`Containerfile`、`compose.yml` 的 network 與掛載、`src/source.rs`、`src/report.rs` 時，必須附上繞過攻擊的測試案例 (例如偽造紀錄、終端機控制字元、格式錯誤、路徑穿越、symlink)，證明修改後仍無法繞過。
- 不可削弱接收端分離、稽核 volume 的掛載限制、非 root 與 capability 限制、報表的控制字元清除；任何放寬行為都需在 PR「待核准」段落列出。
