# moons/oberon Development Guidelines

## 開始工作前必讀

1. 本文件與根目錄 `CLAUDE.md` 的所有規則 (溝通、品質、依賴、CI、Git、優先順序以根目錄為準)，違反規則的 PR 不得合併。
2. `docs/`：架構、協定與開發環境文件；修改程式前先讀 `architecture.md` 的信任邊界。

## Active Technologies

- Rust 2024 edition (MSRV 1.89)
- tokio 1、reqwest 0.12 (rustls)、serde、serde_json、sha2；測試用 wiremock、tempfile
- runtime image 為 Alpine (git、CA 憑證，以及靜態掃描用的 bash、jq、GNU 工具與 ast-grep)，以 digest 鎖定；ast-grep 的版本同 `runtime/compose.yml` 的 `AST_GREP_VERSION`，SHA-256 在 `Containerfile`

## Project Structure

- `src/`：原始碼資料夾
    - `main.rs`：`serve` (容器主程序：控制 socket、輪詢)、`serve-github` (oberon-github 的主程序)、`control` (core 以 `exec -i` 執行)、`health`、`github-fetch` (一次性子指令)
    - `lib.rs`：常數、agent 名稱檢查、字元清除
    - `config.rs`：core 交付的設定 (`init`) 與驗證
    - `control.rs`：與 core 的控制通道 (請求、回覆、事件、確認)
    - `rest.rs`：REST 共用的部分 (不跟隨 redirect、限流與重試、回應大小、呼叫紀錄)
    - `gitlab.rs`：GitLab REST API
    - `host.rs`：GitLab 與 GitHub 對 clone、push、submodule 的差異 (trait `RepoHost`)
    - `github_app.rs`：GitHub App 的 REST API 與 installation token；`github_control.rs`：`serve-github` 的 op；`github_ci.rs`：GitHub Actions 設定檔的判斷
    - `poll.rs`：從 To-Do 挑出任務 (範圍、觸發者與建立者、權限、時間)
    - `checkout.rs`：agent 的 repo (路徑、從 mirror 建立、已存在的判斷)、`CONTEXT.md` (只放 trusted 的文字)、`CONTEXT-untrusted.md`、移除 repo 內的 Claude 設定
    - `mirror.rs`：專案的 bare mirror (`/mirrors/<id>.git`：建立、不 gc、每個 mirror 一個 lock、拒絕不是 oberon 建立的)
    - `dirfd.rs`：不跟隨 symlink 的目錄 handle (寫入 workspace 時逐層以 `O_NOFOLLOW` 開啟，之後相對於 fd 操作)
    - `push.rs`：從 agent 的 repo 安全地取出分支並推送 (分支、fast-forward、上限、秘密、CI 檢查)
    - `sinks.rs`：自動靜態掃描 (變更的檔案寫到暫存目錄，另一個程序執行 `uran-sinks`，驗證結果)
    - `git.rs`：隔離的 git 指令 (不讀設定、不執行 hook 與 filter、只允許 https)
    - `github.rs`：`github-fetch` (依 commit SHA 取得 github.com 公開 repo 的子目錄，只寫出一般檔案、檢查路徑與上限)
    - `files.rs`：以 git 讀出一個 commit 底下的檔案 (加入 GitLab 的 skill、plugin；partial clone，不經 mirror)
    - `redact.rs`：給 agent 的 diff、程式碼、測試輸出、job log 的憑證遮蔽 (位置與類別)；`joblog.rs`：job log 的一段 (去掉控制碼、Runner 時間戳記)；`pipelines.rs`：agent 讀得到的 pipeline 與 job、重跑與觸發的檢查
    - `time.rs`：RFC 3339
- `tests/`：整合測試 (wiremock 模擬 GitLab、假的 GitHub、本機 git 上游)；`image-scan.sh` 在執行中的容器確認靜態掃描 (CI 的 `oberon` job)
- `examples/fake_gitlab.rs`、`fake_github.rs`：跨程序與端到端測試用的假 GitLab、GitHub (不進正式 image)；`Cargo.toml` 的 feature `insecure-test-transport` 只給測試 (預設關閉)
- `docs/`：文件資料夾
- `Containerfile`、`compose.yml`：image 建置與容器化開發環境

## Commands

在本目錄執行，與 CI (根目錄 `.github/workflows/ci.yml`) 相同：

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check
# 跨程序測試用的 build (root 的 protocol job)
cargo clippy --locked --all-targets --features insecure-test-transport -- -D warnings
cargo build --locked --features insecure-test-transport --bin oberon --example fake_gitlab --example fake_github
```

主機沒有 Rust 工具鏈時，改用容器 (`podman compose` 與 `docker compose` 可互換)：

```sh
podman compose --profile dev run --rm dev
```

## Rules

### 架構

- 只負責與 GitLab、GitHub 往來：輪詢、clone、push、留言。任務狀態、權限與留言清洗一律在 core，不在此實作。
- `serve-github` (oberon-github 容器) 與 `serve` 各自一個容器：不共用網路、mirror 與憑證。App 的私鑰不進容器，core 每個請求附 JWT；JWT 與 installation token 請求結束即丟棄。
- 例外：`github-fetch` (同一個 image 的一次性子指令，`uran claude add github:…` 時由 core 以 `compose run --rm github-fetch` 執行)：依 commit SHA (分支、tag 先以 `git ls-remote` 解析) 取得 github.com 公開 repo 的子目錄，不持有任何 token、不掛 workspace 與 mirror，只寫輸出目錄；內容的檢查與確認在 core。
- 不開任何 port、不與 agent 或 miranda 相連；只經 egress-oberon 連設定的 GitLab host (oberon-github 只經 egress-github 連 `github.com`、`api.github.com`；github-fetch 只經 egress-github-fetch 連 `github.com`)。
- bot token 只在記憶體中 (core 在 `init` 交付)：不寫檔、不放環境變數、不寫 log、不出現在錯誤訊息。
- 新增 GitLab 操作：更新 `src/control.rs` 的 op 與參數檢查、core 的對應處理 (`core/src/commands/oberon.rs`、`daemon.rs`)、`docs/protocol.md`，並加入測試。

### 安全

- 程式只能連線到經過核准的端點：使用者設定的 `gitlab.url`；`serve-github` 只連 `github.com`、`api.github.com`；`github-fetch` 只連 `github.com`。
- 修改控制通道 (行長度、格式)、GitLab 與 GitHub 請求 (網址、redirect、認證、token 的 repo 與權限)、clone (git 參數、目的地路徑、symlink)、`CONTEXT.md`、`github.rs` (spec 解析、寫出的路徑、上限)、`Containerfile` 時，必須附上繞過攻擊的測試案例 (例如路徑穿越、symlink、redirect、其他協定、偽造的結尾標記、token 外洩、超過上限、未知欄位)，證明修改後仍無法繞過。
- 修改 `push.rs` (agent repo 的讀取、分支與內容檢查) 時，另需附上惡意 agent repo 的測試 (`.git/config` 的 fsmonitor、hooksPath、packObjectsHook、alternates、gitfile、symlink)。
- `insecure-test-transport` feature 只能用於測試：正式 image 的 `Containerfile` 不可啟用，也不可加入預設 feature。
- 不可削弱 schema 檢查 (`deny_unknown_fields`)、範圍與 trigger_users、trusted_users 的檢查、https 限制、不跟隨 redirect、git 的隔離設定、push 的分支與 CI 限制、非 root、唯讀根檔案系統；任何放寬行為都需在 PR「待核准」段落列出。
