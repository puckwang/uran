# 開發環境

編譯、測試、lint 都在容器內進行，主機只需要 Podman 或 Docker。CLI 用 [`core/compose.yml`](../core/compose.yml) 的 `dev` service，在 `core/` 執行。衛星見各自的 `moons/<name>/docs/development.md`。

以下以 `podman compose` 為例，換成 `docker compose` 相同。Podman 要以 docker-compose 為 compose provider ([設定方式](cli.md#podman))。

## 常用指令

| 目的 | 指令 |
|---|---|
| 跑測試 | `podman compose run --rm dev` |
| 格式與 lint 檢查 | `podman compose run --rm dev sh -c "rustup component add rustfmt clippy && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings"` |
| 授權檢查 | `podman compose run --rm dev sh -c "cargo install --locked cargo-deny --version 0.20.2 && cargo deny check"` |
| 清除編譯快取 | `podman compose down -v` |

- dev 容器只唯讀掛載 `core/`、`moons/`、`runtime/` 與根目錄的 `deny.toml`、`rustfmt.toml`，看不到 `~/.uran`。
- 它不在內嵌的 `runtime/compose.yml` 中。
- `cargo fmt` 請用 `--check`。

## 測試

測試不需要容器引擎，也不碰真實的 `~/.uran`：`HOME`、`URAN_HOME` 指向暫存目錄。

| 測試 | 內容 |
|---|---|
| `core/src/` 單元測試 | 資料目錄權限 |
| | workspace 路徑：symlink 與 symlink 上層、`..`、與 `~/.uran` 重疊含大小寫變形、系統目錄、`$HOME` 與其上層、不存在的上層、掛載參數字元 |
| | workspace 改變時的 stamp 與 compose 變數 |
| | agent 名稱、白名單輸入、設定鍵、秘密檔 |
| | 衛星原始碼內嵌白名單與殘留檔清除 |
| | Containerfile 鎖定、留言清洗、Task List 狀態轉換 |
| | 控制通道的惡意請求：別人的任務、重複 claim、未知欄位、超長行 |
| | 使用者層級 Claude 設定：symlink、硬連結、FIFO、大小、深度、個數、格式 |
| | 同上：整個取代與中斷後復原、路徑穿越的檔名 |
| | 掛載點被換成 symlink 時換回：指向 managed-settings、`..`、主機目錄，連結目標不動 |
| | 舊版狀態目錄的搬移，symlink 不搬 |
| | mountinfo 的掛載配置：缺少、重複、落在上層或 `/etc/claude-code`、讀寫方式、`ro` 前綴、來源已刪除 |
| | 容器內的 managed 設定：讀不到、截斷、內容不同；單檔掛載的設定重寫時 inode 不變，symlink、硬連結、目錄拒絕覆寫 |
| | 編輯容器的 managed 設定與高風險變更的判斷 |
| | Agent 的 Tool 權限與 Environment 的 CLAUDE.md：欄位限制、symlink |
| | Environment 的 egress `access.conf` 與 portia `[[clients]]`：每個固定 IP 只對應自己的白名單，動態位址用全域 |
| | managed-settings 的 git 規則依設定放到 deny、ask 或移除 |
| | Auto 的分派與提示、claim 與轉移的核准、hook 用量的上限 |
| `core/tests/sandbox.rs` | 回歸測試：compose、Containerfile、白名單、managed-settings、managed MCP |
| | Containerfile：只有 Claude Code、Playwright 可為 `latest`，npm 安裝不執行 lifecycle script |
| | `install-claude-native.sh` 的繞過案例 |
| | `check-versions.sh` 的繞過案例：換行、空白、shell 字元、大小寫、範圍、tag |
| | `check-apt-packages.sh` 的繞過案例：選項、版本、架構、路徑、shell 字元、換行、大小寫、長度、個數、重複 |
| | 套件安裝步驟有 `--` 且無不安全的 apt 選項 |
| | 稽核的 hook：OTLP 格式、只送報表用的欄位、不輸出、不認得的輸入不送
| | managed-settings 的 statusLine 與 guidance hook；hook 腳本在 core 連不上時不輸出；statusLine 的優先順序 (自己的 `statusLine`、`hooks/statusline.sh`、預設；symlink 不執行) (需要 jq、curl，沒有時略過) |
| `core/tests/decoy_watch.rs` | 誘餌檔 watcher (`decoy-watch.py`) 的繞過案例：路徑穿越、受保護的掛載點、編碼變形、非 ASCII、長度、型別；symlink、可寫或非 root 擁有的目錄；不合格的請求、非 root 執行 (需要 python3；root 才能跑的案例在非 root 時略過) |
| | `check-lsp.sh` 的繞過案例：大小寫、未知語言、重複、空白、shell 字元、路徑 |
| | `install-code-tools.sh`：版本與 SHA-256 固定、只用 https，套件中的 `..`、絕對路徑、link、裝置檔一律拒絕 |
| `core/tests/sinks.rs` | `uran-sinks` 的規則與輸出：每條規則的命中與排除、繞過寫法、`--diff`、選項注入、ast-grep 失敗、輸出清洗與上限 |
| | 需要 ast-grep：`URAN_TEST_AST_GREP` 指向執行檔，沒有時略過 |
| | 白名單預設只有 `api.anthropic.com` 與 `platform.claude.com` |
| | GitHub 的大小寫、結尾 `.`、子網域變形一律拒絕 |
| | `agents` 網路：internal、固定網段與 agent 的固定 IP |
| | `agents` 網路只有 agent 與它該連的服務，audit 不在其上 |
| | agent 與編輯容器的掛載：可寫的只有指定項目、使用者設定的來源 |
| | 編輯用的變數只在編輯容器 |
| `core/tests/cli.rs` | 實際執行 binary |
| | 資料目錄、設定子指令、秘密不外洩 |
| | agent 名稱與 workspace 的拒絕 |
| | `uran config set\|unset workspace`：需 `--yes`、有 session 時拒絕、手動改錯時 `uran start` 拒絕 |
| | `uran task`：輸出清除控制字元 |
| | `uran config edit`：格式錯誤、超過 256 KiB、非 UTF-8、編輯器失敗或把暫存檔換成 symlink 時，原檔不變 |
| `core/tests/credential.rs` | credential helper 只對 `https://github.com` 回傳 token |
| `core/tests/protocol.rs` | 跨程序：真實的 miranda、oberon、titania binary 與假 GitLab，見下節 |

### 整合測試

| 層 | 位置 | 需要 |
|---|---|---|
| A 跨程序協定 | `core/tests/protocol.rs` | 四個 binary，以環境變數指定，不需容器 |
| B 端到端 | `core/tests/e2e/run.sh` | Docker 或 `ENGINE=podman`、openssl、jq、curl |

A 層 core 以正式的控制通道程式接上真實的 `miranda control`、`oberon control`，WebUI 也是。依序：

| 項目 | 內容 |
|---|---|
| MCP HTTP | 握手、tool 清單、claim、complete |
| | 指定給自己的任務直接 claim |
| | todo 只看得到、改得到自己的 |
| | 錯誤與 HTTP 入口的拒絕 |
| 任務 | oberon 輪詢假 GitLab，產生任務 |
| | trusted 篩選、去重，To-Do 確認後才標 done |
| checkout | 真實 git smart HTTP |
| | CONTEXT.md 只有 trusted 文字，`.git/config` 無 token |
| | 路徑穿越被拒 |
| fetch_discussion | `include_untrusted` 才寫出不可信的內容 |
| comment | 清洗，含 token 時拒絕 |
| push | 推預設分支被拒，推上 agent 的 commit |
| | 別人開的 MR 的來源分支每次都要核准，核准只用一次 |
| | 受保護的分支被拒 |
| | 不是 bot 前綴、也不是別人 MR 的分支被拒 |
| create_mr | 只能用這個任務 push 過的分支 |
| 改 CI | 需 `uran approval approve` 核准 |
| | 核准後又改分支就拒絕，核准只能用一次 |
| review `reviewed` | bulk_publish 帶 `reviewer_state` |
| clone | 範圍內專案的預設分支，再 clone 時不改動既有的 repo |
| | 只能推自己登記的 repo |
| link_repo | 登記到空專案，第一次 push 要核准 |
| issue_update | 只能加既有的 label |
| WebUI | 真實的 `titania serve`、`control`，經 curl 以 HTTPS、本機 CA 連線 |
| | 登入、新增任務、清單 |
| | 缺 CSRF token 的請求被拒 |
| | 不合格的網域加入白名單被拒 |
| | 設定：直接改的鍵寫入，待確認的鍵成為提案，含唯讀鍵的整批被拒 |
| | Secret 寫入後不回傳值 |
| | 登入失敗與 `via: web` 稽核 |

B 層驗證：

- `uran start` 建置與啟動所有容器。
- 假 GitLab 以 TLS 放在 outbound 網路的 `gitlab.test`。
- 在 agent 容器內以 curl 呼叫 MCP：claim、checkout、comment、push、create_mr，改 CI 要核准。
- 網路隔離：agent 連不到 GitLab、oberon、egress-oberon、audit 與外網。
- agent 只能經 egress 白名單連外，預設白名單不含 `github.com`。
- oberon 只能經 egress-oberon 連 GitLab。
- miranda 沒有對外路由。
- agent 解析不到外部名稱：`getent hosts example.com` 失敗。
- agent 以 HTTPS 連 Portia：信任 Portia 的 CA，http 被拒，讀不到 Portia 的私鑰。
- `/mirrors` 在 agent 內唯讀掛載，看 mountinfo。
- agent 寫不進 mirror，mirror 的 config 不含 token。
- 使用者層級的 Claude 設定唯讀，含 skills、hooks。
- `~/.claude` 搬不走。
- 主機上修改後，`uran start` 重建容器並套用。
- 掛載點被換成 symlink 時由 `uran start` 換回，managed 設定不被蓋掉。

假 GitLab 與 feature `insecure-test-transport` 見 [oberon 開發](../moons/oberon/docs/development.md#跨程序與端到端測試)。A 層的 oberon 以這個 feature 編譯，並設定 `OBERON_INSECURE_TEST_TRANSPORT=1`。B 層維持 https，只在 CI 把 `core/tests/e2e/oberon-ca/` 的測試 CA 加進 oberon image。

本機執行 A 層：

- 沒有設定環境變數時，`cargo test` 會略過 A 層並印出原因。
- CI 設定 `URAN_REQUIRE_PROTOCOL_TESTS=1`，缺少 binary 時失敗。

```sh
(cd moons/miranda && cargo build --locked) && (cd moons/titania && cargo build --locked)
(cd moons/oberon && cargo clippy --locked --all-targets --features insecure-test-transport -- -D warnings \
  && cargo build --locked --features insecure-test-transport --bin oberon --example fake_gitlab)
cd core && URAN_REQUIRE_PROTOCOL_TESTS=1 \
  URAN_TEST_MIRANDA_BIN=$PWD/../moons/miranda/target/debug/miranda \
  URAN_TEST_OBERON_BIN=$PWD/../moons/oberon/target/debug/oberon \
  URAN_TEST_FAKE_GITLAB_BIN=$PWD/../moons/oberon/target/debug/examples/fake_gitlab \
  URAN_TEST_TITANIA_BIN=$PWD/../moons/titania/target/debug/titania \
  cargo test --locked --test protocol
```

本機執行 B 層會重建並取代這台機器上 uran 的 image 與容器，使用暫存的 `HOME`：

- 先以 `uran down` 停止自己的 uran。
- 本機要設定 `URAN_E2E_LOCAL=1`，沒有設定時 exit 2。
- CI 不需要設定。
- 需要時以 `ENGINE=podman`。

```sh
(cd core && cargo build --release --locked) && URAN_E2E_LOCAL=1 bash core/tests/e2e/run.sh
```

## CI

一個 workflow 檢查全部元件，只手動執行：在 Actions 頁面按 Run workflow 並選分支。push、PR、排程都不觸發，平常在本機或 dev 容器跑同樣的指令。

| 模式 | job | 時間 |
|---|---|---|
| 預設 | 快速檢查：`check`、`sinks`、`licenses`、`third-party-licenses`、`web`、`protocol` | 每個 job 1 分鐘內 |
| 勾選 `full` | 另跑 image 建置、冒煙測試與 e2e | 數分鐘到十幾分鐘 |

- 只在必要時勾選，例如合併前、改了 compose 或 Containerfile。

| job | 內容 |
|---|---|
| `check` | `core`、`moons/miranda`、`moons/oberon`、`moons/portia`、`moons/prospero`、`moons/titania`、`moons/titania/proto`：fmt、clippy、test |
| `sinks` | 下載與 agent image 相同版本的 ast-grep，比對 SHA-256 後跑 `core/tests/sinks.rs` |
| `licenses` | 同上七個 crate 的 cargo-deny，用根目錄 `deny.toml`；cargo-deny 以 `cargo install --locked` (版本同本機指令) 安裝，不用第三方 action |
| `third-party-licenses` | 以 `release.yml` 相同版本的 cargo-about 跑 `core/about.sh`：確認 `core/about.toml` 的 `accepted` 與 `deny.toml` 相同，離線產生 `THIRD-PARTY-LICENSES` |
| `web` | WebUI 前端 `moons/titania/web`：在 digest 鎖定的 node image 內 `npm ci --ignore-scripts`、typecheck、vitest、build |
| `ariel` | image 建置與繞過測試 |
| `miranda` | 唯讀、無 capability 實際啟動 image：healthcheck、控制通道 |
| `oberon` | 唯讀、無 capability 實際啟動 image：healthcheck、控制通道、git |
| `portia` | image 建置 |
| `titania` | 無網路、唯讀、無 capability 實際啟動 image：health、控制通道 |
| `prospero` | image 實際啟動的冒煙測試 |
| `protocol` | 整合測試 A 層，另以測試 feature 跑 oberon 的 clippy |
| `e2e` | 整合測試 B 層 |

## 試跑

```sh
cd core && cargo build --release --locked
/path/to/uran/core/target/release/uran agent
```

驗證防護，`docker` 換成 `podman` 相同：

```sh
docker exec uran-agent curl -sI https://api.anthropic.com | head -1          # 非 403
docker exec uran-agent curl -sI https://example.com                          # 403
docker exec uran-agent curl -sI https://github.com                           # 403 (預設不在白名單)
docker exec uran-agent curl -sI --noproxy '*' --max-time 5 https://github.com  # 失敗
docker exec uran-agent touch /etc/claude-code/CLAUDE.md                      # Read-only
docker exec uran-agent touch /home/agent/.claude/settings.json               # Read-only (使用者層級的設定)
docker exec uran-agent mv /home/agent/.claude /home/agent/x                 # Device or resource busy (獨立掛載點)
uran status | grep 'claude settings'                                         # mounted read-only
docker exec uran-agent curl -s -H 'X-Uran-Agent: main' -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' http://miranda:8080/mcp   # tool 清單
```

## macOS binary

CLI 在主機 (Apple Silicon) 上執行，不做跨平台編譯。

| 取得方式 | 說明 |
|---|---|
| GitHub Release | 手動執行 `.github/workflows/release.yml` (選 `master`、輸入版本)，在 macOS arm64 runner 上建置 |
| | 輸入的版本要與 `core/Cargo.toml` 的 `version` 相同，tag `vx.y.z` 不可已存在 |
| | 以固定的 Rust 版本 `cargo test`、`cargo build --release --locked` |
| | Rust 版本是 `release.yml` 的 `RUST_VERSION`，升級相依套件後要確認能建置 |
| | 建置的 job 只有讀取權限，拿不到寫入 repo 與簽署 provenance 的 token |
| | `THIRD-PARTY-LICENSES` 由另一個 runner 以 cargo-about 產生 (`core/about.sh`)，列出 binary 靜態連結的相依與其授權全文；授權不在 `deny.toml` 白名單內就失敗 |
| | 發佈的 job 比對 SHA-256 後，在這次執行的 commit 建立 tag `vx.y.z`，上傳 `uran-macos-arm64.tar.gz` (含 `uran` 與 `THIRD-PARTY-LICENSES`)、`.sha256`、`THIRD-PARTY-LICENSES` 與 build provenance attestation (repo 為私有時沒有 attestation：GitHub 不替個人帳號的私有 repo 儲存) |
| | release notes 取 `CHANGELOG.md` 中該版本的段落，沒有就不發佈 |
| | 只有對 repo 有寫入權限的人能執行 workflow |
| macOS VM 原生建置 | `cd core && cargo build --release --locked`，產出 `core/target/release/uran` |

Release 下載後先驗證再安裝：

- `attestation verify` 確認檔案由這個 repo 的 release workflow 建置 (repo 為私有時建置的版本沒有 attestation，只能比對 sha256)。
- sha256 只確認下載完整。
- binary 沒有 Apple 簽章，要移除下載標記。

```sh
gh attestation verify uran-macos-arm64.tar.gz --repo puckwang/uran
shasum -a 256 -c uran-macos-arm64.tar.gz.sha256
tar -xzf uran-macos-arm64.tar.gz && xattr -d com.apple.quarantine uran 2>/dev/null; mv uran ~/.local/bin/
```

### 釋出版本

在 `master` 上釋出，版本號遵循 Semantic Versioning。

| 步驟 | 做法 |
|---|---|
| 1. 準備 | 在功能分支把 `CHANGELOG.md` 的 `[Unreleased]` 移到新版本段落 `## [x.y.z] - 日期` |
| | `core/Cargo.toml` 的 `version` 改成 `x.y.z`，`cargo build` 更新 `Cargo.lock` |
| 2. 合併 | 跑 CI (勾選 `full`)，PR 經 approve 後合併進 `master` |
| 3. 釋出 | Actions 的 Release 按 Run workflow，分支選 `master`，輸入 `x.y.z` |
| | 檢查通過、建置與測試成功後，由 workflow 在該 commit 建立 tag `vx.y.z` 與 GitHub Release |
| 4. 確認 | GitHub Release 有 binary、`.sha256`、`THIRD-PARTY-LICENSES` 與 release notes |

| 情況 | 結果 |
|---|---|
| 不是從 `master` 執行 | Release 失敗 |
| 輸入的版本不是 `x.y.z`，或與 `core/Cargo.toml` 不同 | Release 失敗 |
| tag `vx.y.z` 已存在且指向別的 commit | Release 失敗 |
| 建立 tag 或 Release 時中途失敗 | 一週內在該次執行按 Re-run failed jobs：tag 已指向同一個 commit 就沿用，已有的 Release 會覆寫檔案與 notes |
| 自行推送 tag `v*` | 不會觸發任何釋出；之後執行 Release 時，tag 若不是指向該 commit 就失敗 |
| `CHANGELOG.md` 沒有這個版本的條目 | Release 失敗 |
| 測試失敗 | Release 失敗，不建立 tag、不上傳任何檔案 |

