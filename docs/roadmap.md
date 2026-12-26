# Roadmap

尚未實作的項目。目前接受的風險見 [security.md](security.md#已知風險)。

- **角色與 ACL**：每個任務標示需要的角色
    - 外部來源的任務只交給沒有 token、沒有 workspace 寫入權的角色
    - 前提是「agent 身分驗證」
- **agent 身分驗證**：core 在開 session 時發 token，以 token 認出 agent
    - 不再採用 `X-Uran-Agent` 的值
    - 限制：共用容器與 UID 的 session 可從 `/proc` 讀到彼此的 token
    - 要防惡意程式需搭配「Environment 的檔案與網路隔離」
    - 等到需要角色與 ACL、核准綁定 agent 身分，或稽核歸屬要當證據時再做
- **GitHub connector 的 PR 與 Issue**：讀 PR、Issue 與 CI 狀態，留言、審查、回覆討論串、更新 Issue
    - WebUI 的 GitHub 頁，與由 PR、Issue 自動建立任務
- **daemon 監督**：core daemon 交給 launchd 或 systemd user service，開機啟動、當掉重啟
- **更多 GitLab 範圍**：commit message 以 commit 與使用者的關聯判斷信任
    - 大 MR 另以變更行數判斷
    - 每個專案各自的 `allow` 開關與唯讀專案
    - 固定回覆的語言可設定
    - 跨任務延續 agent 的對話
- **GitLab 頁區分 bot 與使用者本人**：「我的 GitLab」的「我」目前就是 bot；之後可設定使用者本人的帳號，以本人身分列出待辦
- **GitLab 頁的更多功能**：清單顯示各類型 Open 的數量；詳細的 uran 分頁列出 bot 的 draft note；在討論串上「交給 Agent 回覆」(`propose_reply` 指定回覆的討論串)；「我的 GitLab」貼上 MR、Issue 網址直接指派
    - 以本人身分發出更新需要另一個權限較大的 token，要另外決定
- **CI 回饋**：pipeline 失敗時建立任務，交給推送的 Agent
    - 狀態與 log 以 `read_reports` 讀取
    - job log 不可信，自動修復次數有上限，超過要使用者核准
- **review 的進階報告**：`read_reports` 另讀 code quality 與 SAST 結果
    - 前提是找到公開 REST API 以外的取得方式
- **套件文件查詢**：agent 經 connector 查詢 Context7 的套件文件，預設關閉
    - 查詢寫入稽核並有長度與頻率上限，回傳的文件標為不可信
    - Context7 是新的外部端點，啟用前要使用者核准
- **磁碟配額與清理**：WebUI 顯示磁碟用量，超過門檻時警示
    - CLI 與 WebUI 可清除已完成任務的 repo
    - repo 有未推送或未提交的變更時拒絕清除
- **多層 agent**：agent 以 `delegate`、`report` 分派子任務
    - 子任務權限為父任務與角色的交集
    - `request_approval` 先交給上層 agent
    - 子樹有預算與可自訂的核決權限表
- **Environment 的檔案與網路隔離**：每個 Environment 各自一個 internal network
    - 容器只掛它的 Agent 的資料夾
    - agent home 與 `~/.claude` 各自一份
    - 有了 agent 身分驗證後，`list_agents` 不再公開任何 session id
- **主機端防護**：workspace 內 repo 的 `.git` 設定與 hooks 唯讀，或 session 結束時比對並警告
    - 使用者 hooks 改由 managed 設定提供
- **WebUI 第二階段**：Portia 套件請求的 widget、PWA manifest、報告、任務樹
- **WebUI 的授權聲明**：「關於」顯示 uran binary、titania 伺服器與前端的第三方授權
    - 建置時內嵌，顯示時不連外部
- **靜態資料加密**：加密主機上的敏感資料：對話紀錄、`tasks.db`、主機稽核、秘密
    - 要先決定金鑰位置：`~/.uran/secrets/` 的檔案、macOS 鑰匙圈，或 `uran start` 時輸入的密語
    - 限制：agent home 內 claude 的對話歷史是明文，`--resume` 要讀它
    - 限制：擋不住 WebUI 被攻破與執行中的 daemon 被攻破
- **主機 MCP**：給使用者自己的 Claude，只開放唯讀與「請求」類的 tool
    - 核准仍在 CLI 或網頁
- **MCP Server**：在容器內執行的 (stdio)；OAuth 的登入資料依 Environment 分開
- **更多 connector**：Slack、webhook，以及 GitLab 的 reaction 與處理結果通知
- **oberon 寫入範圍**：不再讓 oberon 掛整個 workspace
- **egress body 稽核**：Ariel 以 `ssl_bump` 與 ICAP 記錄 request header 與 body
    - 稽核失效時拒絕
    - 遮蔽認證 header，body 上限 100 MB，不稽核回應 body
- **egress 路徑過濾**：egress 白名單可加路徑，例如 `github.com/myorg/*`
    - 比對前正規化路徑，不符時拒絕
    - 只攔截有路徑規則的網域，agent 容器要信任 uran 的 CA
    - 限制：certificate pinning 的工具在攔截的網域會失效
- **API gateway**：Envoy 依 method 與路徑放行，token 不交給 agent
- **review 的逐筆判定**：`checkout` MR 時的 `SINKS.md` 有位置沒判定時，拒絕 `review`
- **taint 分析**：Opengrep 追蹤使用者輸入到 `uran-sinks` 的類別
    - 規則來源與授權確定後再做
- **osv-scanner**：CI 從 github.com 下載固定版本並驗證 sha256
    - 補上 GHSA 與 OSV MAL 資料
- `uran tool`：登記單一 binary 工具
    - 建置 agent image 時以 https 下載並驗證 SHA-256，不符時建置失敗
    - 風險：信任只來自使用者提供的雜湊
- **自訂 image**：使用者提供 `Containerfile`、換 base 為 Debian 或 Ubuntu、加安裝指令、Alpine
- **分發**：Homebrew、預建 image 並驗證簽章
- **套件學習模式的相依分組**：審查時依相依關係分組，Portia 要記錄每個版本的相依清單
- **PyPI lock 檔的網址**：lock 檔保留上游網址，在 uran 以外也能用
    - 前提是客戶端支援改寫 host

## 待查

`agent.telemetry = true` 時，feature flag 控制的功能仍無法使用，例如 Advisor。

- **statsig 等 feature flag 的 host 被 egress 擋下**：以真實 session 執行 `uran audit --section denied` 找出被擋的 host
    - 新的外部端點要使用者核准
- **組織的 server-managed settings 強制 `DISABLE_TELEMETRY`**
