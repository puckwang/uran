# 開發環境

編譯、測試、lint 都在容器內進行，主機只需要 Podman 或 Docker。CLI 用 [`core/compose.yml`](../core/compose.yml) 的 `dev` service，在 `core/` 執行。衛星見各自的 `moons/<name>/docs/development.md`。

以下以 `podman compose` 為例，換成 `docker compose` 相同。Podman 要以 docker-compose 為 compose provider ([設定方式](installation.md#準備容器引擎))。

## 常用指令

| 目的 | 指令 |
|---|---|
| 跑測試 | `podman compose run --rm dev` |
| 格式與 lint 檢查 | `podman compose run --rm dev sh -c "rustup component add rustfmt clippy && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings"` |
| 授權檢查 | `podman compose run --rm dev sh -c "cargo install --locked cargo-deny --version 0.20.2 && cargo deny check"` |
| 清除編譯快取 | `podman compose down -v` |

- dev 容器只唯讀掛載 `core/`、`moons/`、`runtime/`、`docs/` (內嵌給 agent 的使用文件) 與根目錄的 `deny.toml`、`rustfmt.toml`，看不到 `~/.uran`。
- dev 容器不在內嵌的 `runtime/compose.yml` 中。

## 測試

測試不需要容器引擎，也不碰真實的 `~/.uran`：`HOME`、`URAN_HOME` 指向暫存目錄。

- `core/src/` 單元測試：資料目錄、workspace 路徑、設定鍵與秘密檔的檢查
    - 衛星原始碼內嵌白名單、Containerfile 鎖定、留言清洗、Task List
    - 內建 `uran` Skill：附上的文件白名單 (`core/src/skill.rs` 的 `DOCS`，改檔名或新增使用文件時同步)、連結、誘餌檔的位置不外流
    - 控制通道的惡意請求
    - 使用者層級 Claude 設定、掛載點與容器內 managed 設定的檢查
    - Environment 的白名單與 Tool 權限、任務回合與核准
- `core/tests/sandbox.rs`：compose、Containerfile、白名單、managed-settings、managed MCP 的回歸測試
    - 安裝與檢查腳本的繞過案例 (含 `check-lsp.sh`、`install-code-tools.sh`)
    - 預設白名單、`agents` 網路、agent 與編輯容器的掛載
    - 稽核與 statusLine 的 hook，需要 jq、curl，沒有時略過；CI 設定 `URAN_REQUIRE_TOOL_TESTS=1`，缺少時失敗
- `core/tests/decoy_watch.rs`：誘餌檔 watcher 的繞過案例，需要 python3
    - symlink、硬連結與不合格請求的案例需要 root，不是 root 時略過；CI 另以 root 執行一次 (`URAN_REQUIRE_ROOT_TESTS=1` 時不略過)
- `core/tests/uran_map.rs`：`uran-map` 的輸出與繞過案例 (symlink、工作目錄、repo 設定的程式、檔名)，需要 git
- `core/tests/sinks.rs`：`uran-sinks` 的規則與輸出
    - 需要 ast-grep：`URAN_TEST_AST_GREP` 指向執行檔，沒有時略過
- `core/tests/cli.rs`：實際執行 binary：設定子指令、秘密不外洩、不合格名稱與 workspace 的拒絕
- `core/tests/protocol.rs`：整合測試 A 層

### 更新官方函式庫的清單

`uran-sinks` 略過的官方函式庫在 `runtime/agent/sinks/known-libraries.txt`。有新版本時重新產生：

```sh
bash core/known-libraries.sh > /tmp/known-libraries.txt && mv /tmp/known-libraries.txt runtime/agent/sinks/known-libraries.txt
```

- 只連 `registry.npmjs.org`，下載的套件比對 npm 公布的 sha512
- 列進去的檔案不會再列出任何位置：新增函式庫前，先確認它沒有發佈過惡意版本

### 整合測試

| 層 | 位置 | 需要 |
|---|---|---|
| A 跨程序協定 | `core/tests/protocol.rs` | 各衛星與假 GitLab、GitHub 的 binary，以環境變數指定，不需容器 |
| B 端到端 | `core/tests/e2e/run.sh` | Docker 或 `ENGINE=podman`、openssl、jq、curl |

A 層 core 以正式的控制通道接上真實的 `miranda control`、`oberon control`、`titania serve`、`umbriel serve` 與假 GitLab (miranda 以 `MIRANDA_APPROVAL_WAIT_SECS=0` 啟動：要核准的呼叫立即回 `pending_approval`；這個變數只能縮短等待)，驗證：

| 項目 | 內容 |
|---|---|
| MCP HTTP | 握手、tool 清單、claim、complete，移除的 `todo` 不是 tool |
| GitLab 任務 | 輪詢、trusted 篩選、去重 |
| checkout、clone | 不帶 token、只有 trusted 文字、路徑穿越被拒 |
| comment | 清洗，含 token 時拒絕 |
| push、create_mr | 預設分支、受保護的分支被拒 |
| | 別人 MR 的分支、改 CI、新登記的 repo 要核准，核准只用一次 |
| WebUI | 登入、CSRF、設定與白名單的拒絕、Secret 不回傳值、稽核 |
| HTTPS 轉送 | 經真實的 umbriel 連到 dev server、WebSocket、名稱的更換 |
| 對外網路經 manager | 真實的 `umbriel uplink`、`outlet` 與兩個 core 的分流：內容原樣往返、標明是哪一台、沒接上時關閉 |

B 層以 `uran start` 啟動所有容器，假 GitLab 以 TLS 放在 outbound 網路，驗證：

- agent 容器內以 MCP 完成 claim、checkout、comment、push、create_mr，改 CI 要核准。
- agent 連不到 GitLab、oberon、egress-oberon、audit 與外網，解析不到外部名稱。
- agent 只能經 egress 白名單連外，預設白名單不含 `github.com`。
- oberon 只能經 egress-oberon 連 GitLab，miranda 沒有對外路由。
- agent 以 HTTPS 連 Portia：http 被拒，讀不到 Portia 的私鑰。
- `/mirrors` 與使用者層級的 Claude 設定唯讀，mirror 的 config 不含 token，`~/.claude` 搬不走。
- 主機上修改設定後，`uran start` 重建容器並套用；掛載點被換成 symlink 時換回。

A 層的 oberon 以 feature `insecure-test-transport` 編譯，見 [oberon 開發](../moons/oberon/docs/development.md#跨程序與端到端測試)。B 層維持 https，只在 CI 把 `core/tests/e2e/oberon-ca/` 的測試 CA 加進 oberon image，並以 `core/tests/e2e/miranda-wait/` 讓 miranda 等核准的時間為 0 (同 A 層，否則核准步驟要等滿 10 分鐘)。

本機執行 A 層。沒有設定環境變數時 `cargo test` 略過 A 層並印出原因；CI 設定 `URAN_REQUIRE_PROTOCOL_TESTS=1`，缺少 binary 時失敗。

```sh
(cd moons/miranda && cargo build --locked) && (cd moons/titania && cargo build --locked) && (cd moons/umbriel && cargo build --locked)
(cd moons/oberon && cargo clippy --locked --all-targets --features insecure-test-transport -- -D warnings \
  && cargo build --locked --features insecure-test-transport --bin oberon --example fake_gitlab --example fake_github)
cd core && URAN_REQUIRE_PROTOCOL_TESTS=1 \
  URAN_TEST_MIRANDA_BIN=$PWD/../moons/miranda/target/debug/miranda \
  URAN_TEST_OBERON_BIN=$PWD/../moons/oberon/target/debug/oberon \
  URAN_TEST_FAKE_GITLAB_BIN=$PWD/../moons/oberon/target/debug/examples/fake_gitlab \
  URAN_TEST_FAKE_GITHUB_BIN=$PWD/../moons/oberon/target/debug/examples/fake_github \
  URAN_TEST_TITANIA_BIN=$PWD/../moons/titania/target/debug/titania \
  URAN_TEST_CRESSIDA_BIN=$PWD/../moons/cressida/target/debug/cressida \
  URAN_TEST_UMBRIEL_BIN=$PWD/../moons/umbriel/target/debug/umbriel \
  cargo test --locked --test protocol
```

資料庫的一主一備 (`core/tests/db_pair.rs`) 以兩個真的 PostgreSQL、兩個 network namespace 與真的 umbriel 走完複製、斷線、升級、切換與選一台，並確認錯誤的登入都被拒絕。同一個檔案另以一個 PostgreSQL 測試 Agent 建立的 database：權限、奇怪的名稱、備份與還原。需要 root、`ip` 與 `/usr/lib/postgresql`，缺少時略過；CI 設定 `URAN_REQUIRE_PG_TESTS=1`。

```sh
(cd moons/umbriel && cargo build --locked)
cd core && URAN_REQUIRE_PG_TESTS=1 URAN_TEST_UMBRIEL_BIN=$PWD/../moons/umbriel/target/debug/umbriel cargo test --locked --test db_pair
```

本機執行 B 層會以暫存的 `HOME` 重建並取代這台機器上 uran 的 image 與容器。先以 `uran down` 停止自己的 uran，並設定 `URAN_E2E_LOCAL=1`，沒有設定時 exit 2。CI 不需要設定。

```sh
(cd core && cargo build --release --locked) && URAN_E2E_LOCAL=1 bash core/tests/e2e/run.sh
```

## CI

一個 workflow 檢查全部元件。PR (目標 `master`) 與 push 到 `master` 時自動跑預設模式；也可在 Actions 頁面按 Run workflow 並選分支手動執行。只用 `pull_request` 觸發 (不用 `pull_request_target`)，fork 的 PR 拿不到 secrets，外部貢獻者的 PR 需先在 GitHub 核准才執行。

| 模式 | job | 時間 |
|---|---|---|
| 預設 | `check`、`sinks`、`licenses`、`third-party-licenses`、`web`、`web-e2e`、`protocol` | 每個 job 約 5 分鐘內 |
| 手動勾選 `full`，或 PR 加上 `ci:full` label | 另跑 image 建置、冒煙測試、e2e 與 macOS 測試 | 數分鐘到十幾分鐘 |

只在必要時跑 `full`，例如合併前、改了 compose 或 Containerfile。

| job | 內容 |
|---|---|
| `check` | 八個 crate 的 fmt、clippy、test，crate 清單見 [CLAUDE.md](../CLAUDE.md#commands) |
| `sinks` | 下載與 agent image 相同版本的 ast-grep，比對 SHA-256 後跑 `core/tests/sinks.rs` 與 oberon 的自動靜態掃描 |
| `licenses` | 八個 crate 的 cargo-deny，用根目錄 `deny.toml` |
| | cargo-deny 以 `cargo install --locked` 安裝，不用第三方 action |
| `third-party-licenses` | 確認 `core/about.toml` 的 `accepted` 與 `deny.toml` 相同，離線產生 `THIRD-PARTY-LICENSES` |
| `web` | WebUI 前端：在 digest 鎖定的 node image 內 `npm ci --ignore-scripts`、typecheck、vitest、build |
| `web-e2e` | WebUI 的 Playwright 測試，分 4 份平行跑；用 digest 鎖定的官方 image `mcr.microsoft.com/playwright`，升級 `@playwright/test` 時一起換 |
| `ariel` | image 建置與繞過測試 |
| `miranda`、`oberon` | 唯讀、無 capability 實際啟動 image：healthcheck、控制通道，oberon 另確認 git |
| `portia` | image 建置 |
| `cressida` | 唯讀、無 capability 實際啟動 image：healthcheck，並確認 image 內有 OSV-Scanner |
| `titania`、`umbriel` | 無網路、唯讀、無 capability 實際啟動 image：health、控制通道 |
| `prospero` | image 實際啟動的冒煙測試 |
| `protocol` | 整合測試 A 層 |
| `e2e` | 整合測試 B 層 |
| `macos` | core 在 macOS arm64 (`macos-15`，與釋出相同) 的 `cargo test --no-fail-fast`；檔案系統不分大小寫、BSD 工具等 macOS 專有的問題在合併前發現 |

## 試跑

```sh
cd core && cargo build --release --locked
/path/to/uran/core/target/release/uran agent
```

驗證防護，`docker` 換成 `podman` 相同：

```sh
docker exec uran-agent curl -sI https://api.anthropic.com | head -1          # 非 403
docker exec uran-agent curl -sI https://example.com                          # 403
docker exec uran-agent curl -sI https://github.com                           # 403，預設不在白名單
docker exec uran-agent curl -sI --noproxy '*' --max-time 5 https://github.com  # 失敗
docker exec uran-agent touch /etc/claude-code/CLAUDE.md                      # Read-only
docker exec uran-agent touch /home/agent/.claude/settings.json               # Read-only
docker exec uran-agent mv /home/agent/.claude /home/agent/x                 # Device or resource busy
uran status | grep 'claude settings'                                         # mounted read-only
docker exec uran-agent curl -s -H 'X-Uran-Agent: main' -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' http://miranda:8080/mcp   # tool 清單
```

## Release 的 binary

macOS arm64、Linux x86-64 與 arm64，各自在同架構的 runner 上原生建置，不做跨平台編譯。下載、驗證與安裝 binary 見 [installation.md](installation.md)。

- **GitHub Release**：手動執行 `.github/workflows/release.yml`，在各平台的 runner 上建置，步驟見[釋出版本](#釋出版本)
    - 以 `release.yml` 的 `RUST_VERSION` 建置，升級相依套件後要確認能建置；macOS 另執行 `cargo test` (Linux 的測試在 CI)
    - Linux 在 Ubuntu 22.04 建置，`core/check-linux.sh` 確認不需要比 2.35 新的 glibc，也不依賴 glibc 與 libgcc 以外的函式庫
    - 建置的 job 只有讀取權限，拿不到寫入 repo 與簽署 provenance 的 token
    - `THIRD-PARTY-LICENSES` 由另一個 runner 以 cargo-about 產生，授權不在 `deny.toml` 白名單內就失敗
    - 發佈的 job 比對 SHA-256 後建立 tag 與 Release，附 build provenance attestation
    - 最後由 `homebrew` job 更新 Homebrew formula，見 [Homebrew formula](#homebrew-formula)
    - 只有對 repo 有寫入權限的人能執行 workflow
- **自行建置**：`cd core && cargo build --release --locked`，產出 `core/target/release/uran`

### 釋出版本

在 `master` 上釋出，版本號遵循 Semantic Versioning。

- **1. 準備**：在功能分支把 `CHANGELOG.md` 的 `[Unreleased]` 移到新版本段落 `## [x.y.z] - 日期`
    - `core/Cargo.toml` 的 `version` 改成 `x.y.z`，`cargo build` 更新 `Cargo.lock`
- **2. 合併**：PR 加上 `ci:full` label (或手動執行並勾選 `full`)，PR 經 approve 後合併進 `master`
- **3. 釋出**：Actions 的 Release 按 Run workflow，分支選 `master`，輸入 `x.y.z`
    - 建置與測試成功後，workflow 在該 commit 建立 tag `vx.y.z` 與 GitHub Release
- **4. 確認**：Release 有 `uran-macos-arm64.tar.gz`、`uran-linux-x86-64.tar.gz`、`uran-linux-arm64.tar.gz` 與各自的 `.sha256`、`THIRD-PARTY-LICENSES` 與 release notes
    - `puckwang/homebrew-tap` 多一個更新 `Formula/uran.rb` 的 commit

release notes 不列功能 (太長)：只放該版本段落中的「升級注意」(沒有就省略)、指向該 tag 的 `CHANGELOG.md` 段落的連結，以及驗證 binary 的說明。

| 情況 | 結果 |
|---|---|
| 正式版不是從 `master` 執行，或測試版不是從 `feature/*` 執行 | Release 失敗 |
| 輸入的版本不是 `x.y.z` 或 `x.y.z-beta.N`，或與 `core/Cargo.toml` 不同 | Release 失敗 |
| tag `vx.y.z` 已存在且指向別的 commit | Release 失敗 |
| `CHANGELOG.md` 沒有這個版本的條目 | Release 失敗 |
| 這個版本的標題沒有日期 (`## [x.y.z] - yyyy-mm-dd`) | Release 失敗；連結的錨點要用日期 |
| 這個版本的條目有裸的 `@名稱` (不在反引號內) | Release 失敗，列出 `CHANGELOG.md` 的行號；`@名稱` 會 mention 該帳號並列進 Release 的 Contributors |
| 測試失敗 | Release 失敗，不建立 tag、不上傳任何檔案 |
| 建立 tag 或 Release 時中途失敗 | 一週內在該次執行按 Re-run failed jobs |
| | tag 已指向同一個 commit 就沿用，已有的 Release 會覆寫檔案與 notes |
| 自行推送 tag `v*` | 不會觸發釋出 |
| | 之後執行 Release 時，tag 不是指向該 commit 就失敗 |
| 更新 Homebrew formula 失敗 | Release 已完成；修好後在該次執行按 Re-run failed jobs |
| formula 已是同版或更新的版本 (例如重跑舊版本的釋出) | 不改 formula，避免 brew 降版 |
| repo 為私有 | 不更新 formula (brew 下載不到私有 Release 的檔案) |

### 測試版

合併前要給人試用時，從功能分支釋出 `x.y.z-beta.N`，`x.y.z` 是下一個正式版。

- **1. 準備**：從要試的分支另開 `feature/<名稱>`，`core/Cargo.toml` 的 `version` 改成 `x.y.z-beta.N`。版本號不合併進 `master`，`CHANGELOG.md` 留在 `[Unreleased]`
- **2. 釋出**：Actions 的 Release 選那個分支，輸入 `x.y.z-beta.N`。結果是 GitHub 的 prerelease，不會成為 latest，正式版的新版提醒與 `brew upgrade uran` 都拿不到
- **3. Homebrew**：workflow 不更新 formula，要自己改 tap repo 的 `Formula/uran-beta.rb` 的 `version` 與 `sha256`
- 測試版發出後，已在其中的遷移不再修改，只能新增，否則試用的資料升不上正式版
- 測試版不提醒新版：`-beta.N` 不當成可比較的版本

### Homebrew formula

formula 是 [puckwang/homebrew-tap](https://github.com/puckwang/homebrew-tap) 的 `Formula/uran.rb`，repo 名稱設在 `release.yml` 的 `HOMEBREW_TAP`。

- release workflow 的 `homebrew` job 只改 formula 的 `url`、`version`、`sha256` 三行，直接推送到 tap repo 的預設分支。那個分支不能要求 PR，否則推送會被拒絕
- 其他內容 (說明、相依、`test`) 在 tap repo 修改
- job 不 checkout 本 repo，不執行 repo 或相依套件的程式，也沒有 `GITHUB_TOKEN` 的權限
- 推送用 tap repo 的 deploy key (可寫入)，私鑰是本 repo `homebrew` environment 的 secret `HOMEBREW_TAP_DEPLOY_KEY`，environment 只允許 `master`
- 根目錄的 `tap_migrations.json` 給以舊 tap (本 repo) 安裝的電腦：`brew update` 時 Homebrew 會列出換到新 tap 的指令
