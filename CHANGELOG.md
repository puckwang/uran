# Changelog

本專案的所有重要變更都記錄在此檔案。

格式參考 [Keep a Changelog](https://keepachangelog.com/zh-TW/1.1.0/)，
版本號遵循 [Semantic Versioning](https://semver.org/lang/zh-TW/)。

## [Unreleased]

### Added
- 新增 WebUI 自訂網域 `web.hostname` 與自備憑證 `uran web cert`，仍只監聽本機
- 新增 Agent 與 Environment 改名：`uran agent <名稱> --rename`、`uran env rename`，WebUI 的 Agent 頁與 Environment 頁也可改名 (只限閒置時)
- 新增從 GitHub 公開 repo 加入 skill、rule 與 plugin：`uran claude add github:<owner>/<repo>@<commit SHA>[/<路徑>]`，經一次性的 oberon-github 只連 `github.com`；新增種類 `--as plugin`，session 與 Auto 以 `--plugin-dir` 載入
- 新增 WebUI「設定 → Claude」的「Skill、Rule 與 Plugin」：列出 (含來源)、移除，從 `github:` 或範圍內的 `gitlab:` 新增，或以新的 commit SHA「更新」(先預覽檔案再確認；含 hook 或 MCP server 時顯示其內容並要輸入來源的 repo 名稱)
- 新增 `uran claude list` 顯示 `github:`、`gitlab:` 項目的來源
- 新增從範圍內的 GitLab 專案加入 skill、rule 與 plugin：`uran claude add gitlab:<專案>@<commit SHA>[/<路徑>]`，由 oberon 以 bot token 依 commit SHA 讀取，需要 `gitlab.allow.clone`
- 新增看板的「卡片最小寬度」設定，欄數依視窗自動計算
- 新增 `gitlab.extra_branch_prefixes`：bot 可以 push 多組分支前綴 (例：`fix/`)，force push 的預設 pattern 涵蓋每一組
- 新增 WebUI 任務面板的來源按鈕：`MR !<iid>`、`Issue #<iid>`、`Repo`，在 GitLab 開啟
- 新增 review 用的 GitLab tool：`read_threads`、`resolve_thread` (只限 bot 開的 thread，需要 `gitlab.allow.comment`)、`mr_versions`、`read_issue`、`read_reports` (test report 與 coverage)、`search_code`，結果標示為不可信

### Changed
- 變更 MR 的 `CONTEXT.md` 與 agent 規則：review 前執行 `uran-sinks --diff`，逐筆判定寫進 `FINDINGS.md`；提示 Claude Code 內建 `/code-review`、`/security-review` 的用法 (`origin/HEAD` 指向目標分支)
- 變更 push 的秘密掃描：除了最終差異，也逐一掃描每個 commit 的差異、訊息與作者、committer
- 變更看板：點任務在看板右側開任務面板 (`#/board?task=<id>`)；「最近完成」移到處理序列下方並改為卡片 (最多 12 張)；卡片顯示來源與 GitLab 連結、開始與剩餘時間、最新動作、結果摘要與用量
- 變更 WebUI 的 Agent 列表只列設定內的 Agent，已移除的名稱只在仍有 session、claim 中任務或待核准時標「已移除」出現
- 變更 Environment 頁的轉送說明改為每張卡片「轉送」標題旁的 ⓘ 提示
- 變更 `uran claude add` 加入含 hook 或 MCP server 的內容時要完整輸入來源的 repo (例 `acme/kit`，本機路徑為 `yes`)；`~/.uran/claude/` 的檔案上限由 256 改為 1024
- 變更 agent 自己執行 `claude plugin`、修改 `~/.claude/plugins/` 由詢問改為拒絕

## [0.1.0] - 2026-12-06

### Added
- 新增 uran CLI 與沙箱執行環境：`uran start`、`down`、`agent` 一個指令啟動整個系統，agent 在 internal network、非 root、egress 白名單的容器內執行 Claude Code (PR #2)
- 新增設定類指令 `network`、`package` (含學習模式)、`secret`、`config`、`db`、`audit`、`logs`、`status`，設定一律經 CLI 修改並寫入稽核 (PR #2)
- 新增 core daemon 與 Task List，以及 agent 用的 MCP relay miranda (PR #2)
- 新增 GitLab connector oberon：MR review 與 Issue 轉為任務，代 agent clone、留言、push 與開 MR，高風險操作需 `uran approval` 核准 (PR #2)
- 新增 `uran forward`、`uran db forward`，在主機瀏覽器或資料庫工具存取 agent 的服務 (PR #2)
- 新增推送 `v*` tag 時自動發佈 macOS (Apple Silicon) binary，附 SHA-256 與 build provenance (PR #2)
- 新增 WebUI titania：本機 HTTPS 管理介面，含總覽、Agent、任務、核准、稽核與設定 (PR #3)
- 新增 Agent 的 todo、多個 MR 一起審查、Reviewed 狀態與唯讀 mirror (PR #5)
- 新增私有 npm、NuGet registry 的上游設定 `uran package upstream` (PR #5)
- 新增 WebUI 的系統頁、資源用量、學習模式、登入紀錄與全面稽核 (PR #5)
- 新增 Environment：同類任務的 Agent 共用容器、白名單與 Claude 設定 (PR #7)
- 新增以 Agent 為主體的 Auto：各自的開關、規則、並行數與執行紀錄，untrusted 任務先核准 (PR #7)
- 新增 GitLab 黑名單、`read_mr`、force push 與 `git reset --hard`、`git clean -fd` 的權限設定 (PR #7)
- 新增 WebUI 看板頁：狀態列、執行中與等待中的任務卡、最近完成，可就地核准與取消 (PR #9)
- 新增 MCP tool `request_approval`，agent 可請使用者同意或不同意 (PR #10)
- 新增 agent 的 LSP：`agent.lsp` 可開啟 TypeScript、Python、C#，WebUI 以勾選框設定
- 新增 agent 容器內的 `uran-sinks`，列出敏感呼叫與不安全設定給 review 的 agent 審查：eval、process、http client、檔案讀寫、deserialization、SQL 與 NoSQL、XSS、open redirect、XXE 與 XPath、LDAP、regex、prototype pollution、弱加密、關掉的安全檢查 (TLS、cookie、CORS、JWT 等)
