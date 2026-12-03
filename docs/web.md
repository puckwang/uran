# WebUI

在瀏覽器查看狀態、處理任務與核准、調整設定與白名單、寫入 Secret、查詢稽核。只在本機以 HTTPS 提供：`https://localhost:1781`。

## 概觀

```
瀏覽器 ──HTTPS──▶ core daemon (127.0.0.1、[::1]:1781，只轉送位元組)
                   │ 每條連線：exec -i uran-titania /titania pipe
                   ▼
                 titania (容器，network_mode: none)：TLS、登入、session、header、前端
                   │ 控制通道：exec -i uran-titania /titania control
                   ▼
                 core：op 白名單、再驗證、執行、稽核
```

titania 被攻破時，能做的只有[權限](#權限)表內的操作；拿不到已存的秘密 (可攔截之後在網頁輸入的 Secret)，也不能連外。

## 前置條件

```sh
uran web passwd                          # 設定密碼 (帳號為 web.user，預設 uran)
uran config set web.enabled true --yes
uran start
uran web trust                           # 顯示信任本機 CA 的指令 (一次性)
uran web open
```

| 條件 | 不符合時 |
|---|---|
| `web.enabled = true` | 不建置、不啟動 titania；已在執行的由 `uran start` 移除 |
| 已設定密碼，且為 argon2id、參數不低於 m=19456、t=2、p=1 | daemon 不監聽，`daemon.log` 記錄原因；titania 由 `uran start` 移除 |
| `127.0.0.1` 與 `[::1]` 的 port 都綁得到 | 都不監聽，記錄原因 |
| 本機 CA 已被信任 | 瀏覽器顯示憑證錯誤 |

啟用後第一次 `uran start` 建置 titania image，前端套件由 `registry.npmjs.org` 以 `npm ci --ignore-scripts` 安裝。

## 行為

範例：在「設定 → 網路白名單」加入 `pypi.org` → core 驗證、寫入 `settings.toml`、重建 egress，寫一筆 `settings_changed` 稽核 (`via: web`)。

### 連線

| 情況 | 結果 |
|---|---|
| `https://localhost:1781` | uran 本機 CA 簽發的 `localhost` 憑證 |
| 其他 Host (含 `127.0.0.1`) | 421 |
| HTTP、TLS 1.2 以下、ALPN 只有 `h2` | 交握失敗 |
| 同時超過 64 條 | 新連線關閉 |

### 登入與 session

| 情況 | 結果 |
|---|---|
| 登入成功 | 回 CSRF token (只在此回應出現)；cookie `__Host-uran-<隨機>`：`Secure; HttpOnly; SameSite=Strict; Path=/` |
| token 保存 | 本分頁的 `sessionStorage`；重新整理沿用，新分頁要重新登入 |
| 帳號或密碼錯誤 | 401 (不分哪個錯)；core 寫 `web_login_failed` 稽核 |
| 同一帳號連續失敗 | 第 n 次 (n ≥ 5) 後等待 2^(n-5) 秒，最多 300 秒；期間 429 |
| 閒置 30 分鐘、登入滿 12 小時 | 401，回登入頁。帶 `X-Uran-Poll: 1` 的背景輪詢不算操作 |
| 登出 | session 刪除；`Clear-Site-Data: "cache", "storage"` |
| titania 重啟、帳號或密碼雜湊改變 | 所有 session 失效 |
| session 超過 32 個 | 最舊的失效 (記 `web_logout`，`reason: evicted`) |

### 請求檢查

| 檢查 | 不符合時 |
|---|---|
| Host 等於 `localhost:<web.port>` | 421 |
| API 的 `Sec-Fetch-Site` 為 `same-origin` (頁面導覽可為 `none`) | 403 |
| 寫入類的 `Origin` 等於 `https://localhost:<web.port>` | 403 |
| 有效的 session cookie | 401 |
| 正好一個 `X-Uran-CSRF`，等於該 session 的 token (`/api/login`、`/api/csp-report` 除外；GET 也要) | 403 |
| 寫入類的 `Content-Type` 完全等於 `application/json` 或 `application/json; charset=utf-8` (CSP 回報：`application/reports+json`) | 415 |
| 帶 `Upgrade`；`X-Uran-Poll` 不是正好一個 `1`；查詢參數缺少、重複或不認得 | 400 |
| body 超過上限 | 413 |
| JSON 不符[資料驗證](#資料驗證) | 400，回傳欄位名稱 |
| method 不在白名單、`OPTIONS` | 405 (不回 `Access-Control-*`) |
| core 拒絕 (例如已在白名單) | 409，回傳原因 |
| core 未連線；逾時 (讀取 15 秒、寫入 90 秒) | 503；504 |

cookie 不分 port，會送給 localhost 的其他伺服器 (含 `uran forward` 的 agent 頁面)；只有 cookie 沒有 token 一律拒絕。

### 安全 header

| Header | 值 |
|---|---|
| `Content-Security-Policy` | `default-src 'none'; script-src 'nonce-<n>' 'strict-dynamic'; style-src 'nonce-<n>'; img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; worker-src 'none'; require-trusted-types-for 'script'; trusted-types 'none'; report-to csp` |
| `Reporting-Endpoints` | `csp="/api/csp-report"` |
| `Cross-Origin-Opener-Policy`、`-Embedder-Policy`、`-Resource-Policy` | `same-origin`、`require-corp`、`same-origin` |
| `Origin-Agent-Cluster` | `?1` |
| `X-Content-Type-Options`、`X-Frame-Options`、`Referrer-Policy` | `nosniff`、`DENY`、`no-referrer` |
| `Permissions-Policy` | 除 `clipboard-write=(self)` 外全部關閉 |
| `Cache-Control`、`X-DNS-Prefetch-Control` | `no-store`、`off` |
| `Server`、`Strict-Transport-Security` | 不送 (HSTS 會作用到所有 `localhost` port) |

`<n>`：每次回應頁面產生的 128 bit 隨機值；`<script>`、`<link rel="stylesheet">` 帶同一個 nonce 與 SRI (`sha384`)。

### 資料驗證

titania 與 core 用同一套規則 (`moons/titania/proto`) 各驗一次；不符合就拒絕，不修正。

| 欄位 | 規則 |
|---|---|
| 所有 JSON | 無未知欄位、重複的 key、型別不符 (`"1"` 與 `1`)；深度 ≤ 8 |
| 帳號 | `[a-z][a-z0-9-]{2,31}` |
| 密碼 | 12 到 128 個字元，無控制字元 |
| 任務標題 | 1 到 200 個字元、非全空白、NFC；無換行與看不見的字元 (控制、bidi、零寬、tag 字元等，清單見 `proto/src/text.rs`) |
| 任務內文 | 0 到 65536 bytes；同上，但允許 `\n` |
| 網域 (加入) | 規則同 `uran network allow`；輸入須已是小寫、前後無空白、不以 `.` 開頭 (子網域以勾選指定) |
| 網域 (移除) | 清單上的原樣，1 到 254 個可見 ASCII 字元 (現在被禁止的舊項目也能移除) |
| 套件 | `npm`、`nuget`、`pypi`；名稱規則同 `uran package allow` |
| ID | 1 到 2^53−1 |
| 設定鍵 | [級別表](#設定)內的鍵，位元組完全相等 (大小寫、空白、多的 `.`、全形字元都拒絕)；一次 1 到 64 個，不可重複 |
| 設定值 | 依鍵的型別：開關 `true`、`false`；數字 0 到 10^9 的整數；文字 0 到 255 個字元 (規則同標題，可為空)；選項只能是列出的值；清單 0 到 100 項，每項 1 到 255 個字元，不含 `,` 與空白；`null` 為恢復預設。core 再以 `uran config set` 的規則檢查範圍與格式 |
| Secret 名稱 | `anthropic-api-key`、`claude-oauth-token`、`github`、`gitlab-bot-token` |
| Secret 值 | 1 到 4095 個可見 ASCII 字元 (不含空白)；錯誤訊息不含值 |
| 稽核查詢 | `source`：`host`、`tasks`；`days` 1 到 90；`q` ≤ 100 個字元 (規則同標題)；`page` 1 到 1000；`size` (每頁筆數) 只能是 20、50、100 |
| 主機稽核篩選 | 同上，另加 `category`：`main` (變更與登入)、`changes`、`logins`、`views`、`all`；`origin`：`all`、`cli`、`web`、`daemon`；`event`：空白或 1 到 64 個 `[a-z_]` (完全相等) |
| Prospero 紀錄 | `kind`：`tools`、`rejected`、`hosts`、`packages` (沒有 prompt)；`agent`：空白或 agent 名稱規則，`hosts`、`packages` 只能空白；其他同稽核查詢 |
| log | `service`：`egress`、`portia`、`db`、`audit`、`telemetry`、`miranda`、`oberon`、`egress-oberon`、`agent`、`titania`、`auto`、`daemon`；`lines`：100、500、1000 |
| auto、學習模式的分鐘數 | 整數 1 到 1440、1 到 60 |
| 學習模式的勾選 | 0 到 500 個不重複的套件，名稱規則同上且不可含 `*` |

顯示 agent 或 GitLab 產生的文字：core 遮蔽秘密 (8 bytes 以上的)；前端只以純文字顯示，看不見的字元換成 `�`。

### 設定

每個鍵的級別由 core 的級別表決定；表外的鍵一律拒絕。恢復預設值 (`null`) 走同一張表。設定改變後下次 `uran start` 套用 (同 `uran config set`)。

| 級別 | 鍵 | 行為 |
|---|---|---|
| 直接改 | `engine`、`agent.memory`、`agent.cpus`、`agent.git_user_name`、`agent.git_user_email`、`agent.image_max_age_days`、`agent.npm_min_age_days`、`agent.telemetry`、`gitlab.*` (`gitlab.url` 除外；含 `gitlab.mr.max_related`)、`auto.*`、`db.enabled` | 儲存即寫入；放寬的變更 (條件同 CLI 的 `--yes`) 不另外確認，稽核記 `loosening: true` |
| 待確認 | `workspace`、`gitlab.url` | 存成提案；在終端機執行 [`uran confirm`](cli.md#uran-confirm) 才套用。與目前值相同 (含未設定時恢復預設) 不建提案 |
| 唯讀 | `web.enabled`、`web.port`、`web.user`、`agent.apt_packages` | 只顯示目前值 |

| 項目 | 行為 |
|---|---|
| 寫入順序 | 全域鎖 → 重讀 `settings.toml` (等待確認的遷移時拒絕) → 驗證全部變更 (一個不合格就全部不寫) → 稽核 (寫不進去就拒絕) → 存檔 → 存提案 |
| 稽核 | `settings_changed`：`op: set` 含每個鍵的 `old`、`new`、`loosening`；提案 `op: propose`、取消 `op: cancel` (都帶 `via: web`、`actor`) |
| 提案 | 每個鍵最多一筆 (新的取代舊的)；全部最多 8 筆；128 bit 隨機 id；1 小時後過期；綁定提出時 `settings.toml` 的 SHA-256，之後設定改變就作廢；套用或拒絕後刪除。存在 `state/web-proposals.json`，不含 Secret |
| Secret | 只接受上面 4 個名稱 (`db-*`、`web-password` 拒絕)；已設定的也直接覆蓋；不能刪除、不能讀出；core 寫入後立即把新值加入遮蔽；稽核只記名稱；titania 不記錄、不回傳值 |

## 介面

### 畫面

| 頁面 | 內容 |
|---|---|
| 登入 | 帳號、密碼 |
| 總覽 | 待處理 (有項目時)、系統、Agent、任務數 (佇列中、處理中、今日完成、今日失敗)、待核准 (動作後緊接 agent 名稱)、最近的主機稽核；widget 標題連到對應頁面；系統與 Agent 的用量表有 CPU、RAM 欄頭，沒有用量資料的 agent 只顯示 —；每 10 秒更新，右上角顯示更新時間與手動重新整理 |
| 系統 | 每個 uran 容器：服務、狀態 (中文)、CPU (長條)、RAM 已用 / 上限 (長條)、Swap (只有 agent)、網路收 / 送、PIDs、Port (截斷時滑鼠移上看完整內容)；沒有值顯示 —；點服務名稱開右側 log 面板 (100、500、1000 行)，開啟時隱藏 Swap、網路、PIDs、Port；操作列另有 auto 與 core daemon 的 log |
| Agent | 頂端 auto 狀態列 (開啟或關閉、剩餘時間、關閉時仍在執行的任務數、24 小時任務數 / 上限、不能啟動的原因與設定頁連結；啟動、停止)；卡片：狀態、目前任務、CPU 與 RAM 長條、背景程序數、待辦數 (未完成的 todo)，沒有用量資料時只顯示 —；`auto-<n>` 加 auto 標籤與任務剩餘時間 (≤ 2 分鐘黃色)；點卡片 (有程序、待辦或交接時) 開右側面板：等待中的交接 (一行一筆：誰請求接手誰的哪個任務，下方為原因)、待辦 (進行中在前、待辦在後；沒有時不顯示)、CPU 與 RAM 圓餅與程序表 (PID、指令、CPU、RAM、時間；按下指令 (滑鼠或鍵盤) 展開完整內容)。todo 與交接唯讀 (由 agent 以 MCP 管理) |
| 任務 | 清單 (標題、狀態篩選)、新增、取消；右側面板另有事件時間軸、GitLab 連結 (新分頁)、跳到稽核的任務事件並帶入 `task=<id>` |
| 核准 | 待核准與歷史；核准、拒絕 |
| 稽核 | 左側選單：摘要、主機、任務事件、Tool、拒絕的操作、網站、套件 (沒有 Prompt)；伺服器分頁。主機：篩選時間、類別 (預設變更與登入)、來源、事件 (輸入框，Enter 或失焦時送出)、關鍵字，表格有來源欄 (CLI、WebUI、daemon)；Tool、拒絕的操作：篩選時間、Agent (下拉，選項為 Agent 頁的 agent)、關鍵字；網站 (只有來源 IP，不能依 Agent 篩選)、套件：篩選時間、關鍵字，可一鍵允許的列有「允許」，已在白名單的顯示「已允許」；套件的版本欄只有版本，拒絕原因為中文。失敗、封鎖、拒絕前有警示圖示 |
| 設定 | 左側選單：一般、Agent、GitLab、Auto、資料庫、WebUI、網路白名單、套件白名單、Secret、版本。每列名稱旁的說明 icon (hover、focus 時顯示做什麼、預設、副作用)；`agent.telemetry` 在 Agent 的「Claude Code」分組 (傳送使用統計)。套件白名單的篩選列上方為學習模式 (與 Agent 頁的 auto 相同的狀態列；開始、結束、結束後勾選加入)；WebUI 另有 session (登出其他 session) 與登入紀錄 (最近 30 天的最新 20 筆；時間、事件 (登入、登入失敗、登出與原因)、帳號)。白名單為表格 (名稱篩選；套件可依生態系篩選；含子網域或 `*` 時先確認範圍)；版本為唯讀 (uran；執行中 agent 容器內的 Claude Code、Playwright、Chromium；agent image 建置時間，超過 `agent.image_max_age_days` 時以警示色顯示天數；取不到的顯示 —)；其他為表單 |

一般頁由上而下為標題、操作、篩選、表格 (在表格區內捲動) 與底部列；總覽不放標題與操作列。

| 項目 | 行為 |
|---|---|
| 底部列 | 左側：每頁筆數 (20、50、100，預設 50)、目前範圍與總筆數 (`1 - 50 / 73`)、已選筆數；右側：上一頁、頁碼 (最多 7 個，其餘以 `…` 省略，保留首尾與目前頁附近)、下一頁。換每頁筆數時回到第 1 頁 |
| 分頁 | 稽核為伺服器分頁；任務、核准、設定為前端分頁 |
| 載入中 | 第一次載入時表格與總覽顯示骨架；重新整理時保留舊資料，只顯示細的進度條。動畫遵守 `prefers-reduced-motion` |
| 送出中 | 按鈕顯示轉圈並停用，不重複送出 |
| 主題 | 頂列的切換按鈕：系統 (跟隨 `prefers-color-scheme`)、淺色、深色 |
| 使用者選單 | 頂列右上的帳號：帳號名稱、登出 |
| 左側導覽 | 可收合 |
| 設定表單 | 分組卡片，每列「名稱 \| 控制項」；底部固定列「儲存」「復原」，有修改才可按，儲存成功後重新讀取。唯讀的鍵控制項停用；有提案的鍵旁顯示「待確認」與「取消」。清單清空送 `[]`；`gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` 清空送 `null` (恢復未設定，沿用 `gitlab.trusted_users`)，空白時提示「同 GitLab 信任的使用者」(值為空清單時提示「沒有人」)。WebUI 分頁全部唯讀 (密碼只顯示「最後變更」時間)，沒有底部列 |
| Secret 欄位 | 已設定：placeholder `••••••••  <設定日期>`；未設定：「輸入新值」。不回填、不顯示輸入的值 |
| 下拉 | 自製元件：與輸入框同寬同邊框；展開為浮動卡片，目前選項有底色與勾號；上下鍵移動、Enter 選取、Esc 關閉 (ARIA listbox) |
| 高度 | 輸入框、下拉、按鈕、開關都是 32px；同一列的元件垂直置中 |

| 項目 | 行為 |
|---|---|
| 用量的色調 | 長條與圓餅以四捨五入到整數的百分比判斷：≥ 80% 黃、≥ 90% 紅。CPU 的數字、長條、圓餅都是占容器引擎全部 CPU 的百分比；RAM 為容器上限 (Agent 的卡片、面板、總覽的 Agent 為 agent 容器的上限) |
| 系統 widget 的狀態 | 有已停止的服務 (未建立的不算)：「N 個服務停止」(紅)；否則取三個圓餅與每個容器 CPU、RAM 中最嚴重的色調：「用量過高」(紅)、「用量偏高」(黃)、「正常」 |
| 總覽的圓餅 | CPU：執行中容器 CPU% 的合計；RAM：執行中容器 RAM 的合計 / MemTotal；Swap：agent 容器 `/proc/meminfo` 的 SwapTotal − SwapFree |
| 待處理 (`pending.list`) | agent image 過舊、網路白名單有現在不允許的網域、設定遷移待確認、GitLab 啟用但 bot token 未設定、待確認的設定提案、學習模式待勾選；各自連到設定頁 |
| 待核准提醒 | 分頁標題 `(N) uran`；使用者選單的「核准通知」開啟後 (瀏覽器詢問權限)，筆數增加時發通知，只寫筆數 |
| 啟動 auto | 確認對話框：警示色塊 (agent 數、每個任務的時間與每日上限)、分鐘數 (1–1440，預填 `auto.duration_minutes`)、預計結束時間；條件同 `uran auto start --yes` (GitLab 啟用、bot token 已設定)；只寫入期間 (服務已在執行)；稽核記 `loosening: true` |
| 學習模式 | 開始前確認 (警示色塊說明期間內不阻擋任何套件、分鐘數 1–60、預計結束時間；稽核記 `loosening: true`)；開始或結束失敗時也重新讀取狀態 (例如已開始但 portia 重啟失敗)；勾選的套件必須是這次學到的 (core 重讀報表確認；確認與寫入在同一把鎖內)；沒勾選時「加入」停用；「全部捨棄」為次要按鈕，確認後才送出。到期後第一次讀學到的套件 (`learn.review`) 時恢復阻擋，先寫一筆 `settings_changed` (`op: end`、`reason: expired`) |
| 一鍵允許 | 網站：只有因不在白名單而被封鎖的列 (port 為 80、443，CONNECT 為 443；其他 port 的封鎖加白名單也無效)，去掉 port 後以網域規則檢查；套件：只有 `deny:not-allowlisted`，以套件規則檢查。確認對話框提醒「名稱來自 agent 的請求，請確認確實需要」，網域含 `xn--` 或非 ASCII 字元時另外標示可能是仿冒的網域；確認後經網路與套件白名單的 API 加入 (同設定頁)，之後同網域、同套件的列顯示「已允許」 |

每頁筆數、主題、導覽收合、核准通知存在瀏覽器的 `localStorage` (只是偏好；讀寫失敗時用預設值)。

### 前端 API

同源、JSON。

| Method 與路徑 | 用途 |
|---|---|
| `POST /api/login`、`/api/logout` | 登入 (回 token)、登出 |
| `GET /api/session` | 確認 session (只回帳號) |
| `GET /api/overview` | 總覽 (快取 5 秒) |
| `GET /api/agents` | Agent |
| `GET /api/tasks?status=open\|all`、`POST /api/tasks`、`POST /api/tasks/{id}/cancel` | 任務 |
| `GET /api/approvals?status=pending\|all`、`POST /api/approvals/{id}/approve\|deny` | 核准 |
| `GET /api/audit?source=&days=&q=&page=&size=` | 稽核 (每頁 20、50 或 100 筆) |
| `GET`、`POST /api/settings/network`、`POST …/network/remove` | 網路白名單 |
| `GET`、`POST /api/settings/packages`、`POST …/packages/remove` | 套件白名單 |
| `GET`、`POST /api/settings/config`、`POST …/config/cancel` | 設定：目前值 (含是否可改、是否有提案)、儲存、取消提案 |
| `GET`、`POST /api/settings/secrets` | Secret：是否已設定、更新時間；寫入 |
| `GET /api/settings/version` | 版本 |
| `POST /api/csp-report` | CSP 違規 → `daemon.log` 與主機稽核 (每分鐘 ≤ 10 筆) |
| `GET /api/system` | 系統：每個容器的資源用量 |
| `GET /api/agents/usage` | 每個 agent 的 CPU、RAM、Background 與程序 |
| `GET /api/agents/todos` | 每個 agent 未完成的 todo 與等待中的交接 (唯讀) |
| `GET /api/tasks/{id}/events` | 任務的事件與 GitLab 連結 |
| `GET /api/auto`、`POST /api/auto/start`、`/api/auto/stop` | auto 的狀態、啟動 (`{minutes}`)、停止 |
| `GET /api/audit/summary?days=` | Prospero 報表的摘要 |
| `GET /api/audit/records?kind=&days=&q=&agent=&page=&size=` | Prospero 的逐筆紀錄 |
| `GET /api/audit/host?days=&q=&category=&origin=&event=&page=&size=` | 主機稽核 (篩選) |
| `GET /api/pending` | 待處理 |
| `GET /api/logs?service=&lines=` | log |
| `GET /api/learn`、`POST /api/learn/start`、`/api/learn/stop`、`GET /api/learn/review`、`POST /api/learn/apply` | 學習模式：狀態、開始 (`{minutes}`)、結束、學到的套件、加入勾選的 (`{packages}`) |
| `GET /api/sessions`、`POST /api/sessions/revoke-others` | 這個帳號的 session (不含 id 與 token)、登出其他 session (titania 處理，不經 core) |

### 控制通道 (core ⇄ titania)

一行一個 JSON，每行 ≤ 1 MiB。

| 方向 | 內容 |
|---|---|
| core → titania (第一行) | `init`：帳號、密碼雜湊、TLS 憑證與私鑰、`web.port` |
| titania → core | `{"id", "op", "actor", "args"}` |
| core → titania | `{"id", "ok": true, "result"}` 或 `{"id", "ok": false, "error"}` |

| 情況 | core 的處理 |
|---|---|
| op 不在[權限](#權限)表、`actor` 不是 `web.user` | 拒絕 |
| 容器的 `io.uran.home` label 不是這個資料目錄 | 不連線 |
| `DOCKER_HOST`、`CONTAINER_HOST` 為未加密的 `tcp://` | 不啟動 WebUI |
| 寫入類 op | 先寫主機稽核 (`via: web`、帳號)；寫不進去就拒絕 |
| 每分鐘超過：讀取 1200、啟動容器的讀取 (`audit.summary`、`audit.records`、`learn.review`) 30、寫入 60、Secret 寫入 5、其他帳號登入失敗 30、`web.user` 登入失敗 20、CSP 回報 30、登入與登出 (含 `web.suppressed`) 120、查看 120 | 回錯誤，不執行；`web.user` 登入失敗、登入與登出、查看超過時每分鐘另寫一筆 `web_login_failed_suppressed`、`web_session_suppressed`、`web_view_suppressed` |
| 容器指令 (系統、程序、log、報表) | 固定參數；服務名稱、行數、紀錄種類只來自列舉，關鍵字與 agent 名稱只作為 `prospero records` 的參數值 (不經 shell)。只用 daemon 已偵測的容器引擎，結果快取 5 秒。agent 容器內的指令以 `PATH=/usr/bin:/bin` 執行 (不用 agent 可寫的 `~/.npm-global/bin`、`~/.local/bin`)。`stats` 只查 `ps` 篩出、執行中的 uran 容器；系統頁的 `ps` (4 秒) 之後 `stats` 與 `/proc/meminfo` 平行 (各 6 秒) |
| 容器指令的輸出 | 每個指令有時間上限與位元組上限 (2 MiB；學習模式的報表 16 MiB)，在自己的程序群組執行；逾時、超過上限、或結束後 stdout 仍被孫程序持有時，終止整個程序群組並視為失敗。報表容器 (`compose run`) 每次以不同的 `--name` 執行，失敗或逾時時 `rm -f` |
| 容器內的輸出 (程序的指令列、log、Prospero) | 嚴格解析，遮蔽秘密、清除控制字元、截斷 (指令 200、log 每行 500、紀錄欄位 1000 個字元；`URAN_AGENT` 在容器內截到 64 bytes)；格式不符的項目略過 |
| Prospero 紀錄的關鍵字與 agent 篩選 | 秘密經 stdin 交給 `prospero records --secrets-stdin` (無網路、唯讀的一次性容器)：每個欄位先遮蔽再比對，`total` 也只依遮蔽後的資料計算，不能以關鍵字逐字探測秘密；沒有秘密清單時 prospero 拒絕 |
| agent 寫的 todo 與交接 (`agents.todos`) | 沒有參數；只回未完成 (`open`、`doing`) 的 todo 與等待中的交接 (先標掉過期與任務已易手的)，不含交接的回覆；遮蔽秘密、隱藏字元換成 `�`、截斷 (todo 500、原因 1000 個字元)；合計 ≤ 768 KiB (todo 3/4、交接 1/4，交接最多 200 筆、新的在前) |

## 權限

| 操作 | op |
|---|---|
| 查看狀態、Agent、任務、核准、稽核、設定、白名單、秘密是否已設定、版本 | `status`、`agents.list`、`tasks.list`、`approvals.list`、`audit.query`、`config.get`、`network.list`、`packages.list`、`secrets.status`、`version` |
| 新增、取消任務 | `tasks.add`、`tasks.cancel` |
| 核准、拒絕 | `approvals.decide` |
| 加入、移除網路與套件白名單 (含子網域、`*`) | `network.allow`、`network.remove`、`packages.allow`、`packages.remove` |
| 修改直接改的設定；提出、取消待確認的提案 | `config.set`、`config.cancel` |
| 寫入 4 個 Secret | `secrets.set` |
| 查看系統、Agent 的資源與程序、Agent 的 todo 與交接、任務詳情、auto 狀態、稽核摘要與紀錄、主機稽核篩選、待處理、log、學習模式狀態與學到的套件 | `system.stats`、`agents.usage`、`agents.todos`、`tasks.detail`、`auto.status`、`audit.summary`、`audit.records`、`audit.host`、`pending.list`、`logs.get`、`learn.status`、`learn.review` |
| 啟動、停止 auto (放寬) | `auto.start`、`auto.stop` |
| 學習模式的開始 (放寬)、結束、加入勾選的套件 | `learn.start`、`learn.stop`、`learn.apply` |
| (titania 自動送出) 登入失敗、CSP 回報、登入、登出、查看、未送出的事件數 | `login.failed`、`csp.report`、`session.login`、`session.logout`、`web.view`、`web.suppressed` |

沒有套用提案的 op；auto 沒有指定任務或類型的參數。其他操作 (啟動停止整套服務、套用提案、刪除秘密、WebUI 與 db 的密碼、唯讀的鍵、Claude 設定、終端機…) 只在 CLI。設定、白名單、Secret、auto 與學習模式的變更記為 `settings_changed`，任務與核准記為 `web`。

### WebUI 的稽核

所有操作寫主機稽核 (`via: web`、`actor`)：

| 事件 | 內容 |
|---|---|
| 變更類 | 同上 (`settings_changed`、`web`) |
| `web_login`、`web_login_failed` | 登入成功、失敗 |
| `web_logout` | `reason`：`user` (登出)、`idle` (閒置 30 分鐘)、`expired` (登入滿 12 小時)、`others` (登出其他 session，`count` 為有效 session 的數量；沒有其他有效 session 時不記)、`evicted` (超過 32 個被淘汰)、`replaced` (同一個瀏覽器重新登入換掉仍有效的 session)。閒置與到期在之後的第一個請求、新登入或登出其他 session 時記錄；帳號或密碼雜湊改變而失效的不記 |
| `web_view` | 使用者操作的 GET，驗證通過且成功回應後 (`path`、`query`)。`query` 是正規化的參數 (依 API 的參數順序、重新百分比編碼，最多 512 bytes)，core 遮蔽秘密後寫入；同一個 API 與正規化的參數 1 分鐘內只記一次，背景輪詢 (`X-Uran-Poll`) 與確認 session 不記 |
| `web_events_suppressed` | titania 沒送到 core 的 `logins`、`logouts`、`views` 數量：core 斷線或拒絕、同時送出的超過 16 個 (登入登出與查看各自計算)、查看超過每分鐘 60 筆。之後第一個送達的事件後補記。登入不等 core 回覆 (core 斷線時仍可登入) |
| `web_session_suppressed`、`web_view_suppressed` | core 端登入登出、查看超過每分鐘上限 (`per_minute`) |
| `web_csp_violation` | CSP 違規 (`directive`) |

主機稽核的日檔每天一個 (UTC)，保存 90 天 (程序每天第一次寫入時刪除過期的)。來源的判斷：`via: web` 或 `web_*` 為 WebUI；actor 不是 `user` 的任務轉換為 daemon；其他為 CLI。

## 設定與資料

設定鍵見 [configuration.md](configuration.md#web)。

| 資料 | 位置 | 說明 |
|---|---|---|
| 密碼雜湊 | `~/.uran/secrets/web-password` | argon2id PHC |
| 本機 CA | `~/.uran/tls/web-ca.{crt,key}` | 10 年；只能簽 `localhost`；重新產生後要再 `uran web trust` |
| 網頁憑證 | `~/.uran/tls/web.{crt,key}` | 397 天；剩不到 30 天時，daemon 下次連上 titania 或 `uran web trust` 時重簽 |
| session | titania 記憶體 | 不落地 |

## 限制

- 單一帳號，無角色。
- 一鍵允許的網域與套件名稱來自 agent 的請求 (可能是仿冒或外洩用的名稱)，WebUI 只提醒與標示國際化網域，不判斷名稱是否可信。
- Prompt 只在 `uran audit`；worker 稽核不在 WebUI。
- 網站紀錄只有來源 IP，不能依 agent 篩選。
- Agent 的用量與程序是 agent 容器內的程序自報，agent 可以規避或冒用歸屬，僅供參考：以 exec 根程序 (ppid 0) 的 `URAN_AGENT` 歸屬；背景程序為根程序以外的程序數；每個 agent 最多 50 個 (依 CPU 排序)。`/proc/meminfo` 是容器引擎 (VM) 的數值；輸出超過 2 MiB (例如數千個程序) 時不顯示。
- Tool 頁的 Task、Agent 只顯示 `description`、`subagent_type` (不含給 subagent 的 prompt)。
- daemon log (`logs.get` 的 `daemon`) 含主機路徑 (只遮蔽秘密)；其他回給 titania 的錯誤不含主機路徑。
- auto agent 的剩餘時間以 `auto start` 事件起算；取不到時不顯示。
- 清單只回最新 200 筆 (合計約 768 KiB 內)；清單中的內文截到 1000 個字元。
- Agent 頁只列開著 `uran agent` session，或最近 7 天有任務或核准紀錄的 agent；狀態依序判斷：有待核准 `waiting`、有處理中的任務 `working`、開著 session `session`、否則 `idle`。
- 稽核查詢每個日檔只讀最後 16 MiB、合計 64 MiB。
- 每條連線一次 `exec`，啟動頻率無上限。
- 只檢查環境變數：`docker context`、`podman system connection` 的未加密 `tcp://` 偵測不到；`DOCKER_TLS_VERIFY` 為非空且非 `0` 時視為加密。
- 本機其他程式可以：持續送錯誤登入讓帳號一直退避 (`uran stop` 後 `uran start` 重置)；以其他 port 的頁面塞滿 `localhost` 的 cookie，讓請求超過 64 KiB 被拒 (清除 cookie 即恢復)；在 daemon 沒執行時先占用 port (若也信任 mkcert 等其他 CA，瀏覽器不會警告)。

## 實作位置

- `moons/titania`：伺服器 (`src/`)、前端 (`web/`)、共用驗證 (`proto/`)
- `core` 的 `commands::web` (控制通道、op 分派)、`commands::web_admin` (稽核頁、待處理、任務詳情、auto、學習模式、WebUI 事件)、`commands::monitor` (系統、程序、log) 模組
- `moons/prospero` 的 `records` 子指令 (稽核頁的逐筆紀錄)
