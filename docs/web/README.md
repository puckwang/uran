# WebUI

在瀏覽器查看狀態、與 Agent [對話](chats.md)、管理 Agent、Environment 與 Auto、處理任務與核准、調整設定與白名單、寫入 Secret、查詢稽核。只在本機以 HTTPS 提供，預設 `https://uran.localhost:1781`。網域可改為 [`web.hostname`](../configuration.md#web)，仍只監聽 loopback。

## 概觀

```
瀏覽器 ──HTTPS──▶ core daemon：127.0.0.1、[::1]:1781，只轉送位元組
                   │ 每條連線：exec -i uran-titania /titania pipe
                   ▼
                 titania 容器，network_mode: none：TLS、登入、session、header、前端
                   │ 控制通道：exec -i uran-titania /titania control
                   ▼
                 core：op 白名單、再驗證、執行、稽核
```

titania 被攻破時，只能做[權限](#權限)表內的操作，也不能連外。它拿不到已存的秘密，但可以攔截之後在網頁輸入的 Secret。

## 前置條件

```sh
uran web passwd                          # 設定密碼 (帳號為 web.user，預設 uran)
uran config set web.enabled true --yes
uran start
uran web trust                           # 顯示信任本機 CA 的指令 (一次性)
uran web open
```

選用的自訂網域：

```sh
uran config set web.hostname dev.localhost --yes  # <名稱>.localhost：沿用本機 CA，不需要自備憑證與 /etc/hosts
uran start
```

其他網域：

```sh
uran web cert cert.pem key.pem                    # 自備憑證，SAN 要涵蓋網域
uran config set web.hostname uran.home.test --yes
echo '127.0.0.1 uran.home.test' | sudo tee -a /etc/hosts   # 名稱由使用者自行解析到 127.0.0.1
uran start
```

`localhost`、`*.localhost` 由瀏覽器解析到 loopback，不查 DNS。其他網域要用不會在公開 DNS 解析到別人主機的名稱，例如 `.test`，因為沒有 `/etc/hosts` 對應的裝置會照公開 DNS 解析。不要用公開 DNS 指到 `127.0.0.1` 的網域，見[已知風險](../security.md#已知風險)。

| 條件 | 不符合時 |
|---|---|
| `web.enabled = true` | 不建置、不啟動 titania |
| | `uran start` 移除已在執行的 titania |
| 已設定 argon2id 密碼，參數不低於 m=19456、t=2、p=1 | daemon 不監聽，`daemon.log` 記錄原因 |
| | `uran start` 移除 titania |
| `127.0.0.1` 與 `[::1]` 的 port 都綁得到 | 都不監聽，記錄原因 |
| 沒有自備憑證、`web.hostname` 是 `localhost` 或 `*.localhost` 時，本機 CA 已被信任 | 瀏覽器顯示憑證錯誤 |
| `web.hostname` 是 `*.localhost` 時，瀏覽器把它解析到 loopback | 連不上，改用 `web.hostname = localhost` |
| `web.hostname` 不是 `localhost`、`*.localhost` 時，已用 `uran web cert` 設定自備憑證 | daemon 不監聽，`daemon.log` 記錄原因 |
| 自備憑證的 SAN 涵蓋 `web.hostname`，私鑰與憑證配對 | titania 拒絕 init，不提供 WebUI |
| 自備憑證兩個檔都在、不是 symlink、私鑰權限是 0600 | daemon 不監聽，不退回本機 CA |

啟用後第一次 `uran start` 建置 titania image，前端套件由 `registry.npmjs.org` 以 `npm ci --ignore-scripts` 安裝。

## 行為

範例：在「設定 → 網路白名單」加入 `pypi.org` → core 驗證、寫入 `settings.toml`、重建 egress，寫一筆帶 `via: web` 的 `settings_changed` 稽核。

### 連線

| 情況 | 結果 |
|---|---|
| `web.hostname` 是 `localhost` 或 `*.localhost`，沒有自備憑證 | 用 uran 本機 CA 簽發的憑證，SAN 只有 `web.hostname` |
| 有自備憑證 | 用自備憑證，不用本機 CA |
| `https://<web.hostname>:<web.port>` | 仍只監聽 `127.0.0.1` 與 `[::1]` |
| HTTP、TLS 1.2 以下、ALPN 只有 `h2` | 交握失敗 |
| 同時超過 64 條 | 新連線關閉 |

### 登入與 session

| 情況 | 結果 |
|---|---|
| 登入成功 | 回 CSRF token，只有這個回應帶 |
| | 設 cookie `__Host-uran-<隨機>`：`Secure; HttpOnly; SameSite=Strict; Path=/` |
| token 存放 | `localStorage`，同一個瀏覽器的分頁共用 |
| | 留到登出或 401、403，關閉瀏覽器也還在 |
| | storage 不能用時只在本分頁的記憶體 |
| 帳號或密碼錯誤 | 401，不分哪個錯 |
| | core 寫 `web_login_failed` 稽核 |
| 同一帳號第 n 次連續失敗，n ≥ 5 | 等 2^(n-5) 秒，最多 300 秒 |
| 等待期間 | 429 |
| 閒置超過 [`web.idle_minutes`](../configuration.md#web)、登入滿 [`web.max_hours`](../configuration.md#web) | 401，回登入頁 |
| | 以 wall clock 計時，主機睡眠的時間也算 |
| | 時鐘倒退到登入或最後操作之前時失效 |
| 背景請求 | 帶 `X-Uran-Poll: 1`，不算操作 |
| | [即時更新](#即時更新)的串流不論有沒有帶，都不算操作 |
| 登出 | 刪除 session，回 `Clear-Site-Data: "cache", "storage"` |
| titania 重啟、帳號或密碼雜湊改變 | 所有 session 失效 |
| session 超過 32 個 | 最舊的失效，記 `web_logout`、`reason: evicted` |

### 即時更新

會自動更新的畫面資料由 titania 以 SSE 推送，分頁不輪詢 (隱藏分頁的核准通知除外)。同一份資料所有分頁共用一次抓取。事件格式見 [titania 協定](../../moons/titania/docs/protocol.md)。

```
分頁 A ──POST /api/stream {topics}──┐
分頁 B ──POST /api/stream {topics}──┤ titania：每個 topic 每 3 或 10 秒取一次，內容改變才推送
                                    ▼
                                  core (同時最多 8 個請求，見控制通道)
```

| 項目 | 行為 |
|---|---|
| 連線 | 每個分頁一條 `POST /api/stream`，body `{"topics": [...]}` |
| | 分頁隱藏時關閉，回到前景時重新連線 |
| | 例外：開啟核准通知時，隱藏的分頁每 60 秒以 `GET /api/overview` (帶 `X-Uran-Poll: 1`，不延長閒置時間) 讀待核准數，增加時發通知 |
| | 連不上 (網路錯誤或 5xx) 時頂端顯示斷線與重試的秒數 |
| | 瀏覽器 15 秒不讀取時結束 |
| 第一次載入、重新整理按鈕 | 用一般的 `GET`，算使用者操作 |
| topic | 下表 `GET` API 的路徑加查詢字串，例如 `/api/logs?service=egress&lines=100` |
| | 查詢參數的檢查同該 API |
| | 每條 1–32 個，完全相同的重複時 400 |
| 抓取間隔 | `/api/approvals`、`/api/pending`、`/api/tasks`、`/api/agents/todos`、`/api/chats`、`/api/chats/events`：3 秒 |
| | 其他：10 秒 |
| | WebUI 的寫入成功後，所有 topic 立即重取 |
| | 同時最多 4 個，core 的 8 個名額至少留一半給使用者 |
| session | 每秒重新檢查 session 與 CSRF token，失效時結束串流 |
| | 不延長閒置時間，不記 `web_view` |
| 上限 | 同時 16 條串流，超過回 503 |
| | 所有串流的 topic 合計 64 個，超過回 503 |
| | 相同的 topic 只算一個 |

可訂閱的 API：

| API | 查詢參數 |
|---|---|
| `/api/overview`、`/api/agents`、`/api/agents/usage`、`/api/agents/todos`、`/api/system`、`/api/auto`、`/api/environments`、`/api/forwards`、`/api/forwards/ports`、`/api/mirrors`、`/api/pending`、`/api/quota`、`/api/learn` | 無 |
| `/api/tasks` | `status`、`q` |
| `/api/approvals`、`/api/chats` | `status` |
| `/api/chats/events` | `id`、`after` |
| `/api/dashboard` | `range` |
| `/api/logs` | `service`、`lines` |
| `/api/audit/host` | `days`、`q`、`category`、`origin`、`event`、`page`、`size` |

### 請求檢查

| 檢查 | 不符合時 |
|---|---|
| Host 位元組完全等於 `<web.hostname>:<web.port>`，不接受 `127.0.0.1` 與其他名稱 | 421 |
| API 的 `Sec-Fetch-Site` 是 `same-origin` | 403 |
| 寫入類的 `Origin` 位元組完全等於 `https://<web.hostname>:<web.port>` | 403 |
| 有效的 session cookie | 401 |
| 正好一個 `X-Uran-CSRF`，等於該 session 的 token，GET 也要 | 403 |
| 寫入類的 `Content-Type` 完全等於 `application/json` 或 `application/json; charset=utf-8` | 415 |
| CSP 回報的 `Content-Type` 是 `application/reports+json` | 415 |
| 不帶 `Upgrade`、`HTTP2-Settings` | 400 |
| 沒有 `X-Uran-Poll`，或正好一個 `1` | 400 |
| 查詢參數齊全、不重複、都認得 | 400 |
| body 不超過上限 | 413 |
| JSON 符合[資料驗證](#資料驗證) | 400，回傳欄位名稱 |
| method 在白名單，不含 `OPTIONS` | 405，不回 `Access-Control-*` |

- 頁面導覽的 `Sec-Fetch-Site` 可為 `none`。
- `/api/login`、`/api/csp-report` 不檢查 CSRF token。

| core 的回應 | 結果 |
|---|---|
| 拒絕，例如已在白名單 | 409，回傳原因 |
| 拒絕，原因是不認得的欄位 | 409，原因加上執行 `uran start` 的提示 |
| 未連線 | 503 |
| 讀取 15 秒內沒回覆 | 504 |
| 寫入與啟動容器的讀取 90 秒內沒回覆 | 504 |
| 回覆的結構不符 | 502，提示執行 `uran start` |

cookie 不分 port，會送給同一個名稱的其他伺服器：

- `web.hostname = localhost` 時，`uran forward` 的 agent 頁面也收得到。
- 預設的 `uran.localhost` 與 `localhost`、`127.0.0.1` 是不同 site，收不到 session cookie，也寫不進同名的 `__Host-` cookie。
- `uran.localhost:<其他 port>` 的頁面收得到也寫得進。
- 只有 cookie 沒有 token 一律拒絕。

### 安全 header

| Header | 值 |
|---|---|
| `Content-Security-Policy` | `default-src 'none'; script-src 'nonce-<n>' 'strict-dynamic'; style-src 'nonce-<n>'; img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; worker-src 'none'; require-trusted-types-for 'script'; trusted-types 'none'; report-to csp` |
| `Reporting-Endpoints` | `csp="/api/csp-report"` |
| `Cross-Origin-Opener-Policy` | `same-origin` |
| `Cross-Origin-Embedder-Policy` | `require-corp` |
| `Cross-Origin-Resource-Policy` | `same-origin` |
| `Origin-Agent-Cluster` | `?1` |
| `X-Content-Type-Options` | `nosniff` |
| `X-Frame-Options` | `DENY` |
| `Referrer-Policy` | `no-referrer` |
| `Permissions-Policy` | 除 `clipboard-write=(self)` 外全部關閉 |
| `Cache-Control` | `no-store` |
| `X-DNS-Prefetch-Control` | `off` |
| `Server`、`Strict-Transport-Security` | 不送 |

- HSTS 會作用到同一個網域的所有 port，例如 `uran.localhost`，所以不送。
- `<n>`：每次回應頁面產生的 128 bit 隨機值。
- `<script>`、`<link rel="stylesheet">` 帶同一個 nonce 與 `sha384` 的 SRI。

### 資料驗證

titania 與 core 用 `moons/titania/proto` 的同一套規則各驗一次。不符合就拒絕，不修正。

| 欄位 | 規則 |
|---|---|
| 所有 JSON | 無未知欄位、重複的 key |
| | 型別相符，`"1"` 不等於 `1` |
| | 深度 ≤ 8 |
| 帳號 | `[a-z][a-z0-9-]{2,31}` |
| 密碼 | 12 到 128 個字元，無控制字元 |
| 任務標題 | 1 到 200 個字元，不全是空白 |
| | NFC |
| | 無換行與看不見的字元：控制、bidi、零寬、tag 字元等 |
| 任務內文 | 0 到 65536 bytes |
| | 同標題，但允許 `\n` |
| 加入的網域 | 規則同 `uran network allow` |
| | 已是小寫，前後無空白 |
| | 不以 `.` 開頭，子網域用勾選指定 |
| 移除的網域 | 清單上的原樣，1 到 254 個可見 ASCII 字元 |
| | 現在被禁止的舊項目也能移除 |
| 套件 | 生態系：`npm`、`nuget`、`pypi` |
| | 名稱規則同 `uran package allow` |
| ID | 1 到 2^53−1 |
| 設定鍵 | [級別表](#設定)內的鍵，位元組完全相等 |
| | 大小寫、空白、多的 `.`、全形字元都拒絕 |
| | 一次 1 到 64 個，不可重複 |
| 設定值 | 開關：`true`、`false` |
| | 數字：0 到 10^9 的整數 |
| | 文字：0 到 255 個字元，規則同標題，可為空 |
| | 選項：只能是列出的值 |
| | 清單：0 到 100 項，每項 1 到 255 個字元 |
| | 每項不含 `,` 與空白 |
| | `null`：恢復預設 |
| | core 再以 `uran config set` 的規則檢查範圍與格式 |
| Secret 名稱 | `anthropic-api-key`、`claude-oauth-token`、`github`、`gitlab-bot-token` |
| Secret 值 | 1 到 4095 個可見 ASCII 字元，不含空白 |
| | 錯誤訊息不含值 |
| 稽核查詢 | `source`：`host`、`tasks` |
| | `days`：1 到 90 |
| | `q`：≤ 100 個字元，規則同標題 |
| | `page`：1 到 1000 |
| | `size`：每頁筆數，20、50、100 |
| 任務清單 | `status`：`open`、`all` |
| | `q`：同稽核查詢，可為空；core 去掉前後空白，不分大小寫比對遮蔽後的標題 |
| Agent 的 CLAUDE.md 與 Tool 權限的基準 | `base`：64 個小寫 hex (開頁時內容的 SHA-256) |
| | core 以目前檔案遮蔽後的內容重算，不相符就拒絕 (不寫檔、不寫稽核) |
| 主機稽核篩選 | 同稽核查詢，另加 |
| | `category`：`main`、`changes`、`logins`、`views`、`gitlab`、`all` |
| | `origin`：`all`、`cli`、`web`、`daemon` |
| | `event`：空白，或 1 到 64 個 `[a-z_]`，完全相等 |
| Prospero 紀錄 | `kind`：`tools`、`rejected`、`hosts`、`packages`，沒有 prompt |
| | `agent`：空白或 agent 名稱規則 |
| | `hosts`、`packages` 的 `agent` 只能空白 |
| | 其他同稽核查詢 |
| log | `service`：`egress`、`portia`、`db`、`audit`、`telemetry`、`miranda`、`oberon`、`egress-oberon`、`agent`、`titania`、`auto`、`daemon` |
| | `lines`：100、500、1000 |
| 分鐘數，整數 | Auto：1 到 1440 |
| | 學習模式：1 到 60 |
| | 讓 Agent 修改：1 到 480 |
| Agent、Environment 名稱 | `[a-z][a-z0-9-]{0,31}` |
| | Environment 不可為 `edit` |
| 改名 | `{name, to}`，兩者都是上面的名稱規則 |
| Agent 的設定 | `concurrency`：1 到 4 |
| | `task_minutes`：1 到 120 |
| | 規則的 `kinds`：1 到 3 項，`mr`、`issue`、`task` |
| | 規則的 `projects`、`groups`：各 0 到 100 項，每項 1 到 255 bytes、單行、無空白 |
| | core 再以 `settings.toml` 的規則檢查，最多 20 條規則 |
| Environment | `domains_mode`、`packages_mode`：`inherit`、`append`、`ignore` |
| | `domains`：0 到 500 項，每項 ≤ 254 bytes，網域規則同上 |
| | `npm`、`nuget`、`pypi`：各 0 到 500 項，每項 ≤ 214 bytes，套件規則同上 |
| | `package_requests`：`approve`、`deny` |
| | `lifecycle`：`idle`、`always` |
| | `idle_minutes`：5 到 1440 |
| Agent、Environment 的 CLAUDE.md 與 Tool 權限 | 0 到 64 KiB |
| | 可換行與 tab，無其他看不見的字元 |
| | Tool 權限另依 [Agent 的 Tool 權限](../configuration.md#claude-設定的層級) 檢查 |
| 使用者層級、Environment 的 CLAUDE.md、settings.json | 0 到 256 KiB，同上 |
| | settings.json 依 `uran config edit` 的規則檢查 |
| | core 再把 Environment 的 CLAUDE.md 限制為 64 KiB |
| MR 指定 | `project`：1 到 255 bytes，id 或 `group/project`，core 再檢查 |
| | `iid`：同 ID |
| | `body`：0 到 64 KiB |
| 回覆的編輯 | 1 到 64 KiB，不全是空白，NFC |
| | 前端把原文同樣 NFC、CRLF 換成 LF 後比較，相同就不送內容 (發出原文) |
| | 可換行與 tab，無其他看不見的字元 |
| | 只能在核准回覆時送出，拒絕或其他核准帶內容都拒絕 |
| | core 再拒絕含 uran 秘密與遮蔽記號 `[secret]`、`�` 的內容 |
| draft note 的刪除 | `draft_id`：同 ID |
| | core 只用任務的 MR，oberon 以 GitLab 上 bot 的 draft note 清單確認屬於這個 MR |
| 套件的移除 | 1 到 500 個不重複的套件，名稱規則同加入 |
| draft note 的送出 | `draft_ids`：清單上看過的 id，1 到 20 個 (清單的顯示上限)，各為 ID，不可重複 |
| | oberon 重新列出這個 MR 的 draft，有一個不在就整批拒絕；只逐則送出這些 id |
| 私有 registry | 生態系：`npm`、`nuget` |
| | 名稱、網址、`auth`、`allow_http` 的規則同 [`uran package upstream add`](../cli.md#私有套件-registry) |
| | 憑證：1 到 4095 個可見 ASCII 字元，`basic` 可含一個 `:` |
| | `ca`：0 到 64 KiB 的 PEM，只含憑證 |
| | 順序：該生態系所有名稱，不重複 |
| repo 的刪除 | Agent 名稱與登記的路徑，路徑 1 到 1024 bytes |
| 設定遷移的套用 | 遷移的名稱，要是等待確認的那一個 |
| 轉送 | Environment 名稱 |
| | 容器 port：1 到 65535 |
| | 主機 port：1024 到 65535，省略時同容器 port；`null`、字串、重複或不認得的欄位拒絕 |
| | core 再拒絕小於 1024 的主機 port，永久轉送的主機 port 要等於容器 port |
| 停止轉送 | 主機 port：1 到 65535；Environment 名稱，省略時是 db 的 (`null` 拒絕) |
| | 分鐘數：1 到 480 |
| 學習模式的勾選 | 0 到 500 個不重複的套件 |
| | 名稱規則同上，不可含 `*` |

- `category` 的 `main` 是變更與登入。
- `category` 的 `gitlab` 是 agent 的 GitLab 操作與 oberon 的 GitLab API 呼叫。

顯示 agent 或 GitLab 產生的文字時，core 遮蔽 8 bytes 以上的秘密。前端只以純文字顯示，看不見的字元換成 `�`。

例外是 Agent 提出的回覆的預覽：以 markdown-it 解析成 token，再組成 React 元素，不產生 HTML 字串，CSP 不變。

| 項目 | 處理 |
|---|---|
| HTML | 不解析，原樣顯示為文字 |
| 圖片 | 不載入 (`image` 規則關閉)：`![替代文字](網址)` 剩下 `!` 與一般的連結，同樣只有 `https:` 才是連結 |
| 網址 | 不自動連結 |
| 連結 | 只有絕對的 `https:`，帶帳密的不算；其他只顯示文字 |
| | 另開分頁，`rel="noopener noreferrer"` |
| 其他 token | 只認得段落、標題、清單、引用、強調、刪除線、表格、程式碼、分隔線；其他的顯示內容 |

### 設定

每個鍵的級別由 core 的級別表決定，表外的鍵一律拒絕。用 `null` 恢復預設也走同一張表。設定改變後下次 `uran start` 套用，同 `uran config set`。

| 級別 | 鍵 | 儲存時 |
|---|---|---|
| 直接改 | `engine`、`agent.memory`、`agent.cpus`、`agent.git_user_name`、`agent.git_user_email`、`agent.image_max_age_days`、`agent.npm_min_age_days`、`agent.telemetry`、`agent.audit_source`、`agent.git_discard`、`agent.lsp`、`agent.decoys`、`agent.decoy_locations` | 直接寫入，放寬的也不另外確認 |
| | `gitlab.*`，`gitlab.url` 除外 | |
| | `auto.duration_minutes`、`db.enabled`、`web.idle_minutes`、`web.max_hours`、`web.chat_minutes` | |
| 待確認 | `workspace`、`gitlab.url` | 存成提案，在終端機執行 [`uran confirm`](../cli.md#uran-confirm) 才套用；`config.get` 回傳提議的值 (遮蔽秘密) |
| | | 與目前值相同時不建提案，包括未設定時恢復預設 |
| 唯讀 | `web.enabled`、`web.port`、`web.hostname`、`web.user`、`agent.apt_packages` | 只顯示目前值 |

- `gitlab.*` 包括 `gitlab.mr.max_related`、`gitlab.force_push*`、`gitlab.exclude.*`、`gitlab.read_mr_out_of_scope`、`gitlab.comment_prefix`、`gitlab.comment_suffix`、`gitlab.mr.triggers`、`gitlab.issue.triggers`、`gitlab.comment_any`。
- 直接改的放寬變更，稽核記 `loosening: true`。放寬的條件同 CLI 的 `--yes`。

`[agents]`、`[environments]`、`auto.order` 不在級別表，由 Agent、Environment、Auto 的 op 修改，規則相同。

| 項目 | 行為 |
|---|---|
| 寫入 | 在全域鎖內重讀 `settings.toml`，有等待確認的遷移就拒絕 |
| | 一個變更不合格就全部不寫 |
| | 先寫稽核，寫不進去就拒絕 |
| 稽核 | `settings_changed`，帶 `via: web`、`actor` |
| | 寫入：`op: set`，含每個鍵的 `old`、`new`、`loosening` |
| | 提案：`op: propose` |
| | 取消：`op: cancel` |
| 提案 | 每個鍵最多一筆，新的取代舊的 |
| | 全部最多 8 筆 |
| | 1 小時後過期 |
| | 綁定提出時該鍵的有效值 (套用預設值後)，之後該鍵改變就作廢；其他設定的變更、預設值的寫出不影響 |
| | 套用或拒絕後刪除 |
| | 不含 Secret |
| Secret | 只接受上面 4 個名稱，`db-*`、`web-password` 拒絕 |
| | 私有 registry 的憑證 `registry-<名稱>` 只在新增 registry 時寫入 |
| | 已設定的也直接覆蓋 |
| | 不能刪除、不能讀出 |
| | core 寫入後立即把新值加入遮蔽 |
| | 稽核只記名稱 |
| | titania 不記錄、不回傳值 |

## 介面

| 內容 | 文件 |
|---|---|
| 各頁的內容與操作 | [畫面](screens.md) |
| 對話的行為、API、稽核與限制 | [對話](chats.md) |
| 前端 API、core 與 titania 的控制通道 | [API](api.md) |

## 權限

| 操作 | op |
|---|---|
| 查看狀態、Agent、任務、核准、稽核、設定、白名單、秘密是否已設定、版本 | `status`、`agents.list`、`tasks.list`、`approvals.list`、`audit.query`、`config.get`、`network.list`、`packages.list`、`secrets.status`、`version`、`terms.get`、`config.check` (只模擬，不寫入) |
| 新增、取消任務、送回佇列、指定 MR、轉移 | `tasks.add`、`tasks.cancel`、`tasks.requeue`、`tasks.mr`、`tasks.transfer` |
| 核准、拒絕，核准回覆時送出編輯後的內容 | `approvals.decide` |
| 查看 Agent 提出的回覆 | `approvals.reply` |
| 查看 MR 任務上 bot 的 draft note | `tasks.drafts` |
| 送出看過的、刪除一則 bot 的 draft note | `tasks.draft_publish`、`tasks.draft_delete` |
| 加入、移除網路與套件白名單，包括子網域、`*` | `network.allow`、`network.remove`、`packages.allow`、`packages.remove` |
| 修改直接改的設定，提出、取消待確認的提案 | `config.set`、`config.cancel` |
| 寫入 4 個 Secret | `secrets.set` |
| 查看系統、Agent 的資源與程序、Agent 的 todo | `system.stats`、`agents.usage`、`agents.todos` |
| 查看任務詳情、Auto 狀態 | `tasks.detail`、`auto.status` |
| 查看稽核摘要與紀錄、主機稽核篩選 | `audit.summary`、`audit.records`、`audit.host` |
| 查看待處理、log、學習模式狀態與學到的套件 | `pending.list`、`logs.get`、`learn.status`、`learn.review` |
| 查看 Agent 的設定與用量、Environment、mirror | `agents.get`、`environments.list`、`mirrors.list` |
| 查看使用者層級的 Claude 設定、轉送與 listen 的 port | `claude.get`、`forward.list`、`forward.ports` |
| 查看總覽的 widget 資料、訂閱配額 | `dashboard.get`、`quota.get` |
| 解除誘餌檔的鎖 | `decoy.ack` |
| 查看對話、事件與 repo 的變更 | `chats.list`、`chats.events`、`chats.diff` |
| 開始對話、送出下一句、停止、結束 | `chats.start`、`chats.send`、`chats.stop`、`chats.close` |
| 回答 Agent 的權限詢問 | `chats.permit` |
| 查看、新增、移除私有套件 registry，調整順序 | `upstreams.list`、`upstreams.add`、`upstreams.remove`、`upstreams.order` |
| 刪除 agent 登記的 repo | `repos.remove` |
| 查看、套用等待確認的設定遷移 | `migrations.list`、`migrations.apply` |
| 開啟、關閉 Auto，分派順序 | `auto.start`、`auto.stop`、`auto.order` |
| 新增、修改、改名、刪除 Agent | `agents.save`、`agents.rename`、`agents.delete` |
| 寫入 Agent 的 `CLAUDE.md` 與 Tool 權限 | `agents.file` |
| 新增、修改、改名、刪除 Environment | `environments.save`、`environments.rename`、`environments.delete` |
| 寫入使用者層級的 `CLAUDE.md`、`settings.json` | `claude.set` |
| 從 GitHub、範圍內的 GitLab 或 marketplace 加入、更新 Skill、Rule、Plugin 等，先預覽再確認 | `claude.add`、`claude.update`、`claude.add_confirm` |
| 移除 Skill、Rule、Plugin 等 | `claude.remove` |
| 登錄、移除、瀏覽 marketplace | `claude.market_add`、`claude.market_remove`、`claude.market_browse` |
| 寫入 Environment 的 `CLAUDE.md`、`settings.json` | `environments.claude_set` |
| 讓 Agent 修改、結束、檢視後套用或捨棄 | `environments.claude_edit`、`environments.claude_edit_stop`、`environments.claude_review` |
| 重建設定已變更的 Environment 容器，即系統頁的「套用」 | `system.apply` |
| 開始暫時或永久的轉送、停止轉送 | `forward.start`、`forward.db`、`forward.stop` |
| 學習模式的開始、結束、加入勾選的套件 | `learn.start`、`learn.stop`、`learn.apply` |
| titania 自動送出：登入失敗、CSP 回報、登入、登出、查看、未送出的事件數 | `login.failed`、`csp.report`、`session.login`、`session.logout`、`web.view`、`web.suppressed` |

- 放寬的操作：開啟 Auto、讓 Agent 修改、開始轉送、開始學習模式、解除誘餌檔的鎖、開始對話、送出下一句、允許權限詢問、新增私有 registry、把 `public` 排到私有 registry 之前、套用設定遷移。
- 放寬的 Environment 修改，稽核記 `loosening: true`。
- 沒有套用提案的 op。
- `auto.start` 沒有指定任務或類型的參數。
- 只在 CLI 的操作：啟動停止整套服務、套用提案、刪除秘密、WebUI 與 db 的密碼、WebUI 的自備憑證 `uran web cert`、唯讀的鍵、從主機上的路徑加入 skill、rule、plugin 等、終端機…

### WebUI 的稽核

所有操作都寫主機稽核，帶 `via: web`、`actor`。

| 事件 | 內容 |
|---|---|
| `settings_changed` | 設定、白名單、Secret、Agent、Environment、Claude 設定、Auto、轉送、學習模式的變更，以及系統的套用 |
| `web` | 任務與核准 |
| | 回覆的核准記 `reply`：`original_sha256`、`final_sha256`、`edited`，不記內容 |
| | 發出的內容與核准在同一個 UPDATE 寫入 (還在等待、內容與讀到的相同才生效)：`final_sha256` 就是存入的內容 |
| | 終端機的 `uran approval approve` 發出原提案，拿不到 WebUI 未完成的編輯 |
| | draft note 記 `task_id`、`project_id`、`iid`，送出另記 `draft_ids`、刪除另記 `draft_id`；先寫入，寫不進去就不送出、不刪除 |
| `decoy` | 解除誘餌檔的鎖，記 `environment`、`action: ack`、`path` |
| | 先寫入，寫不進去就不解除 |
| `claude_add_preview` | 加入 Skill 等的預覽，記 `source` |
| `claude_update_preview` | 更新的預覽，記 `item` |
| `claude_added` | 確認，記 `item`、`source`、`replacing`、`files`、`runs_code` |
| `claude_removed` | 移除，記 `item` |
| `claude_marketplace_add_request`、`claude_marketplace_remove_request` | 登錄、移除 marketplace 的請求，記 `source`、`name` |
| `claude_marketplace_add` | 登錄的結果，記 `name`、`source` |
| `claude_marketplace_remove` | 移除的結果，記 `name` |
| `claude_market_browse` | 瀏覽 marketplace，記 `name` |
| | 取得前先寫，寫不進去就拒絕 |
| `web_login`、`web_login_failed` | 登入成功、失敗 |
| `web_logout` | `reason`：`user`，登出 |
| | `idle`：閒置超過 `web.idle_minutes` |
| | `expired`：登入滿 `web.max_hours` |
| | `others`：登出其他 session，`count` 為有效 session 的數量 |
| | 沒有其他有效 session 時，`others` 不記 |
| | `evicted`：超過 32 個被淘汰 |
| | `replaced`：同一個瀏覽器重新登入，換掉仍有效的 session |
| | 帳號或密碼雜湊改變而失效的不記 |
| `web_view` | 使用者操作的 GET 驗證通過、成功回應後，記 `path`、`query` |
| | `query` 是正規化的參數，最多 512 bytes，core 遮蔽秘密後寫入 |
| | 同一個 API 與正規化的參數 1 分鐘內只記一次 |
| | 即時更新、帶 `X-Uran-Poll` 的背景請求與確認 session 不記 |
| `web_events_suppressed` | titania 沒送到 core 的 `logins`、`logouts`、`views` 數量 |
| | 原因：core 斷線或拒絕 |
| | 或同時送出的超過 16 個，登入登出與查看各自計算 |
| | 或查看超過每分鐘 60 筆 |
| | 登入不等 core 回覆，core 斷線時仍可登入 |
| `web_login_failed_suppressed` | `web.user` 登入失敗超過[每分鐘上限](api.md#控制通道-core--titania) |
| `web_session_suppressed`、`web_view_suppressed` | core 端登入登出、查看超過每分鐘上限，記 `per_minute` |
| `web_csp_violation` | CSP 違規，記 `directive` |

主機稽核以 UTC 每天一個日檔，保存 90 天。

| 來源 | 判斷 |
|---|---|
| WebUI | `via: web` 或 `web_*` |
| daemon | actor 不是 `user` 的任務轉換 |
| CLI | 其他 |

## 設定與資料

設定鍵見 [configuration.md](../configuration.md#web)。

| 資料 | 位置 | 說明 |
|---|---|---|
| 密碼雜湊 | `~/.uran/secrets/web-password` | argon2id PHC |
| 本機 CA | `~/.uran/tls/web-ca.{crt,key}` | 效期 10 年 |
| | | 名稱限制 `DNS:localhost`：只能簽 `localhost` 與 `*.localhost` |
| | | 重新產生後要再 `uran web trust` |
| 網頁憑證 | `~/.uran/tls/web.{crt,key}` | 效期 397 天 |
| | | SAN 只有 `web.hostname` |
| | | 剩不到 30 天或 SAN 不是 `web.hostname` 時，daemon 連上 titania 或 `uran web trust` 時重簽 |
| | | daemon 在剩 30 天時重新連線 titania 並重簽，不需重啟 (每小時檢查一次) |
| 自備憑證 | `~/.uran/tls/web-custom.{crt,key}` | `uran web cert` 複製，私鑰 0600，各 64 KiB 以內 |
| | | 有時優先於本機 CA 的憑證 |
| | | 效期與更新由使用者管理 |
| | | 已過期的 `uran web cert` 拒絕；剩不到 30 天時警告，待處理也列出 |
| | | 讀不出到期日時照常存入，但不提醒 |
| session | titania 記憶體 | 不落地 |

## 限制

- 單一帳號，無角色。
- 一鍵允許的網域與套件名稱來自 agent 的請求，可能是仿冒或外洩用的名稱。
- WebUI 只提醒並標示國際化網域，不判斷名稱是否可信。
- 稽核頁不顯示 Prompt，只在 `uran audit`。對話頁顯示對話中的文字。
- worker 稽核不在 WebUI。
- 網站紀錄只有來源 IP，不能依 agent 篩選。
- 自訂網域的名稱解析由使用者處理。uran 不改 `/etc/hosts`，也不檢查名稱是否解析到 loopback。
- 自備憑證只檢查 SAN 與私鑰配對，不檢查效期。過期時瀏覽器顯示憑證錯誤。
- Agent 的資源與程序由 agent 容器內的程序自報，agent 可以規避或冒用歸屬，僅供參考。
  - 每個 agent 最多列 50 個程序。
  - 輸出超過 2 MiB 時不顯示，例如數千個程序。
- Tool 頁的 Task、Agent 只顯示 `description`、`subagent_type`，不含給 subagent 的 prompt。
- `logs.get` 的 `daemon` log 含主機路徑，只遮蔽秘密。
- 其他回給 titania 的錯誤不含主機路徑。
- 清單只回最新 200 筆，合計約 768 KiB 內。
- 清單中的內文截到 1000 個字元。
- Agent 的用量來自 hook 的回報，agent 可以偽造或不送，見[用量回報](../architecture.md#用量回報-hook)。
- 學習模式的審查沒有相依關係的分組，因為 Portia 不記錄 metadata 中的相依。
- 稽核查詢每個日檔只讀最後 16 MiB、合計 64 MiB。
- 每條連線一次 `exec`，啟動頻率無上限。
- 每個分頁的即時更新一直佔一條連線。瀏覽器對同一網站的連線數常見上限為 6 條，開很多分頁時其他請求會等待。
- 未加密 `tcp://` 的偵測只看環境變數，`docker context`、`podman system connection` 偵測不到。
- `DOCKER_TLS_VERIFY` 非空且不是 `0` 時視為加密。
- 本機其他程式可以：
  - 持續送錯誤登入，讓帳號一直退避。`uran stop` 後 `uran start` 重置。
  - 以同一個名稱其他 port 的頁面塞滿 `web.hostname` 的 cookie，讓請求超過 64 KiB 被拒。清除 cookie 就恢復。
  - 在 daemon 沒執行時先占用 port。如果也信任 mkcert 等其他 CA，瀏覽器不會警告。

## 實作位置

- `moons/titania`：伺服器在 `src/`、前端在 `web/`、共用驗證在 `proto/`
- `core/src/commands/`：`web` 是控制通道與 op 分派，另有 `web_admin`、`web_agents`、`monitor`
- `moons/prospero` 的 `records` 子指令：稽核頁的逐筆紀錄
