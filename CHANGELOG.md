# Changelog

本專案的所有重要變更都記錄在此檔案。

格式參考 [Keep a Changelog](https://keepachangelog.com/zh-TW/1.1.0/)，
版本號遵循 [Semantic Versioning](https://semver.org/lang/zh-TW/)。

## [Unreleased]

### Added
- 新增 GitHub Release 的第三方授權聲明 `THIRD-PARTY-LICENSES`：列出 uran binary 靜態連結的 Rust crate 與其授權全文，放在 `uran-macos-arm64.tar.gz` 內，也單獨上傳

### Changed
- MCP 合併單一功能的 tool (44 → 35 個)：`todo_*` 改為 `todo {action}`、`checklist_*` 改為 `checklist {action}`、`list_projects`、`list_mrs`、`list_issues`、`list_branches`、`list_pipelines` 改為 `gitlab_list {kind}`；舊名稱不再可用，core 的核准、稽核與權限不變。自訂的 Claude Code 權限規則若寫了舊的 tool 名稱 (如 `mcp__uran__list_mrs`)，需改為 `mcp__uran__todo`、`mcp__uran__checklist`、`mcp__uran__gitlab_list`，否則不再生效
- `read_threads`、`read_issue`、`mr_versions` 的差異、`read_reports`、`search_code`、`checklist` 的 `list` 改為分頁 (一次約 24 KiB，以 `offset` 與 `next_offset` 接續)：原本最多回傳約 512 KiB，超過 Claude Code 能讀的大小
- 精簡 agent 的規則 (`/etc/claude-code/CLAUDE.md`) 的 Task List 段落：各 tool 的用法改由 MCP tool 的說明提供，只保留安全規則，減少每個 session 開場的 context
- agent 讀檔、搜尋改用 Claude Code 的 Read、Grep、Glob (agent 規則)

### Removed
- agent image 移除 rtk：它以 PreToolUse hook 改寫每個 Bash 指令，需要 98 條 `rtk` 前綴的鏡像 deny 規則，建置時從 `github.com` 下載；實測省下的多為 `grep`、`cat`、`git diff` 等讀程式碼的輸出，壓縮可能讓 review 漏看

## [0.2.0] - 2026-12-09

### Added
- 新增誘餌檔：agent 容器內建立看起來像秘密的檔案並監看，被碰到時寫稽核、停止並鎖住整個 Environment，以 `uran decoy ack` 或 WebUI 解除 (`agent.decoys`，預設開啟)；位置以 `agent.decoy_locations` 選擇 (`system` 系統路徑、`home` agent home 的 `~/.ssh` 等、`root` `/root`，預設全部)
- 新增 Claude 訂閱配額 (5 小時、每週與重置時間)：managed statusLine 回報，WebUI 總覽的頂端列顯示，用到 80% 以上時列入待處理
- 新增 `agent.audit_source` (`otel`、`hook`)：組織的 Claude Code 設定以自己的 OTel 變數蓋掉 uran 的時候，稽核 (Tool、Prompt、deny 規則與使用者拒絕的操作) 改由 hook 送出；WebUI「設定 → Agent」也可切換
- 新增 session 的 `--settings` 備援：managed 設定的 deny、ask 規則、hook 與 statusLine 一併帶入，組織的 server-managed settings 使 uran 的 managed 設定檔被略過時仍生效
- 新增 WebUI「設定 → Claude → Status line」：編輯所有 Agent 共用的狀態列腳本 (`~/.uran/claude/hooks/statusline.sh`，儲存前確認，清空即恢復預設)；`settings.json` 沒有自己的 `statusLine` 時由它輸出
- 新增 Agent 的模型設定 `[agents.<名稱>] model`，session 與 Auto 以 `--model` 帶入；`uran agent <名稱> --model`
- 新增 supervisor：`[agents.<名稱>] supervises` (最多兩層)，以 MCP 的 `supervise_status` 觀察、`guide` 給建議，建議由被監督 Agent 的 hook 交給 claude；`uran agent <名稱> --supervise`
- 新增 WebUI 的 Supervisor 與模型設定：Agent 頁可改模型、勾選監督的 Agent 或它的 Supervisor (新增監督關係前確認)；Agent 列表可「新增 Supervisor」並分派 Agent，卡片標示 Supervisor
- 新增 review checklist 的 MCP tool：`checklist_gen` 由 `git diff <基準>` 產生 (一個 hunk 一項)、`checklist_tag` 標記、`checklist_list` 以 tag 或缺少的 tag 篩選
- 新增 `uran-sinks` 的 `net` 類別 (TCP／UDP、TLS、WebSocket、SMTP、DNS 等 http 以外的連線)、動態載入原生程式庫 (`ctypes`、`DllImport`、`LibraryImport`、`NativeLibrary.Load`，列在 `eval`) 與 Rust 規則 (`process`、`file`、新的 `memory` 類別)
- 新增 WebUI 自訂網域 `web.hostname` 與自備憑證 `uran web cert`，仍只監聽本機
- 新增 Agent 與 Environment 改名：`uran agent <名稱> --rename`、`uran env rename`，WebUI 的 Agent 頁與 Environment 頁也可改名 (只限閒置時)
- 新增從 GitHub 公開 repo 加入 skill、rule 與 plugin：`uran claude add github:<owner>/<repo>@<commit SHA>[/<路徑>]`，經一次性的 oberon-github 只連 `github.com`；新增種類 `--as plugin`，session 與 Auto 以 `--plugin-dir` 載入
- 新增 WebUI「設定 → Claude」的「Skill、Rule 與 Plugin」：列出 (含來源)、移除，從 `github:` 或範圍內的 `gitlab:` 新增，或以新的 commit SHA「換 commit」(先預覽檔案再確認；含 hook 或 MCP server 時顯示其內容並要輸入來源的 repo 名稱)
- 新增 `uran claude list` 顯示 `github:`、`gitlab:` 項目的來源
- 新增從範圍內的 GitLab 專案加入 skill、rule 與 plugin：`uran claude add gitlab:<專案>@<commit SHA>[/<路徑>]`，由 oberon 以 bot token 依 commit SHA 讀取，需要 `gitlab.allow.clone`
- 新增 `uran claude add` 直接貼 GitHub、範圍內 GitLab 的網址 (repo、`tree`、`blob`)，以及 `github:`、`gitlab:` 的 `:<分支或 tag>`：預覽前解析成 commit SHA，確認與記錄的都是它；`uran claude update` 以分支重新解析並更新
- 新增 plugin marketplace：`uran claude marketplace add|list|browse|remove` 登錄、瀏覽 `.claude-plugin/marketplace.json` (plugin、版本、有無新版本)，`uran claude add <plugin>@<marketplace>` 安裝、`uran claude update` 更新；WebUI「設定 → Claude」的「新增」接受網址與 marketplace，新增「Marketplace」卡片與「更新」
- 新增看板的「卡片最小寬度」設定，欄數依視窗自動計算
- 新增 `gitlab.extra_branch_prefixes`：bot 可以 push 多組分支前綴 (例：`fix/`)，force push 的預設 pattern 涵蓋每一組
- 新增 WebUI 任務面板的來源按鈕：`MR !<iid>`、`Issue #<iid>`、`Repo`，在 GitLab 開啟
- 新增 MR、Issue 的 To-Do 觸發各自開關：`gitlab.mr.triggers` (`reviewer`、`mention`)、`gitlab.issue.triggers` (`assignee`、`mention`)
- 新增由既有的 Issue 建立任務：`uran task add --issue <專案>#<iid>`；`--mr`、`--issue` 可不指定 Agent (由 Auto 的規則挑選)；WebUI 任務頁「由 MR 或 Issue 建立」
- 新增 agent 的提問與請人接手：MCP 的 `ask_human` (任務回到佇列並保留，使用者以 `uran task answer` 或 WebUI 回答後重新排隊給同一個 agent) 與 `request_human_takeover` (任務標為失敗並寫明原因)；`uran task questions`
- 新增 GitLab 清單的 MCP tool：`list_projects`、`list_mrs`、`list_issues`、`list_branches`、`list_pipelines` (只限範圍內、不含機密 Issue，結果標示為不可信)
- 新增 `comment_on`：對範圍內任一 MR 或 Issue 留言 (不需 claim)，`gitlab.comment_any` 為 `deny`、`ask` (預設，需要 `uran approval approve`，核准時顯示整則留言，最多 1500 字元)、`allow`
- 新增 review 用的 GitLab tool：`read_threads`、`resolve_thread` (只限 bot 開的 thread，需要 `gitlab.allow.comment`)、`mr_versions`、`read_issue`、`read_reports` (test report 與 coverage)、`search_code`，結果標示為不可信

### Changed
- WebUI 的錯誤訊息與成功訊息統一為右上角的浮動卡片 (錯誤不自動消失、超過 3 行收合可展開、對話框開啟時在對話框之上)；對話框內的表單錯誤仍在對話框內
- WebUI 的預設網址改為 `https://uran.localhost:1781`：`web.hostname` 可設 `<名稱>.localhost` 並沿用本機 CA，不需要自備憑證與 `/etc/hosts`；session cookie 不再送給其他 localhost 伺服器 (例如 `uran forward` 的頁面)；`web.hostname = "localhost"` 且沒有自備憑證的設定自動遷移為 `uran.localhost`
- WebUI 的說明文字改放在 ⓘ (滑過或 focus 顯示)：Agent 頁、Environment 頁、Auto 的分派順序、設定 → Claude 與 Environment 的 Claude 設定不再顯示說明段落
- 改為分段分頁讀取 `read_mr`：`section` (`overview` 描述與檔案清單、`discussions`、`diff`)、`path` (只讀一個檔案)，一頁約 24 KiB，以 `next` 接續；大型 MR 不再因結果太大而讀不到
- WebUI 的總覽與看板合併為可自訂的總覽：4 欄格線的 widget (待處理、處理序列、完成序列、系統、任務、安全事件、Agent、Repo、Review 進度、Supervisor、GitLab、網路、Logs 等)，可拖拉排序、調大小、隱藏，存在瀏覽器；頂端列固定顯示狀態、配額、時間範圍 (1 小時、24 小時、7 天)；細節在右側的側邊欄開啟 (可放大到視窗的 50%)；導覽移除「看板」，舊的 `#/board` 轉到總覽
- WebUI 總覽的系統改為 CPU、RAM、HDD、Swap 的堆疊長條 (依 Agent、Environment 容器本身、其他容器、系統分色) 與依 Environment 分組的表格，滑過看趨勢；新增主機磁碟用量與整台的 CPU、可用 RAM；WebUI 啟用時 daemon 每分鐘取樣系統用量 (`state/trend/`，保留 8 天)
- WebUI 總覽的系統顯示各 Agent 的 Swap (容器的 swap 改讀 cgroup)、所有 Environment 的 Agent 用量，workspace 在另一個磁碟時分開顯示；趨勢與長條同為整台的用量
- WebUI 總覽：頂端列的狀態在側邊欄列出任務 (已完成、已失敗為時間範圍內)；側邊欄改為浮層並可返回；清單的列都可在側邊欄看詳細；待處理加入 review checklist 提醒、可還原略過的項目；GitLab 顯示操作的中文名稱、編號與失敗原因；安全事件標示停止失敗；Logs 的等級判斷改進並加入 agent 服務；處理序列與完成序列的齒輪可選等待中與其餘的顯示方式
- WebUI 總覽的 Repo 顯示 agent repo 的狀態 (未提交的變更、未推送的 commit 數、推送狀態) 與大小 (只在主機上讀 `.git`，不執行 git)；Logs 可看全部服務；待處理顯示發生的時間；清單的列可在側邊欄看詳細；新增 Portia 套件 widget (預設隱藏)
- WebUI 左側導覽的系統與設定移到最下方 (設定在最下面)
- 變更 MR 的 `CONTEXT.md` 與 agent 規則：review 前執行 `uran-sinks --diff`，逐筆判定寫進 `FINDINGS.md`；提示 Claude Code 內建 `/code-review`、`/security-review` 的用法 (`origin/HEAD` 指向目標分支)
- 變更 push 的秘密掃描：除了最終差異，也逐一掃描每個 commit 的差異、訊息與作者、committer
- 變更處理序列與完成序列 (原看板)：點任務在右側開任務面板 (`#/?task=<id>`)；完成序列改為卡片 (最多 12 張)；卡片顯示來源與 GitLab 連結、開始與剩餘時間、最新動作、結果摘要與用量
- 變更 WebUI 的 Agent 列表只列設定內的 Agent，已移除的名稱只在仍有 session、claim 中任務或待核准時標「已移除」出現
- 變更 Environment 頁的轉送說明改為每張卡片「轉送」標題旁的 ⓘ 提示
- 變更 `uran claude add` 加入含 hook 或 MCP server 的內容時要完整輸入來源的 repo (例 `acme/kit`，本機路徑為 `yes`)；`~/.uran/claude/` 的檔案上限由 256 改為 1024
- 變更 agent 自己執行 `claude plugin`、修改 `~/.claude/plugins/` 由詢問改為拒絕
- 變更新 Agent 的預設 Tool 權限：允許 `Bash`、`Read`、`Edit`、`Write`、`NotebookEdit`、`Glob`、`Grep`、`Skill`、`Agent`、`LSP` 與 `mcp__uran` (Auto 的 `claude -p` 無法回答權限詢問；仍受 managed-settings 的 deny、ask 與沙箱限制)，既有的 Agent 不變
- 變更 WebUI 的數值提示改為共用的浮層 (限制在視窗內)、下拉選單改為固定定位，不再讓對話框與 widget 出現卷軸
- 變更 WebUI 的自動更新改為 SSE 推送 (每個分頁一條 `POST /api/stream`)：titania 替所有分頁共用每份資料，每 3 秒 (待核准、待處理、任務、todo) 或 10 秒 (其他) 向 core 取一次、內容改變才推送，寫入後立即重取；移除「設定 → WebUI」的「自動重新整理」(`uran.refreshSeconds`)

### Fixed
- 修正 macOS 上 agent 容器讀不到 managed-settings (每個 `uran` 指令都換掉檔案，virtiofs 的單檔掛載因此失效)，造成 tool 紀錄、supervisor 建議、配額沒有回報，deny 與 ask 規則也沒有生效：改為原地覆寫，開 session 前在容器內比對 managed 設定，不符時重建或拒絕
- 修正 WebUI 有時出現 `the core daemon is busy; try again`：titania 送往 core 的請求同時最多 8 個，其他排隊；titania 逾時不釋放名額，core 在送出回覆前釋放名額
- 修正 `~/.uran/claude/` 內的 macOS Finder 檔案 (`.DS_Store`、`._*`) 使 `uran claude` 與啟動失敗 (`must be UTF-8 text`)：一般檔案略過，同名的 symlink 仍拒絕
- 修正 WebUI 總覽 GitLab widget 的長專案路徑撐出水平卷軸
- 修正 GitLab 任務的 checkout、`fetch_discussion` 讀取機密 Issue (例如任務建立後才改為機密)：一律拒絕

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
