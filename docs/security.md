# 安全

uran 假設 agent 不可信：容器內的程式可能被 prompt injection 操控。防護分成下列幾層，元件與網路見 [architecture.md](architecture.md)。

| 層 | 擋住什麼 |
|---|---|
| 容器隔離 | agent 碰不到主機，也讀不到資料目錄的設定與秘密 |
| 網域與套件白名單 | agent 連不到白名單外的網站與套件 |
| 唯讀的 managed 設定 | agent 改不了 Claude Code 的規則與權限 |
| core 的再驗證 | 偽造或越權的 MCP 請求 |
| 核准關卡 | 沒有使用者同意的高風險操作 |
| 稽核 | 事後追查連線、套件與 tool 呼叫 |

## 信任邊界

| 邊界 | 內側 | 外側 | 隔開的方式 |
|---|---|---|---|
| agent 容器 | 不可信的 agent | 主機 | internal network，外部名稱的 DNS 查詢會失敗 |
| | | | cap_drop ALL、非 root |
| | | | 設定唯讀掛載，建立後驗證掛載配置 |
| | | | 可寫的掛載只有 workspace、agent home 與 Claude 狀態目錄 |
| | | | 「讓 Agent 修改」生效中另加 Environment 的 Claude 設定複本 |
| Environment | 一個 Environment 的 agent | 其他 Environment 的網路與套件 | 各自的容器，程序互不可見 |
| | | | 各自的固定 IP |
| | | | egress、portia 依 TCP 來源 IP 套用該 Environment 的白名單 |
| | | | agent 沒有 `NET_ADMIN`，換不了 IP |
| | | | 固定 IP 不在動態範圍 `10.231.0.128/25` 內 |
| | | | 只隔開網路與套件：workspace、agent home、`~/.claude` 與 `/mirrors` 是同一份掛載，見[已知風險](#已知風險) |
| workspace | agent 的寫入 | 主機上的工具 | 只有設定的 workspace，不碰使用者的其他專案 |
| | | | 根目錄的 `CLAUDE.md`、`CLAUDE.local.md`、`.claude` 以唯讀空檔佔住 |
| | | | 其中的 repo 與 `.git` 設定只在容器內操作 |
| `uran forward` | agent 的服務 | 主機瀏覽器 | 使用者主動執行才開 |
| | | | 只綁 `127.0.0.1` |
| | | | 經 `exec` 轉送：容器不發佈 port，agents 仍是 internal |
| | | | **放寬**：頁面由 agent 控制、在主機瀏覽器執行 |
| | | | 開啟期間可經瀏覽器繞過 egress 白名單與稽核，送出或帶入資料 |
| | | | 也可對主機上其他 localhost 服務發請求 |
| 資料目錄 | 設定、秘密 | agent | 秘密、設定、狀態不掛給 agent |
| | | | 可寫掛給 agent 的只有 `agent/home`、`agent/claude` |
| | | | 「讓 Agent 修改」生效中另加 `build/claude/<Environment>/edit/` 的複本 |
| | | | 唯讀掛給 agent 的只有 `claude/`、`agents/`、`environments/<自己的 Environment>/CLAUDE.md`、`mirrors/` |
| | | | 以及 `build/` 內 uran 產生的設定 |
| | | | `agents/` 含所有 Agent 的 Tool 權限 |
| | | | 建立後以 mountinfo 驗證，見[掛載](configuration.md#掛載) |
| | | | 不可與 workspace 重疊 |
| egress | agent | 網際網路 | 網域白名單，deny by default |
| | | | 每個 Environment 的固定 IP 對應自己的白名單 |
| | | | 動態位址用全域白名單 |
| | | | 其他來源沒有放行規則 |
| | | | access log 送稽核 |
| 稽核 | 稽核資料 | agent | volume 不掛給 agent |
| | | | agent 連不到 Squid log 的接收端 |
| portia | 公有與使用者設定的私有套件 registry、私有 registry 的憑證 | agent | agent 只能經 Portia 取得白名單內的套件，只限 GET、HEAD |
| | | | 白名單依來源 IP 對應 Environment 的 `[[clients]]`，`X-Forwarded-For` 不影響 |
| | | | agent 拿不到憑證，也不能指定上游或目的地 |
| | | | 私有 registry 只有 portia 連得到，不經 egress，白名單不變 |
| | | | Portia 被攻破時可用憑證讀取那些 registry |
| miranda | agent 的 MCP 請求與 hook 回報 | core | miranda 只做格式檢查，不持有秘密、不連外 |
| | | | core 經 `exec` 連入，不經網路 |
| | | | core 再次驗證每個請求 |
| oberon | GitLab 的內容、bot token | agent、core | agent 連不到 oberon：不開 port、不接 agents |
| | | | oberon 送來的任務在 core 再驗證一次，core 沒有 token |
| | | | oberon 從不在 agent 的 repo 執行 git，只以 `file://` fetch |
| | | | push 後只寫 agent repo 的 `refs/remotes/origin/<分支>` 一個 ref 檔，逐層以 fd 開啟、不跟隨 symlink |
| | | | 根檔案系統唯讀，暫存在私有 tmpfs |
| | | | 可寫的只有 workspace 與 `~/.uran/mirrors` |
| | | | 被攻破時可用 bot token 讀寫 GitLab、寫入 workspace 與 mirror |
| | | | 但碰不到主機、容器引擎與其他秘密 |
| oberon-github | github.com 的公開內容 | core、主機、agent | 一次性容器，不持有 token，不掛 workspace、mirror |
| | | | 只連 `github.com`，只寫出一般檔案到這一次的輸出目錄 |
| | | | 內容由 core 檢查並經使用者確認才寫入 Claude 設定 |
| | | | 被攻破時只能改變這一次取得的內容 |
| titania | 瀏覽器的請求、網頁 session | core、主機 | titania 沒有網路：`network_mode: none` |
| | | | 不掛資料目錄 |
| | | | 不持有秘密，只有記憶體中的密碼雜湊與 TLS 私鑰 |
| | | | 連線由 core 監聽 `127.0.0.1`、`[::1]`，再經 `exec` 轉送 |
| | | | `web.hostname` 只改 Host、Origin 比對的名稱，不改監聽位址 |
| | | | 控制通道由 core 建立 |
| | | | core 只接受 op 白名單，並再驗證每個請求，見 [WebUI](web/README.md#權限) |
| | | | 可改日常設定與寫入 Secret |
| | | | `workspace`、`gitlab.url` 只能提出，要在終端機以 `uran confirm` 套用 |
| | | | 系統頁、Agent 的程序與 log 由 core 以固定參數的容器指令讀取，輸出視為不可信 |
| | | | 來源是 agent 容器內的 `/proc`、`compose logs`、唯讀無網路的 `audit-report` |
| | | | agent 容器內固定 `PATH=/usr/bin:/bin` |
| | | | 有時間與位元組上限，超過時終止整個程序群組 |
| | | | 輸出會遮蔽秘密、清除控制字元、截斷 |
| | | | Prospero 紀錄的關鍵字比對在遮蔽後的資料上做，不能以關鍵字探測秘密 |
| | | | 秘密經 stdin 交給無網路的一次性報表容器 |
| | | | session cookie 不分 port，會被送給同一個名稱的其他伺服器 |
| | | | 預設的 `uran.localhost` 與 `localhost`、`127.0.0.1` 不同 site，`uran forward` 印出的 `127.0.0.1` 頁面收不到 |
| | | | cookie 單獨外洩無法使用 |
| | | | 每個 API 都要另帶只存在 WebUI origin 的 CSRF token，見 [WebUI](web/README.md#請求檢查) |
| 核准 | agent 的高風險操作 | GitLab、白名單、其他 agent 的任務 | 只有使用者能核准：主機上的 `uran approval approve`，或登入 WebUI 後的「核准」 |
| 權限詢問 | [對話](web/chats.md#權限詢問)中 Agent 的 tool 呼叫 | Tool 權限 `ask` 之後的操作 | 只有登入 WebUI 的使用者能回答，只對那一次呼叫生效；Auto 與不受信任的任務不詢問，一律拒絕 |
| | | | `deny` 規則不經過詢問；逾時、停止、daemon 重啟都視為拒絕 |
| | | | 詢問只接受來自對話所屬 Environment 的固定 IP 與主機紀錄中的 session |
| 對話紀錄 | Agent 的輸出、tool 的輸入與結果 | 瀏覽器 | 存在主機 `~/.uran/state/chats/`，權限 0600，存入前遮蔽秘密 |
| | | | 前端只以純文字與既有的 markdown 規則顯示 |
| | | | agent 只能請求與查詢狀態 |
| Task List | 可能來自他人的任務內容 | agent、使用者的終端機 | agent 的 tool 說明要求把任務當作資料 |
| | | | `uran task list` 輸出前清除控制字元 |
| | | | agent 之間沒有隔離，身分可偽造，見[已知風險](#已知風險) |
| WebUI 的轉送、永久轉送 | Environment 容器內的服務 | 主機瀏覽器 | 只綁 `127.0.0.1` |
| | | | 主機 port 同容器 port，限 1024 以上 |
| | | | 不可是 WebUI 的 port `web.port` |
| | | | 經 `exec` 轉送 |
| | | | 暫時的轉送：使用者在 WebUI 確認後才開，稽核記 `loosening: true` |
| | | | 暫時的轉送最長 480 分鐘、同時 8 個，只在 daemon 的記憶體 |
| | | | 永久轉送是 Environment 的 `forwards`，由 WebUI 確認、`uran env set … --yes` 開啟，或由 agent 申請、使用者核准 |
| | | | daemon 啟動時與每 30 秒恢復永久轉送，直到從設定移除 |
| | | | **放寬**：同 `uran forward`，永久轉送在 uran 執行期間一直開著 |

## 憑證

| 項目 | 設計 |
|---|---|
| GitHub | 預設不在 egress 白名單 |
| | 需要時由使用者 `uran network allow github.com` 並 `uran secret set github` |
| | 一把 fine-grained PAT，只提供給 `https://github.com` |
| | 預設分支以 GitHub ruleset 保護 |
| `gh` CLI | 不提供 |
| | 白名單不含 `api.github.com` |
| Claude | API key 或 OAuth token 放進 agent 容器 |
| | 同 uid 的程序都看得到 |
| GitLab | bot token `gitlab-bot-token` 只交給 oberon |
| | core 在控制通道的 `init` 交付 |
| | token 只在 oberon 的記憶體中，不在環境變數、檔案、image、log |
| | 連線中斷就丟棄 |
| | agent 拿不到：clone 與留言都由 oberon 代為執行 |
| WebUI | `web.hostname` 是 `localhost` 或 `*.localhost` 時由 uran 的本機 CA 簽發，見 [WebUI](web/README.md#設定與資料) |
| | `uran web cert` 的自備憑證存在 `~/.uran/tls/web-custom.*`，私鑰 0600 |
| | 自備憑證在 `init` 交給 titania |
| | titania 確認 SAN 涵蓋 `web.hostname`、私鑰與憑證配對 |
| oberon-github | 不持有 token，只取公開 repo |
| 私有套件 registry | 憑證 `registry-<名稱>` 只交給 portia |
| | core 寫到 `build/config/registry/`，唯讀掛進 portia 容器 |
| | 不在環境變數、`portia.toml`、image、稽核、log |
| | agent 與其他容器沒有這個掛載 |
| | Portia 只把它附在該 registry 範圍內的請求，見 [moons/portia/docs/architecture.md](../moons/portia/docs/architecture.md#安全設計) |
| 秘密存放 | `~/.uran/secrets`，權限 0600，只能寫入，不能讀出 |

## 已知風險

v0 接受以下風險。改善項目見 [roadmap.md](roadmap.md)。

| 風險 | 說明 |
|---|---|
| 白名單網域可外洩資料 | 只能稽核，無法完全阻擋 |
| 移除網域不切斷既有連線 | egress 以重新載入套用白名單，移除前已建立的 CONNECT tunnel 到關閉前仍可使用 |
| | 新的連線立即依新白名單判斷；要立刻切斷時 `uran restart` 或重建 egress |
| Claude 認證、GitHub token 對 agent 可見 | 可撤銷重發 |
| | 以 API key hash 稽核偵測冒用 |
| agent 共用 workspace、home 與 db | 同一個 Environment 的 agent 共用容器，看得到彼此的程序 |
| | 所有 Environment 的容器都掛同一個 workspace、agent home 與 `~/.claude`，`~/.claude` 含登入狀態 |
| | 任何 agent 看得到、改得到其他 agent 的資料夾，各自擁有只是約定 |
| | 也能在別人的資料夾寫入 `CLAUDE.md`，那是那個 agent 的記憶，之後的 session 都會讀到 |
| | 共用 db 時可互讀 |
| Environment 只隔開網路與套件 | 所有 Environment 的容器在同一個 `agents` 網路 |
| | 白名單較窄的 agent 可以連到別的 Environment 的容器，經對方的白名單送出 |
| | 例如請那邊的 session 開一個轉送的程式 |
| | 白名單較寬的 Environment 中的 agent，可以讀取其他 agent 寫進 workspace 的資料並送出 |
| | 把 agent 移到較寬的 Environment 算放寬：`uran env assign` 要加 `--yes`，WebUI 存檔時稽核記 `loosening: true` |
| 組織的 server-managed settings | 優先順序最高，Claude Code 只採用它而略過 uran 的 managed 設定檔 |
| | 這時 `/status` 顯示 skipped |
| | deny、ask、hooks、statusLine 改由 `--settings` 這一層生效 |
| | 組織設了 `allowManagedHooksOnly` 或 `allowManagedPermissionRulesOnly` 時這一層也被忽略 |
| | 組織的 `env` 逐個變數優先：OTel 變數被蓋掉時稽核改用 `agent.audit_source = "hook"` |
| | agent 可在容器內不帶 `--settings` 另開 claude，此時只剩容器層的限制 |
| Tool 權限不是安全邊界 | Agent 的 Tool 權限以 `claude --settings` 帶入 session |
| | agent 可在容器內不帶它另開 claude |
| | 安全規則在唯讀的 managed-settings 與 core 的檢查 |
| agent 身分可偽造 | `X-Uran-Agent`、`X-Uran-Session` 沒有認證，v0 沒有 ACL |
| | agent 可在 Bash 以其他名稱呼叫 miranda，claim、完成或轉移任務 |
| | session id 由 `list_agents` 列出，可冒用別的 session 回報用量 |
| | WebUI 對話的回合與 Auto 在同一個 Environment 時，可冒用 Auto 的 session id 操作 Auto claim 的 GitLab 任務 (API key 多人時)；兩者都是 `claude -p`、相同的容器環境 |
| | 「只有 claim 的 agent 能完成」、「直接 claim 只限符合自己規則的任務」只防誤操作，不防惡意 agent |
| supervisor 可被冒用 | 同上，任何 agent 可用 supervisor 的名稱呼叫 `guide`，對被監督 Agent 送建議 |
| | 也可用被監督 Agent 的名稱先取得建議再確認送達，讓建議不送給它 |
| | 這時總覽仍顯示為已送達 |
| | 建議只進入對方的 context，不改權限、任務、managed 規則與核准關卡 |
| | 被監督 Agent 的 session 也可以不取走建議 |
| | 或改寫 hook 的時間紀錄，讓 tool 呼叫之後不取建議 (使用者送出 prompt 時仍會取) |
| 誘餌檔可被察覺 | agent 看得到 root 的 watcher 程序與誘餌所在的目錄，可以刻意避開 |
| | 只偵測碰到誘餌的行為，例如搜尋整個檔案系統的秘密，不是存取控制 |
| | agent 讓 watcher 的事件延後或遺失時不保證偵測得到，例如塞滿 inotify 佇列 |
| 配額可偽造 | 同用量：statusLine 與回合輸出的 `rate_limit_event` 都由 agent 容器產生；只用於顯示 |
| 用量可偽造 | hook 的回報由 agent 容器送出，可偽造、灌資料或不送，只用於統計 |
| | 同一個 transcript 的回報以鎖序列化，正常情況下每段 token 只送一次 |
| | 灌資料的上限是每個 agent 每分鐘 600 筆 |
| | WebUI 在 Auto 執行超過 2 分鐘卻沒有任何回報時警示 |
| 主機端執行 | agent 可改 workspace 內的 `.git/config`，例如 `core.fsmonitor` |
| | 也可改 hooks、`Makefile`、scripts |
| | 在主機對其中的 repo 執行 `git` 或 IDE，就可能執行 agent 寫入的指令，只在容器內操作 |
| 外部內容進入有權限的 agent | `CONTEXT.md` 只放 trusted_users 寫的文字 |
| | 但 repo 的程式碼、保留的 `CLAUDE.md`、`CONTEXT-untrusted.md`、`allow_untrusted_creators` 的任務都可能含 prompt injection |
| | `CLAUDE.md` 依 `gitlab.repo_claude.keep` 保留，預設保留，managed 規則要求只當專案慣例參考 |
| | `CONTEXT-untrusted.md` 只在 `include_untrusted` 時提供 |
| | agent 能寫 workspace、持有 GitHub token、能經 MCP 留言、push、開 MR，這些都經清洗與檢查 |
| sparse-checkout 可被 agent 關閉 | 排除設定在 agent 可寫的 `.git` |
| | managed deny 擋常見寫法，但字串比對擋不住所有寫法 |
| | 例如 config key 大小寫混寫、`git show` 重導向 |
| | 被關掉或還原的 repo，之後在同一路徑的 checkout、clone 會被拒絕，要改用新路徑 |
| | 但已在工作目錄的檔案仍可被讀取 |
| | 精確排除清單處理通用規則比對不到的變形，例如 `ſ`，涵蓋 uran 交付過的分支與 MR head |
| | agent 自行 checkout 未經 uran 交付的 ref 時，只有通用規則保護，例如歷史中的 commit、之後 fetch 的新分支 |
| | repo 的 hooks 仍可能被載入 |
| | 未啟用 `allowManagedHooksOnly`，因為它也會停用使用者自訂的 hooks |
| C# LSP 執行 repo 的程式 | `agent.lsp` 有 `csharp` 時，打開 C# 專案就會執行 MSBuild 與專案內的 target |
| | `uran agent` 的 session 處理不受信任的 MR 時也一樣 |
| | 只有 Auto 處理 `untrusted` 任務的 session 不載入 C# LSP |
| | 程式以 agent 的身分在容器內執行，受容器與 egress 的限制 |
| bot 觸發自己 | `bot_username` 加入信任名單時，agent 的輸出會成為下一個 agent 的可信指示 |
| | 這些輸出包括留言、MR 描述、觸發 label |
| | 被 prompt injection 時可能沿著任務鏈傳下去 |
| | 鏈超過 3 層需核准 |
| | GitLab 不會為自己的動作建立 To-Do：bot 帳號與使用者同一個時，只有 label 觸發有效 |
| Auto 無人看管 | Auto 開啟期間，agent 不經人確認就處理符合規則的 MR、Issue 與任務 |
| | 留言、push、開 MR 依 `allow` |
| | 被 prompt injection 時沒有人即時發現 |
| | 不受信任的任務先經核准 |
| | 核准關卡不變 |
| | 有期間、並行數與每個任務的時間上限 |
| 核准關卡 | `gitlab.approval.push_ci = auto` 時，agent 改 CI 設定不經人確認就推送並觸發 CI |
| | `approve = auto` 時，bot 的 approve 直接計入合併規則 |
| | `gitlab.allow.approve` 預設關閉 |
| | 開啟且 `approve = ask` 時，每次都要使用者核准，核准後 bot 的 approve 計入合併規則 |
| push 觸發 CI | agent push 的程式會在 GitLab CI 執行 |
| | 改 CI 設定需要核准，但測試或 build script 本身也會執行 |
| | 敏感的 CI 變數請設為只在受保護分支提供，因為 bot 分支不受保護 |
| draft note 送出後公開 | GitLab 的 draft note 沒有 internal：`gitlab.mr.comment_draft` 的留言送出後是一般留言，`comment_visibility = internal` 不適用 |
| | WebUI 的「全部送出」只逐則送出清單上看過的 draft note (最多 20 則)，檢視後才新增的不送出 |
| | oberon 送出前重新列出，有一個 id 不屬於這個 MR 就整批拒絕 |
| | 超過 20 則時不能一次送出：先刪除，或在 GitLab 上分批送出 |
| | 任務結束後 draft 保留：取消、失敗或被取代的任務留下的可能是過時的審查意見；清單標示來源，全部送出前列出不屬於本任務的 |
| | 來源只是 core 的任務事件，標示錯誤不影響送出的範圍 (仍只送清單上看過、屬於這個 MR 的) |
| | 中途失敗時停止，回報已送出 n／N 與原因 (任務事件 `drafts published n of N`)；GitLab 回 5xx 的那一則可能已送出，不自動重試 |
| 回覆的預覽 | Agent 寫的 markdown 在 WebUI 渲染：不解析 HTML、不顯示圖片、只有 `https:` 的連結，不用 `innerHTML` |
| | 預覽與 GitLab 的渲染可能不同，發出前仍經清洗 |
| 秘密比對只是輔助檢查 | 留言只比對已知秘密的原文、base64、hex 與 key 形狀 |
| | push 在每個位置比對指紋與 key 形狀 |
| | 分散到多行、其他編碼的秘密可繞過 |
| | 大的 push 核准後一次最多可推 5000 個 commit，影響變大 |
| push 與任務脫鉤 | agent 可經任何自己 claim 的 GitLab 任務，push 到自己登記的任何 repo 的專案 |
| | branch_prefix、秘密比對、CI 核准仍適用 |
| | `link_repo` 本來就能隨時建立任務，實質範圍不變 |
| | 但 push 的稽核事件記在那個任務，不一定是目標專案的任務 |
| 轉移不一定經使用者核准 | `transfer_task` 在對方有執行中的 session，或任務符合它的規則時直接轉移 |
| | 被 prompt injection 的 agent 可能把任務交給別的 agent |
| | 核准綁定 agent，不會隨任務轉移沿用，所以不構成繞過核准關卡 |
| push 到別人的 MR | 核准後 agent 可 push 到別人開的 MR 的來源分支 |
| | 該 MR 會出現 bot 的 commit 並觸發 CI |
| | 限制見 [GitLab connector](gitlab/architecture.md) 的 push |
| 範圍外的 MR | `read_mr` 核准後，agent 讀得到範圍外、bot 看得到的 MR 內容 |
| | 同一個任務內可重複讀 |
| | 內容不可信 |
| 範圍以 oberon 回報的路徑為準 | core 沒有 GitLab token，群組範圍依 oberon 回報的專案路徑判斷 |
| | oberon 被攻破時可以偽造 |
| oberon 可寫 workspace 與 mirror | 交付 repo 需要寫入權 |
| | 被攻破的 oberon 可改寫任何 agent 的資料夾與 mirror 的內容，agent 之後 fetch 或 checkout 時會讀到 |
| | 寫入 workspace 時不跟隨 symlink，agent 換掉上層目錄也寫不到 `/mirrors` 或 workspace 外 |
| | agent 搬走目錄時，最壞落在 workspace 內的其他位置，agent 本來就互相可寫 |
| | 已存在但不是 oberon 建立的 mirror 一律拒絕使用，要使用者刪除後重建 |
| mirror 的物件只增不減 | mirror 的物件不 prune、不 gc，agent 的 repo 以 alternates 借用物件 |
| | 已關閉、合併的 MR 的 `refs/merge-requests/<iid>/head` 在 MR checkout 時刪除，只刪 ref |
| | loose object 或 pack 過多時在背景 `repack --keep-unreachable`：只合併成 pack，不刪除物件 |
| | GitLab 上刪除的分支、被 force-push 覆蓋或管理員清除的 commit 仍留在 `~/.uran/mirrors`，例如誤推的秘密 |
| | 所有 agent 知道 SHA 就讀得到 |
| | agent 的 repo 在下次 `git fetch origin` 之前仍有舊的 `origin/<branch>` |
| | 磁碟用量只增加 |
| | 要清除或回收空間時，停止服務後刪除整個 mirror |
| | 以它為 alternates 的 repo 會因此失效 |
| checkout、clone 排隊時 core 逾時 | 同一個專案的 mirror 一次只有一個 fetch |
| | 排隊等 lock 的時間加上 fetch 可能超過 core 的 600 秒 |
| | 這時 core 回報逾時而不登記 repo，oberon 仍會完成交付 |
| | agent 以同一路徑重試時得到 `created: false`，不改動 repo，並完成登記 |
| agent 讀得到所有 mirror | `/mirrors` 整個唯讀掛給 agent |
| | 每個 agent 都讀得到任何曾被 checkout 或 clone 的專案的所有分支與 MR head，包括不是指派給自己的 |
| | 範圍以 `gitlab` 的設定為上限 |
| 寫入 GitLab 的重送保護 | 內容相同的留言與開 MR 30 分鐘內不再送出 (core 的記憶體，daemon 重啟即忘記) |
| | 不分 agent：兩個 agent 在同一處送出完全相同的內容時，後者拿到前者的結果 |
| | 結果不明 (逾時、GitLab 可能已套用) 的不再送出，要看 GitLab 確認 |
| reviewed 的 reviewer 狀態 | `gitlab.mr.comment_draft` 關閉時以 `bulk_publish` 送出審查並設定 Reviewed 狀態，需要 GitLab 支援 |
| | 不支援的版本只會發出留言 |
| | 送出前清除 bot 在該 MR 的殘留 draft |
| | bot 與使用者是同一個帳號時，使用者在該 MR 未送出的 draft 也會被刪除，清除後到送出之間新增的會一起送出 |
| | `comment_draft` 開啟時只以單則 publish 送出自己建立的那一則，不設 Reviewed 狀態；agent 並行建立的 draft 留給你 |
| 回覆不重試 | `propose_reply` 核准的回覆只在確定沒有送到 GitLab 時重試 |
| | 確定沒送到：oberon 未連線，或 oberon 在回覆標示 `retry` (未初始化、限流、連不上 GitLab、送出前期限已到) |
| | 逾時、連線中斷、GitLab 回 5xx (可能已貼出) 或被拒絕時改為 `denied`，任務事件記 `reply_failed` 與原因 |
| | daemon 在發送途中結束時，下次啟動同樣改為 `denied` 並記 `reply_failed` |
| | 發出前重查條款限制：停止處理 GitLab 任務時暫停 (保持核准到過期)，觸發者已不在信任名單時改為 `denied` |
| | 結果不明時可能其實已貼出，或其實沒有：請到討論串確認，不會重複貼出 |
| 大 MR 是成本關卡 | GitLab 尚未計算檔案數時不算大 |
| | 核准後交付的是當下的 HEAD |
| | 進行中的任務收到新的觸發直接併入，不重新確認 |
| WebUI 被攻破 | titania 或前端被攻破時，可做所有網頁的日常操作 |
| | 例如核准、放寬白名單與 Environment、放寬 GitLab 與 Auto 設定、開啟 Auto、開始套件學習模式、開啟轉送 |
| | 也可改寫 Agent 的 Tool 權限、`CLAUDE.md` 與使用者層級的 `CLAUDE.md`、`settings.json` |
| | 高風險欄位的確認也在網頁 |
| | 可開始[對話](web/chats.md)、在 Tool 權限內指揮 Agent、替你回答權限詢問 |
| | 可讀取所有對話的內容，含 Agent 讀到的程式碼與 GitLab 內容 |
| | 可新增私有套件 registry、套用放寬的設定遷移 |
| | 可讀取遮蔽後的 log 與 agent 的程序指令列，daemon log 含主機路徑 |
| | 可覆蓋 Secret，也能攔截之後在網頁輸入的 Secret |
| | 可經使用者的瀏覽器送出它讀得到的資料 |
| | 讀不到已存的秘密，做不到 CLI 才有的操作 |
| | `workspace`、`gitlab.url` 需要終端機確認 |
| 本機 CA | 使用者信任 uran 的本機 CA |
| | CA 有名稱限制，私鑰外洩也只能簽 `localhost` 與 `*.localhost` |
| | titania 持有 `web.hostname` 葉憑證的私鑰 |
| | titania 被攻破時，本機其他程式可能拿它冒充 `https://<web.hostname>:<任意 port>` |
| WebUI 的自備憑證 | titania 持有自備憑證的私鑰 |
| | 被攻破時可能被拿去冒充該憑證涵蓋的名稱 |
| | 請用只涵蓋 WebUI 名稱的憑證 |
| WebUI 的自訂網域 | 指以公開 DNS 指到 `127.0.0.1` 的名稱 |
| | DNS 或註冊商帳號被盜者可取得合法憑證 |
| | 再以 DNS rebinding 操作 WebUI，等同 WebUI 被攻破 |
| | 請用 `*.localhost`，或 `/etc/hosts` 對應的 `.test` |
| 加入的 plugin、hook | `uran claude add` 加入的 hook 與 plugin 的 hook、MCP server 在每個 agent 容器內執行 |
| | 寫入前列出內容，含這些時要完整輸入來源的 repo，本機路徑則輸入 `yes` |
| | `uran agent --edit-claude` 與 WebUI 的修改以字面比對引用的路徑，見[設定](claude-settings.md#uran-agent---edit-claude)：以變數、指令替換或編碼組出的路徑偵測不到，被執行的 `.md` 改了也只要輸入 `y` |
| | uran 不審查程式內容 |
| | GitHub 的來源以 commit SHA 固定，確認過的內容不會被之後的 push 改變 |
| | commit SHA 不保證出處 |
| | GitHub 的 fork 共用物件，上游 repo 的網址也取得到只在 fork 裡的 commit |
| | `uran claude add` 會提示，SHA 要來自信任的地方 |
| 套件學習模式 | 期間 agent 可下載任何套件 |
| | 期間最長 60 分鐘，Portia 端上限 24 小時 |
| | 到期由 Portia 自行恢復阻擋 |
| | 結束後確認才加入白名單 |
| 私有套件 registry 的順序：dependency confusion | 公有 registry 排在私有之前時，任何人可在公有 registry 註冊與私有套件同名的套件取代它 |
| | 把公有排到前面要加 `--yes` |
| | 私有在前時，私有 registry 回 401、403、5xx 或逾時會讓安裝失敗並回 502，不改用公有的同名套件 |
| | 但私有 registry 以 404 回應驗證失敗時，Portia 無法與「沒有這個套件」區分，仍會往下查 |
| | 白名單內的名稱才會被查詢 |
| | 但學習模式期間任何名稱都會依序查詢各上游，名稱也會送到私有 registry |
| 私有套件 registry 的連線 | Portia 可連到使用者設定的區域網路主機 |
| | agent 可經 Portia 對該 registry 的路徑前綴之下發出帶憑證的 GET |
| | 只限白名單內、路徑結構合法的套件，不轉送 query |
| | agent 因此讀得到該帳號能讀的白名單內套件 |
| | 索引 API 只允許 npm 的 `-/ping`，且不附憑證 |
| | 帳號資訊 `-/whoami`、`-/npm/v1/user`、`-/npm/v1/tokens` 都拒絕 |
| | 搜尋也拒絕，因為它會列舉私有套件 |
| | 上游不可為本機、含雲端 metadata 的 link-local 或 uran 自己的服務 |
| | 以 DNS 名稱設定時，Portia 在每次連線時剔除解析到本機、link-local、metadata 的位址，全部被剔除就不連線 |
| | 名稱解析到 uran 自己服務的內部位址 (私有網段) 不會被擋：與區域網路的 registry 無法區分 |
| | 憑證請用唯讀、只限該 repository 的帳號 |
| | `--allow-http` 時憑證以明文經過區域網路 |
| `uran db forward` | 使用者主動執行才開，只綁 `127.0.0.1` |
| | 經 `compose exec` 接到 db 容器內的 5432 |
| | db 仍只在 internal 的 agents |
| | 用 agent 帳號：非 superuser，只能用 `agent_db` |
| | 資料由 agent 寫入，GUI 工具中不要執行不明的 SQL |
| 共用 kernel | 容器隔離的固有限制 |
