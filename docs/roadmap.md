# Roadmap

尚未實作的項目。目前接受的風險見 [architecture.md](architecture.md#已知風險)。

| 項目 | 內容 |
|---|---|
| 角色與 ACL | 每個任務標示需要的角色 |
| | 外部來源的任務只交給沒有 token、沒有 workspace 寫入權的角色 |
| | 要先有「agent 身分驗證」 |
| agent 身分驗證 | `uran agent`、`uran auto` 開 session 時由 core 產生隨機 token，以環境變數帶入 |
| | agent 以 `Authorization: Bearer` 送出 |
| | miranda 只檢查格式並轉送 |
| | core 比對後由 token 推出 agent 名稱，不再採用 `X-Uran-Agent` 的值 |
| | 不符或缺少時拒絕 |
| | session 結束就失效 |
| | 限制：session 共用容器與 UID 時，容器內的程式可從 `/proc` 讀到其他 session 的 token |
| | 只防誤用，要防惡意程式需搭配「Environment 的檔案與網路隔離」 |
| | 目前不做：agent 權限相同、高風險操作另有使用者核准，冒名只影響任務歸屬 |
| | 出現角色與 ACL、核准綁定 agent 身分，或稽核歸屬需要作為證據時再做 |
| GitHub connector | GitHub 也改由 connector 代為 clone、push、開 PR，agent 不再持有 GitHub PAT |
| | 目前 oberon-github 只在 `uran claude add github:…` 時取得公開 repo 的內容 |
| daemon 監督 | core daemon 交給 macOS launchd／systemd user service：開機啟動、當掉重啟 |
| 更多 GitLab 範圍 | commit message 改以 GitLab 的 commit 與使用者關聯判斷信任，目前一律不可信 |
| | 大 MR 另以變更行數判斷 |
| | 每個專案各自的 `allow` 開關與唯讀專案 |
| | 固定回覆的語言可設定 |
| | 跨任務延續 agent 的對話 |
| | 目前每個任務是新的 session，靠留言紀錄延續 |
| CI 回饋 | oberon 輪詢 bot 推送的分支與 MR 的 pipeline 狀態 |
| | pipeline 失敗時建立任務，交給推送的 Agent |
| | 唯讀的 MCP tool `read_pipeline`：狀態、失敗的 job 與截斷的 log |
| | job log 不可信：經 core 清洗並標示 |
| | 同一個 MR 自動修復的次數有上限，超過要使用者核准 |
| | agent 重跑失敗的 job 可設定，預設關閉 |
| | 目前 agent 讀不到 pipeline 結果，只能靠 push 間接觸發 CI |
| review 用的 GitLab tool | 都是 MCP tool，經 oberon 取得，範圍與黑名單比照 `read_mr` |
| | 回傳的內容都標為不可信，有大小上限 |
| | `read_threads`：bot 留下的 thread 是否已解決、有沒有回覆 |
| | `resolve_thread`：只能關閉 bot 自己開的 thread |
| | `mr_versions`：MR 兩次 push 之間的差異，force push 後仍可比對 |
| | `read_issue`：MR 關聯的 Issue 的標題、描述與留言 |
| | `read_reports`：pipeline 的 test report、coverage、code quality、SAST 結果 |
| | `search_code`：在範圍內的專案搜尋程式碼 |
| | pipeline 的狀態與 job log 見「CI 回饋」 |
| 套件文件查詢 | agent 經 MCP tool 查詢套件的文件，來源是 Context7 |
| | 由 uran 的 connector 代為連線，agent 的 egress 白名單不變 |
| | 查詢內容會送到外部：寫入稽核，有長度與頻率上限 |
| | 回傳的文件標為不可信 |
| | 預設關閉 |
| | Context7 是新的外部端點，啟用前要使用者核准 |
| 磁碟配額與清理 | WebUI 顯示各 Agent 資料夾與各 mirror 的磁碟用量 |
| | 用量超過設定的門檻時在 WebUI 警示 |
| | 清除指定 Agent 已完成任務的 repo，CLI 與 WebUI 都可操作 |
| | repo 有未推送的 commit 或未提交的變更時拒絕清除 |
| | 目前只限制 CPU、RAM、PIDs，磁碟滿時寫入失敗只記 log |
| 多層 agent | MCP tools `delegate`、`report`，經 miranda |
| | `request_approval` 先交給上層 agent 決定，目前一律由使用者決定 |
| | 回覆提問時附上文字，目前只有同意或不同意 |
| | 給已結束 session 的待交付訊息 |
| | 子任務權限為父任務與角色的交集 |
| | 子樹預算：token、時間、併發、深度 |
| | 像公司一樣可自訂的核決權限表 |
| Environment 的檔案與網路隔離 | 每個 Environment 各自一個 internal network，只與 egress、portia、miranda、telemetry 相連 |
| | 容器之間連不到 |
| | 每個 Environment 的容器只掛它的 Agent 的資料夾 |
| | agent home 與 `~/.claude` 各自一份 |
| | 目前所有 Environment 共用 workspace、home 與登入狀態 |
| | agent 身分改由 core 發給每個 session 的 token 認證後，`list_agents` 不再公開其他 agent 的 session id |
| 主機端防護 | workspace 內 repo 的 `.git` 設定與 hooks 唯讀，或 session 結束時比對並警告 |
| | `allowManagedHooksOnly` 與使用者 hooks 改由 managed 設定提供 |
| WebUI 第二階段 | 總覽加上 agent 的 60 分鐘活動條與 egress、Portia、GitLab、Auto 的 widget |
| | 網頁新增、移除 `uran claude add` 的 skill、rule、plugin，目前網頁只列出 |
| | PWA manifest、可編輯的 widget、報告、任務樹 |
| 主機 MCP | 給使用者自己的 Claude：只開放唯讀與「請求」類的 tool |
| | 核准仍在 CLI 或網頁確認 |
| 更多 connector | Slack、webhook：需要秒級反應或部署在可對外的主機時 |
| | GitLab 的 reaction 👀、✅ 與處理結果通知 |
| oberon 寫入範圍 | 每個 agent 的資料夾以獨立 volume 交給 oberon，或由 core 以 `exec` 搬移 clone 結果 |
| | 避免 oberon 掛整個 workspace |
| push 逐 commit 掃描 | 秘密指紋與 key 形狀改為逐一掃描每個 commit 的差異，不只掃最終差異 |
| | 含 `link_repo` 的整段歷史 |
| egress body 稽核 | Ariel 加 Squid `ssl_bump` 與 Rust ICAP REQMOD server |
| | `bypass=off`，稽核失效時拒絕 |
| | 以 JSON Lines 記錄 request header 與 body |
| | 遮蔽 `Authorization`、`x-api-key`、`Cookie`、`Proxy-Authorization` |
| | body 以 sha256 存檔，上限 100 MB |
| | 超過時截斷，記錄完整大小、完整 sha256 與 `truncated: true` |
| | 欄位與 Portia 共用 `ts`、`client_ip`、`method`、`decision`、`reason`、`status`、`duration_ms` 等名稱 |
| | 不稽核回應 body |
| egress 路徑過濾 | agent 的 egress 白名單可加路徑 (例：`github.com/myorg/*`)，與「egress body 稽核」共用 `ssl_bump` |
| | 有路徑規則的網域才攔截，其餘 (含 `api.anthropic.com`、`platform.claude.com`) 維持 splice |
| | agent 容器信任 uran 的 CA，CA 私鑰只在 Ariel；certificate pinning 的工具在攔截的網域會失效 |
| | 比對前正規化路徑 (編碼變形、大小寫、`..`、重複斜線)，不符時拒絕 |
| 多組分支前綴 | `gitlab.branch_prefix` 改為可設定多組 (例：`uran/`、`fix/`)，push 只允許符合任一組的分支 |
| | 仍不可是預設分支與受保護分支；force push 的 pattern 設定跟著調整 |
| Task 的外部連結 | WebUI 的 Task 頁與任務面板加按鈕，開啟來源的 MR、Issue 或 GitLab repo (看板卡片目前只有來源的文字連結) |
| | 連結沿用 `gitlab_link` 的檢查 (https、在 `gitlab.url` 底下) |
| agent 內的 `/code-review`、`/security-review` | agent repo 可直接使用 Claude Code 內建的這兩個指令 |
| | 實測它們需要的 git 狀態 (`origin/HEAD`、歷史深度) 與工具 (`gh`)；既有 repo 補上 `origin/HEAD` |
| | 需要的 git 指令不可放寬 managed-settings 的 deny |
| API gateway | Envoy：token 不交給 agent、依 method 與路徑放行 |
| review 的強制掃描 | `checkout` MR 時先跑 `uran-sinks --diff`，結果寫進 `CONTEXT.md` 旁的 `FINDINGS.md` |
| | `review` 要逐筆附上判定：真問題或誤報與一句理由，缺少時拒絕 |
| | 目前只由規則要求 agent 自己執行 |
| taint 分析 | Opengrep 追蹤使用者輸入流到 `uran-sinks` 的類別 |
| | 規則來源與授權確定後再做 |
| osv-scanner | CI 從 github.com 下載固定版本的 release binary 並驗證 sha256 |
| | 補上 GHSA 與 OSV MAL 資料 |
| `uran tool` | 登記單一 binary 工具，存在 `settings.toml` |
| | `uran tool add <name> --url-x86_64 <https URL> --sha256-x86_64 <hex> --url-aarch64 … --sha256-aarch64 … --yes`、`list`、`remove` |
| | 建置 agent image 時安裝到 `/opt/uran/tools/<name>/`，在 PATH |
| | 驗證 SHA-256，不符或缺少架構時 build 失敗 |
| | 檢查 name `[a-z0-9-]`、只接受 https、64 hex |
| | URL 不含帳密、引號、空白 |
| | 限制大小與個數 |
| | rtk 改為第一個內建項目 |
| | 變更時重建 agent image |
| | 風險：信任只來自使用者提供的雜湊 |
| 自訂 image | 換 base：Debian、Ubuntu |
| | 加安裝指令 |
| | 不含 Playwright 的 Alpine |
| 分發 | Homebrew |
| | 預建 image 並驗證簽章 |
| 套件學習模式的相依分組 | 審查時依相依關係分組，例如「`vite` 帶進的 40 個套件」 |
| | Portia 要從 metadata 記錄每個版本的相依清單：packument、`.nuspec`、PyPI 的 `requires_dist` |
| PyPI lock 檔的網址 | `uv.lock`、`poetry.lock` 記錄 index 給的網址：Portia 的 `https://portia:8443/…` |
| | 在 uran 以外無法使用 |
| | 比照 npm 的 `restore_tarball_urls` 保留上游網址 |
| | 需要客戶端支援改寫 host |

## 待查

| 項目 | 現況 | 需要 |
|---|---|---|
| `agent.telemetry = true` 時，feature flag 控制的功能仍無法使用，例如 Advisor | `uran agent` 已移除 `DISABLE_TELEMETRY`，功能仍未開放 | 以真實 session 讀 egress 的拒絕紀錄 `uran audit --section denied`，找出被擋的 host |
| | 懷疑一：statsig 等 feature flag 的 host 被 egress 擋下 | 需要時申請該端點。新的外部端點需使用者核准 |
| | 懷疑二：組織的 server-managed settings 強制 `DISABLE_TELEMETRY` | |
