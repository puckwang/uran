# WebUI

在瀏覽器查看狀態、管理 Agent、Environment 與 Auto、處理任務與核准、調整設定與白名單、寫入 Secret、查詢稽核。只在本機以 HTTPS 提供：預設 `https://uran.localhost:1781`，網域可改為 [`web.hostname`](configuration.md#web)，仍只監聽 loopback。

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

自訂網域 (選用)：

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

`localhost`、`*.localhost` 由瀏覽器解析到 loopback，不查 DNS。其他網域用不會在公開 DNS 解析到別人主機的名稱 (例：`.test`)：沒有 `/etc/hosts` 對應的裝置會照公開 DNS 解析。不要用公開 DNS 指到 `127.0.0.1` 的網域，見[已知風險](architecture.md#已知風險)。

| 條件 | 不符合時 |
|---|---|
| `web.enabled = true` | 不建置、不啟動 titania |
| | 已在執行的 titania 由 `uran start` 移除 |
| 已設定 argon2id 密碼，參數不低於 m=19456、t=2、p=1 | daemon 不監聽，`daemon.log` 記錄原因 |
| | titania 由 `uran start` 移除 |
| `127.0.0.1` 與 `[::1]` 的 port 都綁得到 | 都不監聽，記錄原因 |
| 本機 CA 已被信任 (`web.hostname` 是 `localhost` 或 `*.localhost` 且沒有自備憑證時) | 瀏覽器顯示憑證錯誤 |
| 瀏覽器把 `*.localhost` 解析到 loopback (`web.hostname` 是 `*.localhost` 時) | 連不上，改用 `web.hostname = localhost` |
| `web.hostname` 不是 `localhost`、`*.localhost` 時已以 `uran web cert` 設定自備憑證 | daemon 不監聽，`daemon.log` 記錄原因 |
| 自備憑證的 SAN 涵蓋 `web.hostname`、私鑰與憑證配對 | titania 拒絕 init，不提供 WebUI |
| 自備憑證只剩一個檔、是 symlink 或私鑰權限不是 0600 | daemon 不監聽 (不退回本機 CA) |

啟用後第一次 `uran start` 建置 titania image，前端套件由 `registry.npmjs.org` 以 `npm ci --ignore-scripts` 安裝。

## 行為

範例：在「設定 → 網路白名單」加入 `pypi.org` → core 驗證、寫入 `settings.toml`、重建 egress，寫一筆帶 `via: web` 的 `settings_changed` 稽核。

### 連線

| 情況 | 結果 |
|---|---|
| `web.hostname` 是 `localhost` 或 `*.localhost`，沒有自備憑證 | uran 本機 CA 簽發的憑證，SAN 只有 `web.hostname` |
| 有自備憑證 (`uran web cert`) | 使用自備憑證，不使用本機 CA |
| `https://<web.hostname>:<web.port>` | 仍只監聽 `127.0.0.1` 與 `[::1]`；`localhost`、`*.localhost` 以外的名稱由使用者解析，例如 `/etc/hosts` |
| HTTP、TLS 1.2 以下、ALPN 只有 `h2` | 交握失敗 |
| 同時超過 64 條 | 新連線關閉 |

### 登入與 session

| 情況 | 結果 |
|---|---|
| 登入成功 | 回 CSRF token，只有這個回應帶 |
| | 設 cookie `__Host-uran-<隨機>`：`Secure; HttpOnly; SameSite=Strict; Path=/` |
| token 存放 | `localStorage`，同一個瀏覽器的所有分頁共用 |
| | 關閉瀏覽器後仍在，直到登出或 401、403 |
| 開新分頁 | 直接沿用 |
| 別的分頁重新登入 | 每個請求送出前讀最新的 token，跟著換 |
| 舊 token 的請求在別的分頁換新後才回 401、403 | 不清掉新的、不回登入頁 |
| storage 無法使用 | 只留在記憶體，只有本分頁 |
| 帳號或密碼錯誤 | 401，不分哪個錯 |
| | core 寫 `web_login_failed` 稽核 |
| 同一帳號第 n 次連續失敗，n ≥ 5 | 等 2^(n-5) 秒，最多 300 秒 |
| 等待期間 | 429 |
| 閒置超過 [`web.idle_minutes`](configuration.md#web)、登入滿 [`web.max_hours`](configuration.md#web) | 401，回登入頁 |
| 背景請求 | 帶 `X-Uran-Poll: 1`，不算操作 |
| | [即時更新](#即時更新)的串流不論有沒有帶，都不算操作 |
| 登出 | 刪除 session，回 `Clear-Site-Data: "cache", "storage"` |
| titania 重啟、帳號或密碼雜湊改變 | 所有 session 失效 |
| session 超過 32 個 | 最舊的失效，記 `web_logout`、`reason: evicted` |

### 即時更新

會自動更新的畫面資料由 titania 以 SSE 推送，不由各分頁輪詢。titania 替所有分頁共用一份：同一份資料每 3 或 10 秒只向 core 取一次，開再多分頁也一樣。

```
分頁 A ──POST /api/stream {topics}──┐
分頁 B ──POST /api/stream {topics}──┤ titania：每個 topic 一份，每 3 或 10 秒取一次，內容改變才推送
                                    ▼
                                  core (同時最多 8 個請求，見控制通道)
```

| 項目 | 行為 |
|---|---|
| 連線 | 每個分頁一條 `POST /api/stream`，body `{"topics": [...]}`，回 `text/event-stream` |
| | 畫面上會自動更新的資料都在這一條；訂閱的 topic 改變 (例如換頁) 時重新連線 |
| | 分頁隱藏時關閉，回到前景時重新連線 |
| | 斷線後依 1、2、4、8、16、30 秒重試，之後每 30 秒 |
| | 回 401、403 時同一般 API：token 不能用時回登入頁 |
| 第一次載入、重新整理按鈕 | 仍用一般的 `GET` (使用者操作：延長閒置時間、記查看) |
| topic | `GET` API 的路徑加查詢字串，例如 `/api/logs?service=egress&lines=100` |
| | 只接受下表的 API；查詢參數的檢查同該 API (齊全、不重複、都認得) |
| | 每條 1–32 個；字串完全相同的重複時 400 |
| | 正規化參數後相同的 (例如參數順序不同) 各自收到事件，共用同一份抓取 |
| 事件 | 資料改變時立即送出 (同時每秒檢查一次)；`event: data`，`data` 為一行 JSON `{"topic", "status", "age", "body"}` |
| | `status`、`body` 與同一時間 `GET <topic>` 的狀態碼、回應相同 |
| | `topic` 為請求中原樣的字串 |
| | `age` 為 titania 開始取這份資料至今的毫秒數 (內容沒變的重取不更新)；比畫面上 `GET` 結果的請求更早取的資料，前端不套用 |
| | 連上時先送每個 topic 已有的資料，之後內容改變才送 |
| | 1 秒沒有事件時送註解行 `: ping` (寫入才知道瀏覽器已關閉連線，名額才能及早歸還) |
| | 瀏覽器 15 秒不讀取時結束串流 |
| 抓取 | 第一個訂閱者連上時立即取 |
| | 之後每次取完等待再取：`/api/approvals`、`/api/pending`、`/api/tasks`、`/api/agents/todos` 3 秒 (要人回應或有到期時間)，其他 10 秒 |
| | 等待結束時沒有訂閱者就停止 |
| | WebUI 的寫入類請求成功後，所有 topic 立即重取 (登入、登出類與只讀取的 POST 除外：Claude 設定預覽的 `add`、`update`，marketplace 的 `browse`) |
| | 同時最多 4 個 (core 的 8 個名額至少留一半給使用者的請求)，其他等待 |
| session | 每秒重新檢查 session 與 CSRF token |
| | 失效 (登出、閒置、到期、帳號或密碼改變) 時結束串流 |
| | 不延長閒置時間，不記 `web_view` |
| 上限 | 同時 16 條串流，超過回 503 |
| | 所有串流的 topic 合計 64 個 (相同的 topic 只算一個；已沒有訂閱者、等著停止的不算)，超過回 503 |

可訂閱的 API：

| API | 查詢參數 |
|---|---|
| `/api/overview`、`/api/agents`、`/api/agents/usage`、`/api/agents/todos`、`/api/system`、`/api/auto`、`/api/environments`、`/api/forwards`、`/api/forwards/ports`、`/api/mirrors`、`/api/pending`、`/api/quota`、`/api/learn` | 無 |
| `/api/tasks`、`/api/approvals` | `status` |
| `/api/dashboard` | `range` |
| `/api/logs` | `service`、`lines` |
| `/api/audit/host` | `days`、`q`、`category`、`origin`、`event`、`page`、`size` |

### 請求檢查

| 檢查 | 不符合時 |
|---|---|
| Host 位元組完全等於 `<web.hostname>:<web.port>` (預設 `uran.localhost:1781`)，不接受 `127.0.0.1` 與其他名稱 | 421 |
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

cookie 不分 port，會送給同一個名稱的其他伺服器。`web.hostname = localhost` 時，`uran forward` 的 agent 頁面也會收到。預設的 `uran.localhost` 與 `localhost`、`127.0.0.1` 是不同 site，這些伺服器收不到 session cookie，也寫不進同名的 `__Host-` cookie。以 `uran.localhost:<其他 port>` 開啟的頁面是同一個名稱，收得到也寫得進。只有 cookie 沒有 token 一律拒絕。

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

- HSTS 會作用到同一個網域的所有 port (例如 `uran.localhost`)，所以不送。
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
| | Tool 權限另依 [Agent 的 Tool 權限](configuration.md#claude-設定的層級) 檢查 |
| 使用者層級、Environment 的 CLAUDE.md、settings.json | 0 到 256 KiB，同上 |
| | settings.json 依 `uran config edit` 的規則檢查 |
| | core 再把 Environment 的 CLAUDE.md 限制為 64 KiB |
| MR 指定 | `project`：1 到 255 bytes，id 或 `group/project`，core 再檢查 |
| | `iid`：同 ID |
| | `body`：0 到 64 KiB |
| 轉送 | Environment 名稱 |
| | 容器 port：1 到 65535，主機 port 相同 |
| | core 再拒絕小於 1024 的 port |
| | 分鐘數：1 到 480 |
| 學習模式的勾選 | 0 到 500 個不重複的套件 |
| | 名稱規則同上，不可含 `*` |

- 看不見的字元清單見 `proto/src/text.rs`。
- `category` 的 `main` 是變更與登入。
- `category` 的 `gitlab` 是 agent 的 GitLab 操作與 oberon 的 GitLab API 呼叫。

顯示 agent 或 GitLab 產生的文字時，core 遮蔽 8 bytes 以上的秘密。前端只以純文字顯示，看不見的字元換成 `�`。

### 設定

每個鍵的級別由 core 的級別表決定，表外的鍵一律拒絕。用 `null` 恢復預設也走同一張表。設定改變後下次 `uran start` 套用，同 `uran config set`。

| 級別 | 鍵 | 儲存時 |
|---|---|---|
| 直接改 | `engine`、`agent.memory`、`agent.cpus`、`agent.git_user_name`、`agent.git_user_email`、`agent.image_max_age_days`、`agent.npm_min_age_days`、`agent.telemetry`、`agent.audit_source`、`agent.git_discard`、`agent.lsp`、`agent.decoys`、`agent.decoy_locations` | 直接寫入，放寬的也不另外確認 |
| | `gitlab.*`，`gitlab.url` 除外 | |
| | `auto.duration_minutes`、`db.enabled`、`web.idle_minutes`、`web.max_hours` | |
| 待確認 | `workspace`、`gitlab.url` | 存成提案，在終端機執行 [`uran confirm`](cli.md#uran-confirm) 才套用 |
| | | 與目前值相同時不建提案，包括未設定時恢復預設 |
| 唯讀 | `web.enabled`、`web.port`、`web.hostname`、`web.user`、`agent.apt_packages` | 只顯示目前值 |

- `gitlab.*` 包括 `gitlab.mr.max_related`、`gitlab.force_push*`、`gitlab.exclude.*`、`gitlab.read_mr_out_of_scope`、`gitlab.mr.triggers`、`gitlab.issue.triggers`、`gitlab.comment_any`。
- 直接改的放寬變更，稽核記 `loosening: true`。
- 放寬的條件同 CLI 的 `--yes`。

`[agents]`、`[environments]`、`auto.order` 不在級別表，由 Agent、Environment、Auto 的 op 修改。同樣先寫稽核，在全域鎖內重讀與檢查。

| 項目 | 行為 |
|---|---|
| 寫入順序 | 1. 全域鎖 |
| | 2. 重讀 `settings.toml`，有等待確認的遷移就拒絕 |
| | 3. 驗證全部變更，一個不合格就全部不寫 |
| | 4. 稽核，寫不進去就拒絕 |
| | 5. 存檔 |
| | 6. 存提案 |
| 稽核 | `settings_changed`，帶 `via: web`、`actor` |
| | 寫入：`op: set`，含每個鍵的 `old`、`new`、`loosening` |
| | 提案：`op: propose` |
| | 取消：`op: cancel` |
| 提案 | 每個鍵最多一筆，新的取代舊的 |
| | 全部最多 8 筆 |
| | 128 bit 隨機 id |
| | 1 小時後過期 |
| | 綁定提出時 `settings.toml` 的 SHA-256，之後設定改變就作廢 |
| | 套用或拒絕後刪除 |
| | 存在 `state/web-proposals.json`，不含 Secret |
| Secret | 只接受上面 4 個名稱，`db-*`、`web-password` 拒絕 |
| | 已設定的也直接覆蓋 |
| | 不能刪除、不能讀出 |
| | core 寫入後立即把新值加入遮蔽 |
| | 稽核只記名稱 |
| | titania 不記錄、不回傳值 |

## 介面

### 畫面

路由用 hash，格式是 `#/…`。不認得的路徑回到總覽。

| 頁面 | 路徑 | 區塊 | 內容 |
|---|---|---|---|
| 登入 | — | | 帳號、密碼 |
| 總覽 | `#/`、`#/?task=<id>` | 用途 | 一頁看出系統狀態、每個 Agent 在做什麼、哪裡要你處理；看板已併入 (舊的 `#/board`、`#/board?task=<id>` 轉到這裡) |
| | | 頂端列 | 固定在最上方，不是 widget：狀態 (等待中、處理中、待核准、已完成、已失敗)、訂閱配額、更新、時間範圍、「自訂」 |
| | | | 狀態：每項為圓點、名稱、數字；0 的項目淡化；點擊在側邊欄列出該狀態的任務；等待中、處理中、待核准為目前，已完成、已失敗為時間範圍內的合計 (側邊欄列最近結束的 12 筆) |
| | | | 訂閱配額：5 小時、每週的已用百分比細條，一般為淺灰藍，超過系統的門檻 (齒輪) 時黃、紅 (數字同色)；滑過看重置的時刻與剩餘；整塊點擊在側邊欄開啟；agent 的 statusLine 回報，僅供參考；沒有回報時不顯示 |
| | | | 更新：↻ 與最後一次有資料更新的時間 (`HH:mm`，滑過看到秒)，按下立即更新並轉一圈；讀取失敗時旁邊以 `!` 列出失敗的資料；平常由[即時更新](#即時更新)推送 |
| | | | 時間範圍：1 小時、24 小時、7 天 (預設 1 小時)，影響系統的趨勢、任務、Agent、Supervisor、GitLab |
| | | 版面 | 4 欄格線的 widget，寬度為 1、2、4 欄 (小、中、大)；視窗窄時欄數減少 |
| | | | 不留空格：系統與 Repo 在小或中時跨兩列，旁邊疊兩個 widget |
| | | | 「自訂」：拖拉或 ↑↓ 排序、調大小、× 隱藏；編輯列「加回」隱藏的 widget、「重設為預設」(版面、時間範圍、設定、卡片寬度回到預設；略過的待處理保留)、「完成」結束；自訂中點標題與列不開側邊欄 |
| | | | 順序、大小、隱藏、時間範圍、略過的待處理、各 widget 的設定存在這個瀏覽器 (`uran.dashboard`)；逐項驗證，不認得的 widget 丟掉、缺的補在最後、其他欄位不對時用預設值 |
| | | | 隱藏的 widget 不讀取資料；沒有內容的「待處理」不顯示 (自訂時仍顯示) |
| | | widget 共用 | 標題：在側邊欄開啟完整內容；ⓘ：說明 (滑過或 focus 顯示，內文不放說明文字)；齒輪：這個 widget 的設定 (標題列下方的浮動視窗，有標題與 ×，點外面或 Esc 關閉；Esc 先關浮動視窗) |
| | | | 能用圖示的用圖示 (開始時間、剩餘時間、用時、結束、最新動作、tool 次數、token、來源類型、GitLab 的類型)，滑過與螢幕閱讀器讀出名稱 |
| | | | 原因、錯誤與注意事項用 `!` (黃為注意、紅為嚴重) 或 `i` 的提示，內容在滑過或 focus 時顯示，不直接寫在畫面上 |
| | | | 一般資料用淺灰藍，只有異常用紅、黃；清單在 widget 內捲動，可搜尋與篩選 (比對畫面上的文字)，筆數為「篩選後 / 全部」，篩選後沒有時寫「沒有符合的項目」；第一次載入顯示骨架 |
| | | | 時間：當天為 `HH:mm`，其他天前面加 `MM/DD`；完整時間 (`YYYY-MM-DD HH:mm:ss`) 在滑過與側邊欄 |
| | | 側邊欄 | widget 標題、頂端列的狀態、Agent 名稱、Environment 名稱、任務、清單的列 (安全事件、Agent、Repo、Review 進度、Supervisor、GitLab、網路、Logs、Environment、主機稽核) 都在右側的側邊欄開啟，不切頁；要更詳細再按「開啟 X 頁」 |
| | | | 從側邊欄內再開 (列、Agent、Environment) 時疊上去，標題列的 ← 返回 (最多 10 層)；從總覽開時重新開始；標題下寫種類 (Widget、Agent、Environment、狀態，清單的列為來源 widget 的名稱) |
| | | | 清單的列：點擊或 Enter，側邊欄列出這一列的全部欄位；列內的按鈕照常動作 (不開側邊欄) |
| | | | 任務：[任務面板](#共用元件) (`#/?task=<id>`)；Agent：時間範圍內的活動條 (圖例、時間軸)、狀態、Environment、模型、Auto、目前的任務 (處理中、待核准、卡住、等待中的清單)、用量、Supervisor 最近的指導；Environment：容器、用量、固定 IP、其中的 Agent |
| | | | 浮在畫面上 (不擠壓 widget)，寬 540 px；標題列的按鈕放大到視窗的 50% (至少 540 px)，再按還原；狀態存在這個瀏覽器 (`uran.dashBladeHalf`)；寬 960 px 以下為全寬、沒有放大鈕；開啟時焦點移進側邊欄；Esc 關閉 |
| | | 處理序列、完成序列的資料 | `auto.status`、`agents.list`、`approvals.list` (待核准)，由[即時更新](#即時更新)推送 |
| | | 卡片寬度 | 「卡片最小寬度」：處理序列 200–600 px (預設 300，`uran.boardCardMin`)、完成序列 180–480 px (預設 260，`uran.doneCardMin`)，每格 20；存在這個瀏覽器的 `localStorage`，格式不對時用預設值 |
| | | 處理序列 | 需要處理的與執行中的為卡片，格狀排列，欄數依寬度與卡片最小寬度自動計算；最多 2 列，超過時標題列顯示「展開全部」，在側邊欄看全部 |
| | | | 齒輪：卡片最小寬度、等待中的任務 (縮小 (預設)、完整卡片、不顯示) |
| | | | 一張卡片為一個 Auto 執行 (一個 session)；另外，沒有對應執行的待核准、卡住的任務 (claim 中卻沒有 session) 各一張 |
| | | | 順序：需要處理的在前 (待核准先到期的在前，卡住在後)，再來是執行中 (跑最久的在前) |
| | | | 滑鼠停在卡片區或焦點在卡片內時固定順序，自動更新不讓卡片移位 (新的接在後面) |
| | | | 同一列的卡片等高 (撐到最高的卡片)，底部列貼齊卡片底 |
| | | | 卡片頭：Agent 與第幾個執行 (`dev-2`，點擊在側邊欄看 Agent，滑過看 session id)；執行中加上藍點「● 執行中」與已執行時間 (`n 分`) |
| | | | 編號：core 在執行開始時記錄，取同一個 Agent 執行中沒用到的最小編號，結束後釋出；執行中的編號不會變；遷移前的紀錄沒有編號，只顯示 Agent |
| | | | 細條：已執行 / 每個任務的分鐘數 |
| | | | 時間每 15 秒與每次資料更新時重算；剩餘不到 2 分鐘時細條與時間轉為琥珀色；到達上限時加上「· 超時」 (daemon 隨即停止這個執行) |
| | | | 內文：任務編號與標題，點擊在右側開任務面板 (取消、轉移、重新排入都在那裡) |
| | | | 來源：類型 (MR、Issue、Repo、手動) 與 `group/project!iid` (MR)、`group/project#iid` (Issue)；有 `gitlab.url` 之下的 https 網址時連到 GitLab，開新分頁 |
| | | | 執行中另有：開始時間 (`HH:mm`) 與剩餘時間 (`剩 n 分`，到達上限為「已超時」)、最新動作 (最後使用的 tool 與多久以前) |
| | | | 用量：tool 次數 (失敗另以紅字標示)、token 輸入 / 輸出 (`1.2k`、`3.4M`)；hook 回報，agent 可以偽造或不送，僅供參考；沒有回報時不顯示 |
| | | | 待核准：黃框；底部為「待核准」標籤、動作 (連到核准頁)、高風險標示 (中性外框標籤)、核准的剩餘時間 (`剩 n 分`；不到 10 分鐘轉為琥珀，到期寫「已逾期」並停用拒絕與核准；期限讀不出時寫「期限不明」，排在最後)、摘要第一行、拒絕 (紅框紅字) 與核准；高風險的核准先確認 (同核准頁) |
| | | | 一張卡片有多筆待核准時只顯示最先到期的一筆，其餘寫「另有 n 筆」連到核准頁 |
| | | | 沒有對應執行的待核准：內文為摘要第一行 |
| | | | 卡住：紅框；底部為「卡住」標籤、`!` (滑過看「沒有執行中的 session」)、取消任務 (先確認) |
| | | | 等待中的任務 (Auto 排隊中) 用縮小版列在卡片下方：編號與標題 (點擊開任務面板)、目標 Agent (沒有時寫「未分派」)；照分派順序，最多 12 筆，其餘寫「另有 n 筆」連到 Auto 頁；已有卡片的任務不重複 |
| | | | 要你處理才會動的等待原因以 ! 標示，滑過或 focus 顯示 (「Auto 沒開」「沒有 Agent 的規則符合」「保留中，等你確認」「不受信任，等你核准」)；正常排隊 (Agent 的名額都在用) 不標示；認不得的原因照原樣放在 `i` |
| | | | 其他卡片沒有底部列與按鈕 |
| | | 完成序列 | 最近 12 筆結束的執行，新的在前：第一列為卡片，其餘依齒輪：一行一筆 (預設；結果、任務、Agent、來源、用時、結束、tool、token)、縮小版 (結果圖示、編號、標題、Agent、多久以前) 或卡片；滑過看結果摘要 |
| | | | 卡片頭：Agent 與編號 (點擊在側邊欄看 Agent，滑過看 session id)、完成 (綠字，結果為 `done`) 或失敗 (紅字、紅框，其他結果) |
| | | | 內容：任務 (點擊開任務面板)、來源、開始時間、用時、多久以前、結果摘要、用量 |
| | | 顏色 | 正常為灰白；藍為處理中、黃為等你核准、琥珀為接近時限 (兩者是不同的色票，深色主題也分得開)、綠為完成；紅只用於錯誤的外框、標籤、拒絕按鈕、失敗的文字與圓點，不用紅色底 |
| Agent | `#/agents`、`#/agents?view=todos` | 分頁 | Agent、待辦 |
| | | 列出 | 設定的 Agent |
| | | | 已從設定移除的名稱只在仍有 session、claim 中的任務或待核准時列出：標「已移除」，不可進入 Agent 頁 (總覽與任務面板也不給連結)、沒有 Auto 開關；結束 session、在任務面板「釋放任務」(取消它 claim 中的任務，之後可重新排入) 後就不再列出 |
| | | | 只在任務歷史出現過的名稱不列出 |
| | | 卡片 | 狀態、session 數、目前任務、Environment |
| | | | supervisor 標「Supervisor」，滑過看監督的 Agent |
| | | | Auto 的狀態與剩餘時間，可開啟或停止 |
| | | | CPU 與 RAM 長條、背景程序數 |
| | | | 待辦數、最短的任務剩餘時間 |
| | | | 點卡片開 Agent 頁 |
| | | 操作列 | 新增 Agent：名稱、Environment |
| | | | 預設並行數 1、每個任務 15 分鐘、沒有規則 |
| | | | 建立後開 Agent 頁 |
| | | | 新增 Supervisor：名稱、Environment、監督的 Agent (勾選，至少一個) |
| | | | 監督的 Agent 的選項：設定中、沒有監督別人的 Agent；沒有選項時不能建立 |
| | | | 預設值同新增 Agent；建立前確認 (見 Agent 頁的「監督」) |
| | | | 全部停止：確認後停止所有 Agent 的 Auto |
| | | 待辦 | 所有 Agent 未完成的 todo |
| | | | 依 Agent 分組，進行中在前 |
| | | | 唯讀，由 agent 以 MCP 管理 |
| Agent 頁 | `#/agents/<名稱>` | 頂部 | 狀態、Auto、session 數、Environment 連結 |
| | | 設定 | Environment、並行數、每個任務的分鐘數 |
| | | | 模型：claude 的 `--model`，空白為 Claude Code 的預設；建議 `opus`、`sonnet`、`haiku`，格式見 [`model`](configuration.md#agents名稱)；下一個 session 生效 |
| | | 監督 | 監督的 Agent：勾選；選項為其他設定中、沒有監督別人的 Agent；有勾選時這個 Agent 就是 supervisor |
| | | | Supervisor：勾選監督這個 Agent 的 Agent；選項為其他設定中、沒有被監督的 Agent；勾選的 Agent 的 `supervises` 加入這個 Agent，取消勾選則移除 |
| | | | 兩者不能都勾選 (兩層，見 [Supervisor](architecture.md#supervisor))；前端先擋，core 存檔時再檢查 |
| | | | 新增監督關係時先確認 (supervisor 可以看被監督 Agent 的任務、todo 與 tool 使用，並送建議給它)；稽核記 `loosening` |
| | | Auto 規則 | 類型、專案、群組 |
| | | | 設定、監督與規則用底部的「儲存 Agent 設定」一起儲存 |
| | | `CLAUDE.md` | `/workspace/<agent>/CLAUDE.md`，在 Environment 的容器內讀寫 |
| | | Tool 權限 | `settings.json` |
| | | 用量 | 近 7 天 |
| | | | 各 model 的 token：輸入、輸出、快取讀取、快取寫入、回合 |
| | | | 各 tool 的次數與失敗、各 skill 的次數、最後回報時間 |
| | | | 近 24 小時有超過 2 分鐘的 Auto 執行卻沒有回報時，警示 hook 可能無效 |
| | | 待辦 | 沒有時也顯示，連到所有 Agent 的待辦 |
| | | 資源與程序 | 有用量資料時：CPU 與 RAM 圓餅、程序表 |
| | | 操作列 | 開啟或停止 Auto、重新整理 |
| | | | 改名：輸入新名稱，規則同 [`uran agent --rename`](cli.md#uran-agent)；成功後開新名稱的 Agent 頁 |
| | | | 刪除 Agent：確認後刪除設定與 Tool 權限 |
| | | | 保留 workspace 與其中的 `CLAUDE.md` |
| Auto | `#/auto` | GitLab 未就緒 | 提示 MR、Issue 不會交給 Auto |
| | | | 連到 GitLab 設定或 Secret |
| | | 每個 Agent | Environment、並行數、每個任務的分鐘數、規則數 |
| | | | 開關與剩餘時間，開啟時確認分鐘數 |
| | | | 執行中的任務與剩餘時間 |
| | | 分派順序 | 每次上移、下移立即儲存 |
| | | | 儲存中停用移動，失敗時回到伺服器的順序 |
| | | 等待中的任務 | 任務、目標 Agent 與原因 |
| | | | 原因：保留中、沒有 Agent 的規則符合、Auto 沒開、不受信任等待核准、忙碌 `n/上限` |
| | | 執行紀錄 | 任務、Agent、開始、結束、時間、結果 |
| | | | 新的在前，標示失敗 |
| | | 開關紀錄 | 主機稽核 7 天內的 `auto` 開關 |
| | | | 時間、Agent、開或關、分鐘數、CLI 或 WebUI、帳號 |
| 任務 | `#/tasks`、`#/tasks?id=<id>` | 清單 | 標題篩選、狀態篩選、結果欄 |
| | | 操作 | 新增、取消、重新排入 |
| | | | 重新排入把 `failed`、`cancelled` 送回佇列 |
| | | | 由 MR 或 Issue 建立：類型、專案、iid、Agent (可不指定，由 Auto 的規則挑選)、內容 |
| | | | 等待回答的任務在狀態旁標「等待回答」 |
| | | | agent 以 `request_human_takeover` 交給人的任務 (failed，結果以 `needs a human: ` 開頭) 標「需要人接手」 |
| | | [右側面板](#共用元件) | 點任務開啟 |
| | | | 內容、結果或失敗原因、事件時間軸 |
| | | | 來源的按鈕：`MR !<iid>`、`Issue #<iid>`、`Repo` (專案頁)，開新分頁；只用 `gitlab.url` 之下的 https 網址，專案路徑不安全時不顯示 `Repo` |
| | | | 跳到稽核的任務事件，帶入 `task=<id>` |
| | | | claim 中的任務可轉移給其他 Agent |
| | | | 重新排入 |
| | | | 完成的 MR 任務另有「建立 amend 任務」：把這個 MR 與 review 的結果指定給 Agent 修改 |
| | | | agent 的提問 (`ask_human`)：問題與回答欄，回答後任務重新排隊給提問的 agent |
| 核准 | `#/approvals` | 待核准 | 卡片，先到期的在前 |
| | | | 動作：中文名稱，未知的顯示原文 |
| | | | 剩餘時間、Agent 與任務 |
| | | | 任務為 0 時只顯示 Agent |
| | | | 摘要前 5 行，可展開 |
| | | | 不受信任的內容另加警示 |
| | | 風險：高 | 不受信任的內容、force push、push 觸發 CI、approve、轉送 |
| | | 風險：中 | 套件、相關 MR、範圍外的 MR、`claim`、`transfer`、大 MR |
| | | 風險：低 | Agent 的提問 (`ask`，核准只代表同意)、其他 |
| | | 按鈕 | 拒絕與核准並排在右側，核准為綠色 |
| | | | 高風險的核准先確認，取消時不送出 |
| | | | 送出中兩個按鈕都停用 |
| | | 已處理 | 一行一筆 |
| | | 篩選 | 狀態、類型、Agent、關鍵字 |
| | | 直接套用 | 核准 `package`、`transfer`、`forward` 時 |
| Environment | `#/environments` | 卡片 | 每個 Environment 一張 |
| | | | 網域與套件：模式、實際數量 |
| | | | 套件請求、生命週期、所屬 Agent、容器狀態 |
| | | Listen 的 port | 容器內正在 listen 的 TCP port，讀 `/proc/net/tcp`、`tcp6` |
| | | 轉送 | 網址、期間、狀態、停止 |
| | | | 標題旁的 ⓘ：轉送的說明 (只轉到主機的 `127.0.0.1`、1024 以上、暫時與永久、Agent 以 `request_forward` 要求) |
| | | | 狀態：轉送中，或尚未開始並每 30 秒重試 |
| | | | 1024 以上的 port 可轉送 |
| | | | 暫時：確認時選分鐘數 1–480，到期自動停止 |
| | | | 永久：確認後寫進設定，重啟後仍轉送 |
| | | | 停止永久轉送先確認，一併從設定移除 |
| | | 操作列 | 新增 Environment、重新整理 |
| Environment 頁 | `#/environments/<名稱>`；新增用 `#/environments/_new` | 表單 | 名稱，只有新增時 |
| | | | 網域：模式、清單 |
| | | | 套件：模式、npm、NuGet、PyPI、清單外的套件請求 |
| | | | 容器：生命週期、閒置分鐘數 |
| | | | 底部的「儲存 Environment 設定」，新增時為「建立 Environment」 |
| | | 操作列 | 改名、刪除、重新整理，新增時沒有 |
| | | | 改名：規則同 [`uran env rename`](cli.md#uran-env)，`default` 沒有；暫時轉送跟著改名 |
| | | | `default` 與有 Agent 使用的不可刪除 |
| | | | 刪除要確認，永久轉送一併移除 |
| | | Claude 設定 | 建立後才有 |
| | | | [讓 Agent 修改](#共用元件) |
| | | | Environment 層的 `CLAUDE.md` 與 `settings.json` |
| | | | 高風險欄位要確認，同「設定 → Claude」 |
| | | | 讓 Agent 修改期間停用 |
| 稽核紀錄 | `#/audit/<分頁>[?q=<關鍵字>]` | 左側選單 | 摘要、主機、任務事件、Tool、拒絕的操作、網站、套件、Auto log、Daemon log |
| | | | 沒有 Prompt |
| | | 主機 | 篩選：時間、類別、來源、事件、關鍵字 |
| | | | 類別預設為變更與登入，另有 GitLab 操作 |
| | | | 事件是輸入框，Enter 或失焦時送出 |
| | | | 表格有來源欄：CLI、WebUI、daemon |
| | | | GitLab 操作顯示中文事件名稱、結果、agent、op、任務、MR 與原因 |
| | | | 失敗以圖示與紅色標示 |
| | | | API 呼叫顯示 method 與路徑、狀態碼、耗時 |
| | | Tool、拒絕的操作 | 篩選：時間、Agent、關鍵字 |
| | | | Agent 是下拉，選項為 Agent 頁的 agent |
| | | 網站、套件 | 篩選：時間、關鍵字 |
| | | | 可一鍵允許的列有「允許」，已在白名單的顯示「已允許」 |
| | | | 套件的版本欄只有版本，拒絕原因為中文 |
| | | 警示圖示 | 在失敗、封鎖、拒絕的列前 |
| | | Auto log、Daemon log | 同系統的 log 檢視 |
| 設定 | `#/settings/<分頁>` | 左側選單 | 一般、Agent、GitLab、Auto、資料庫、WebUI、網路白名單、套件白名單、Secret、Claude、Mirror、版本 |
| | | | 舊的 `#/settings/environment` 轉到 Environment |
| | | 說明 icon | 每列名稱旁，hover、focus 時顯示做什麼、預設、副作用 |
| | | `agent.telemetry` | 在 Agent 的「Claude Code」分組，傳送使用統計 |
| | | `agent.lsp` | 在 Agent 的「Claude Code」分組，三個勾選框：TypeScript、Python、C# |
| | | | 勾選 C# 時顯示會執行 repo 程式的警告，稽核記 `loosening: true` |
| | | Claude | 使用者層級 `CLAUDE.md`、`settings.json` 的前 8 行預覽與「編輯」 |
| | | | 「Status line」卡片：`~/.uran/claude/hooks/statusline.sh` 的前 8 行預覽與「編輯」；沒有時顯示「(預設：模型與配額)」；說明在標題旁的提示 |
| | | | 「Skill、Rule 與 Plugin」卡片：已加入的項目 (種類、名稱、來源、檔案數、大小)，每列有移除按鈕 (確認後移除) |
| | | | 來源：`github:`、`gitlab:` 加入的項目才有，commit SHA 縮成 8 字元，完整的在提示；以分支、tag 或 marketplace 加入的顯示追蹤的來源 (例 `github:o/r:main/skills/x`、`kit@acme`)，提示另列固定的來源 |
| | | | 以分支、tag 或 marketplace 加入的有「更新」：直接以追蹤的來源重新解析並開啟預覽 (動作為「取代」) |
| | | | 以固定 commit 加入的有「換 commit」：開啟「新增」對話框，預填原本的來源並選取其中的 commit SHA，名稱與種類沿用原本的 (不顯示欄位)；之後的預覽、確認與新增相同 (動作為「取代」) |
| | | | 「新增」：來源接受 GitHub、範圍內 GitLab 的網址 (repo、`tree`、`blob`)，`github:`、`gitlab:` 的 `@<commit SHA>` 或 `:<分支或 tag>`，與 `<plugin>@<marketplace>`；可選種類與名稱；分支與 tag 先解析成 commit SHA，預覽顯示解析後的來源；先列出檔案再按「加入」或「取代」 |
| | | | 會執行程式的內容 (hook、MCP server 等) 列出位置並直接顯示檔案內容 (每個 16 KiB、合計 128 KiB 內，超過的截斷並標示)，要輸入來源的 repo (例 `acme/kit`，大小寫、空白都要相同) 才能加入；預覽 10 分鐘內有效、只能用一次 |
| | | | 主機上的路徑只能在終端機加入：卡片下方收合的 [`uran claude add`](cli.md#uran-claude) 指令範例 |
| | | | 下次 `uran start` 生效 |
| | | | 「Marketplace」卡片：登錄的 marketplace (名稱、來源)，每列有「瀏覽」與移除 (確認後移除，已加入的 plugin 保留)；下方輸入網址與選填的名稱「登錄」 |
| | | | 瀏覽：列出 plugin、版本、狀態 (未加入、已加入、有新版本、不支援，滑過看原因) 與說明；未加入的「加入」、有新版本的「更新」直接開啟預覽，確認流程與新增相同；加入、更新後重新瀏覽 |
| | | Mirror | 唯讀：每個 mirror 的專案 id 與路徑、大小、最後 fetch 時間、借用它的登記 repo 數 |
| | | 套件白名單 | 操作列的學習模式：關閉時「開始學習」、進行中「結束學習」、待勾選「檢視學到的套件」 |
| | | | 進行中與待勾選時，操作列下方顯示狀態 |
| | | | 審查表格：篩選生態系與名稱 |
| | | | 欄位：生態系、名稱、版本、次數、第一次與最後一次的時間、來源 Environment |
| | | | 與常見套件或白名單只差一點的名稱標示疑似 typosquat |
| | | | 勾選後加入白名單、全部捨棄或取消 |
| | | WebUI | session：登出其他 session |
| | | | 登入紀錄：最近 30 天的最新 20 筆 |
| | | | 欄位：時間、事件、帳號 |
| | | | 事件：登入、登入失敗、登出與原因 |
| | | 白名單 | 表格，可依名稱篩選 |
| | | | 套件可依生態系篩選 |
| | | | 含子網域或 `*` 時先確認範圍 |
| | | 版本 | 唯讀：uran、執行中 agent 容器內的 Claude Code、Playwright、Chromium |
| | | | agent image 建置時間 |
| | | | 超過 `agent.image_max_age_days` 時以警示色顯示天數 |
| | | | 取不到的顯示 — |
| | | 其他分頁 | 表單 |
| 設定 → Claude 編輯頁 | `#/settings/claude/memory`、`#/settings/claude/settings`、`#/settings/claude/statusline` | 內容 | 整頁編輯使用者層級的 `CLAUDE.md`、`settings.json` 或 status line 腳本 |
| | | Status line | 只有全域 (Environment 沒有)；沒有設定的層級 |
| | | | 清空後儲存即移除，恢復預設的狀態列 |
| | | | 屬於 `hooks/`：新增、修改、移除都要確認 |
| | | | 儲存後狀態列下次更新時生效 (目錄掛載，不必重開 session) |
| | | 操作列 | 儲存、取消 |
| | | 高風險欄位 | 改到 hooks、permissions、env、apiKeyHelper 等時先列出，確認後才寫入 |
| | | | 同 `uran agent --edit-claude` |
| 系統 | `#/system` | 待套用 | 有設定已變更的 Environment 容器時列在上方 |
| | | | 每項連到 Environment 頁 |
| | | | 有 session 的註明結束後套用 |
| | | | 「套用」為綠色 |
| | | | 結果以提示列出已重建的與等待 session 結束的 |
| | | 表格 | 每個 uran 容器一列 |
| | | | 服務：名稱旁的說明 icon 顯示用途 |
| | | | 狀態：中文 |
| | | | CPU、RAM 已用 / 上限：精簡長條 |
| | | | Swap：只有 agent |
| | | | 網路收 / 送、PIDs |
| | | | Port：完整顯示，可換行 |
| | | | 沒有值顯示 — |
| | | log 面板 | 點服務名稱，在右側開啟 |
| | | | 100、500、1000 行，可重新整理 |
| | | | 表格：本地時間、來源、訊息，新的在上 |
| | | | 讀不出時間的行顯示 — |
| | | | 開啟時表格只留服務與狀態 |

總覽預設的 widget (由上而下；最後四個預設隱藏)：

| Widget | 預設寬度 | 內容 |
|---|---|---|
| 待處理 | 4 | 一列一項：`!` (紅為嚴重、黃為注意)、時間 (`pending.list` 的 `at_ms`、鎖住或回報的時間；沒有的留空)、說明、到處理頁面的按鈕、× |
| | | 誘餌檔的鎖 (紅)：列出被停的 Agent；「查看」到主機稽核、「解除」確認後送 `decoy.ack`；不能略過；鎖檔讀不到時顯示「所有 Environment 不會啟動」 |
| | | 訂閱配額：5 小時或每週用到 80% 以上時列入 |
| | | 設定已變更、待重建的 Environment 容器：「套用」到系統頁 |
| | | review checklist 還有未標記的項目：「查看」在側邊欄開啟 Review 進度 |
| | | [`pending.list`](#顯示與操作) 的項目，按鈕為重建 (image 過舊)、查看 (白名單)、確認 (遷移、提案)、設定 (bot token)、勾選 (學習模式) |
| | | × 略過 24 小時 (最多記 100 筆；image 過舊以種類記，天數變了仍略過)；側邊欄另列略過的項目 (淡色)，可「還原」 |
| | | 說明單行顯示 (滑過看全文)，側邊欄換行顯示全文；資料還沒到齊時顯示骨架，讀不到時以 `!` 說明 |
| 處理序列 | 4 | 見上表；齒輪調卡片最小寬度與等待中的任務 |
| 完成序列 | 4 | 見上表；齒輪調卡片最小寬度與其餘的顯示方式 |
| 系統 | 2，跨兩列 | CPU、RAM、HDD、Swap 各一條堆疊長條與百分比；超過門檻時百分比標色並加 ! (預設提醒 70%、警示 85%，齒輪可調，須提醒 < 警示) |
| | | CPU、RAM 依 Agent、Environment 容器本身、uran 其他容器、系統分段：Environment 依序用一個色系 (4 個後重複)，其中各 Agent 用同色系的不同深淺，容器本身最淺；段之間有細縫 |
| | | 各 Environment 容器內的 Agent 程序都算 (每個執行中的 Environment 容器各取一次)；Agent 的合計超過容器時等比例縮到容器的量 |
| | | 容器本身 = 容器的用量 − 其中各 Agent 程序的合計；系統 = 整台 (容器引擎的 VM 或主機) 的用量 − 所有容器：CPU 為 agent 容器內隔 1 秒取兩次 `/proc/stat`，RAM 為 MemTotal − MemAvailable；讀不到時不列 |
| | | HDD：主機上資料目錄 (`~/.uran`) 所在磁碟的已用 / 大小；workspace 在另一個磁碟時多一條 workspace 的 (沒有趨勢) |
| | | 滑過或 focus 長條：時間範圍內的趨勢折線 (core 每分鐘取樣，與長條相同的整台用量，分格取平均；沒有取樣的格斷開；虛線為警示門檻) 與各段的圖例、占比 |
| | | 表格依 Environment 分組：CPU (占全部 CPU 的整數百分比)、RAM、Swap；展開時列出各 Agent 與容器本身，收合時只列子項的顏色對應 (收合的狀態存在這個瀏覽器，`uran.sysClosed`)；另列 uran 其他容器、系統、可用 |
| | | Swap：Environment 容器為容器的 cgroup (`memory.swap.current`)，Agent 為其程序的 VmSwap 合計，容器本身 = 容器 − 各 Agent；長條的其他 = 整台已用 − Environment 的容器；容器沒在執行、待重建的 Environment 以 `i`、`!` 標示 |
| | | 右上為[系統狀態](#顯示與操作) (與長條相同的百分比；正常時不顯示)；`system.stats` 讀不到時以 `!` 說明；門檻的輸入框離開或 Enter 時才檢查，不合格時還原並以 `!` 說明範圍 |
| 任務 | 2 | 一行摘要：完成、失敗、待核准數，核准的平均回應時間、過期數；失敗率 (失敗 / (完成 + 失敗)，四捨五入) ≥ 20% 時紅字標示 |
| | | 密集長條：1 小時每格 1 分 (60 格)、24 小時每格 20 分 (72 格)、7 天每格 2 小時 (84 格)；每格由下而上為完成 (淺灰藍)、失敗 (紅)、送出的核准請求 (黃)，下方有基線；滑過或 focus 每一格看時段與數量 (核准請求為 0 時不寫) |
| | | 待核准清單 (最多 4 筆，其餘在側邊欄)：動作、Agent、摘要第一行 (縮短，滑過看全部)、等了多久 (超過門檻時紅字；預設 30 分，齒輪可調 1–1440)、核准、拒絕 (高風險先確認；期限到了停用)；按鈕與數字不換行；點列在任務面板開啟 |
| | | 失敗率標示與核准的處理數、過期數在 `!` 與滑過的提示 |
| 安全事件 | 2 | 主機稽核最近 7 天、最新 100 筆 (滿 100 筆時標示)：讀取誘餌、誘餌監看失敗、WebUI 登入失敗、秘密掃描擋下的 GitLab 操作；欄位為時間、類型、對象、處置；可搜尋、依類型篩選 |
| | | 處置：停止 (列出該 Environment 的 Agent)、停止失敗 (紅，`!` 說明)、未監看 (`!` 說明原因)、拒絕 (登入失敗的帳號後面加次數 `×n`)、擋下 |
| Agent | 4 | 設定的 Agent 一列：狀態 (圓點，滑過看狀態) 與名稱、Environment、模型 (沒設定寫「預設」)、auto (▶，開啟中為藍色，滑過看並行數與到期時間)、執行時間與任務 (細長條加數字，失敗為紅)、tool 次數 / 失敗 (滑過看失敗次數)、token 入 / 出、CPU · RAM、repo 數、活動條 |
| | | 活動條：時間範圍分成與任務長條相同的格數，每格取最嚴重的狀態：tool 失敗 (紅) > 等待核准 (黃) > 有活動 (淺灰藍)；圖例在欄位標題 |
| | | 點欄位標題排序 (每一欄都可以；預設執行時間由多到少；存在這個瀏覽器，widget 與側邊欄共用)；最多顯示幾個 Agent 在齒輪調整 (預設 8，3–30)，其餘按「還有 n 個 Agent」在側邊欄看；點列在側邊欄開 Agent；已移除的 Agent 淡色 |
| | | 活動條：「有活動」為 hook 回報的用量與 Auto 執行中的時間；「等待核准」從送出到決定 (還在等的到現在) |
| | | tool 與 token 為 hook 回報，僅供參考 |
| Repo | 2，跨兩列 | GitLab 專案的 bare mirror (大小、最後更新；沒有專案名稱時寫 `#<id>`) 與 agent 登記的 repo (路徑、Agent、大小、最後更新 (`.git` 的 index、HEAD 的修改時間)、狀態)；時間為「n 分前」；可搜尋 (路徑、Agent、種類、狀態)、依種類與 Agent 篩選 |
| | | 狀態 (依序取第一個成立的)：有未提交的變更 (黃)、index 可能有未提交的變更 (黃，`i` 說明：git add 之後還沒 commit；加進後又還原也會這樣，到下次 commit 為止)、n 個未推送 commit (黃)、已推送、與 origin 不同 (黃)、未推送過 (黃)、不在分支上、不明；core 只在主機上讀 `.git`，不執行 git (見[架構](architecture.md#repo-的狀態與大小)) |
| | | agent repo 的大小：一般檔案的合計，不跟隨 symlink；超過 20 萬個項目或還沒算好時寫 —；快取 5 分鐘 |
| Review 進度 | 2 | 最近 20 份 review checklist：repo 與名稱、Agent、已標記 tag 的項目 / 全部 (全部標記時加 ✓)、各 tag 的數量 (多的在前)；點列在側邊欄看詳細 |
| Supervisor | 2 | 時間範圍內最近 20 筆指導：supervisor、對象、內容 (最多 300 字；未送達的 `i` 在文字前)、時間；點列在側邊欄看全文與送達狀態 |
| GitLab | 2 | 時間範圍內 agent 經 oberon 的操作 (最新 200 筆)：Issue、MR、Push、Pull (clone、checkout、取得討論) 與其他的數量 (core 在清單截斷前計)，oberon 最後一次呼叫 GitLab API 多久以前 |
| | | 留言、連結 repo 依任務的來源歸 MR 或 Issue |
| | | 清單：時間、類型 (圖示)、專案 (加上 `!iid`、`#iid`)、Agent、操作 (中文名稱與動作，例如 review 的 action、push 的分支) 與結果 (完成、待核准為黃、被拒或失敗為紅，原因在 `!`)；可搜尋、依類型與 Agent 篩選 |
| 網路 | 2 | 最近 24 小時：允許、拒絕、套件請求的數量 (`audit.summary`)，連線數的直方圖 (最新 100 筆的紀錄，每格 30 分；被拒的紅色在上；滑過看數量) |
| | | 清單：egress 網站紀錄最新 100 筆，依網域 (小寫，80、443 的 port 不寫)、Environment (由來源 IP 對應)、結果彙整，被拒的在前，再依次數；可搜尋、依 Environment 與結果篩選 |
| | | 因不在白名單而被拒的列可「允許」，規則同[一鍵允許](#顯示與操作)；仿冒的網域 (xn--、非 ASCII) 在確認對話框以紅色警示放最上面，並寫明加入後所有 Environment 都能連線；不能一鍵允許的列以 `i` 說明原因 |
| | | 要啟動報表容器：只在開啟時讀一次，不自動更新，按重新讀取再讀 |
| Logs | 4 | 時間 (到秒)、服務、等級、訊息；服務可選全部 (預設) 或 egress、portia、miranda、oberon、titania、agent、auto、daemon，每個服務最後 100 行 (側邊欄 500 行)，新的在上，可搜尋、依等級篩選；讀不到的服務以 `!` 列出 |
| | | 讀不出時間的行 (多行訊息的後續行) 跟著同一服務的前一行 |
| | | 等級：先看結構化的等級 (`level=warn`、`"level":"error"`、`[WARN]`、` ERROR `)，沒有時看字樣：error (`error`、`exception`、`panic`、`fatal`、`fail`、`failed`)、warn (`warn`、`denied`、`blocked`、`refused`、`timeout`、`timed out`)，其他 info；字樣前後不是英數 (`_` 也算分隔)，路徑中的、「0 failed」「no error」「errors=0」不算 |
| 訂閱配額 | 2 | 5 小時與每週的已用百分比與重置時刻 (剩餘在滑過的提示；隱藏；頂端列也有) |
| Environment | 2 | 名稱與容器狀態、Agent、CPU、RAM (細長條)、Swap；點列在側邊欄開啟 (隱藏) |
| Portia 套件 | 1 | 最近 24 小時的套件請求與拒絕 (`audit.summary`，要啟動報表容器，不自動更新)；學習模式結束、待勾選時以 `!` 標示 (隱藏) |
| 轉送 | 1 | Environment、`:port → 127.0.0.1:port`、剩餘時間或永久；沒有在轉送時以 `!` 說明 (隱藏) |
| 主機稽核 | 4 | 24 小時內最新 8 筆，不含查看類事件 (側邊欄為最近 1 天 50 筆)；時間、事件、內容；可搜尋、依事件篩選，點列看全部欄位 (隱藏) |


Agent 的狀態由上而下判斷：

| 條件 | 狀態 |
|---|---|
| 有待核准 | `waiting` |
| 有處理中的任務且開著 session | `working` |
| 開著 session | `session` |
| Auto 開啟中，沒有任務 | `idle` |
| Auto 開啟中，有任務 | `working` |
| 其他 | `off` |

claim 中卻沒有 session 的任務標為卡住。

一般頁由上而下是標題、操作列、篩選、表格與底部列，表格在表格區內捲動。總覽不放標題與操作列。

#### 共用元件

| 項目 | 行為 |
|---|---|
| 左側導覽 | 總覽、Agent、Auto、任務、核准、Environment、稽核紀錄 |
| | 分隔線之後貼齊導覽的最下方：系統、設定 (設定在最下面) |
| | 核准旁顯示待核准數 |
| | 可收合 |
| 使用者選單 | 頂列右上只顯示頭像：帳號的第一個字 |
| | 選單：帳號名稱、核准通知、登出 |
| 主題 | 頂列的切換按鈕：系統、淺色、深色 |
| | 系統跟隨 `prefers-color-scheme` |
| 詳細頁 | Agent 頁、Environment 頁、設定 → Claude 編輯頁為整頁 |
| | 標題是麵包屑：上一層 › 名稱 |
| | 標題下方是操作列 |
| | 瀏覽器的上一頁也可回去 |
| 右側面板 | 任務詳情 (任務頁與總覽)、系統的 log |
| | 預設為主內容區的 55% (總覽的側邊欄為固定寬度，見[總覽](#畫面)) |
| | 可拖曳左緣，或用鍵盤：左右鍵每次 32px、Home、End |
| | 雙擊回到預設 |
| | 寬度限制在 420px 與 min(75%, 清單留 360px) 之間 |
| | 視窗 960px 以下時疊在清單下方，最高 50vh，不能拖曳 |
| | Esc 關閉 (有對話框時先關對話框)；關閉後焦點回到開啟它的元素 |
| | 任務還在讀取時顯示「讀取中」，找不到時顯示訊息，都可以關閉 |
| | 總覽開啟的任務面板跟著[即時更新](#即時更新) |
| 對話框 | 標題與底部按鈕一直看得到，只有內容捲動 |
| | 開啟時焦點在第一個輸入欄位 |
| | 放寬、刪除類的確認：一句話的警示框、一列一項的事實表 |
| | 有條件的提醒另列在警示框外 |
| 訊息 | 成功與錯誤：同一種浮動卡片，在右上角 (頂端列下方)，多則往下疊 |
| | 成功：4 秒後消失 |
| | 錯誤：留到下次操作或關閉 |
| | 寬度上限 360px；超過 3 行的錯誤收合，可展開 |
| | 對話框開啟時顯示在對話框之上，仍可關閉 |
| | 例外 (留在原位)：對話框內的表單錯誤、任務面板的「找不到」、Auto 與學習模式的狀態列、稽核的完成訊息 |
| 說明 | 說明文字放在 ⓘ 或 `i` (滑過或 focus 顯示)，不在頁面、表單、對話框寫說明段落；確認對話框的事實表不算說明 |
| 生效提示 | 要 `uran start` 才生效的設定鍵：儲存後的提示與表單上方的說明列出名稱 |
| | 全域與 Environment 的 CLAUDE.md、settings.json：標題旁的 ⓘ 說明「新的 session 立即生效」 |
| | 這些檔案原地更新，不必重建容器 |
| | 設定已改變、需要重建的 Environment 容器：系統頁的提示與「套用」 |
| 設定的層級 | 在全域、Environment、Agent 的每個 `CLAUDE.md`、`settings.json` 編輯處 |
| | 預設收合成一行：目前編輯第幾層、共幾層 |
| | 展開為層級表，標示目前編輯的層 |
| | 層級見 [configuration.md](configuration.md#claude-設定的層級) |
| 讓 Agent 修改 | 在 Environment 頁的 Claude 設定，開始前確認分鐘數 1–480 |
| | 顯示階段：等待 session 結束後開始、修改中與剩餘分鐘、等待 session 結束後收回、待檢視 |
| | 等待開始或修改中可「結束」 |
| | 待檢視時並排 `settings.json`、`CLAUDE.md` 的前後差異，與無法套用的變更 |
| | 差異標示變更的行，`settings.json` 提到高風險欄位的行另外標示 |
| | 可捨棄或套用，有高風險欄位時先確認 |
| | 階段見 [configuration.md](configuration.md#讓-agent-修改-environment-的-claude-設定) |
| 底部列 | 左側：每頁筆數、目前範圍與總筆數、已選筆數 |
| | 每頁筆數 20、50、100，預設 50 |
| | 範圍格式：`1 - 50 / 73` |
| | 右側：上一頁、頁碼、下一頁 |
| | 頁碼最多 7 個，保留首尾與目前頁附近，其餘以 `…` 省略 |
| | 換每頁筆數時回到第 1 頁 |
| 分頁 | 稽核為伺服器分頁 |
| | 任務、核准、設定為前端分頁 |
| 載入中 | 第一次載入時表格與總覽顯示骨架 |
| | 重新整理時保留舊資料，只顯示細的進度條 |
| | 動畫遵守 `prefers-reduced-motion` |
| 送出中 | 按鈕顯示轉圈並停用，不重複送出 |
| 設定表單 | 分組卡片，每列「名稱 \| 控制項」 |
| | 底部固定列「儲存」「復原」，有修改才可按 |
| | 儲存成功後重新讀取 |
| | 唯讀的鍵控制項停用 |
| | 有提案的鍵旁顯示「待確認」與「取消」 |
| | 清單清空送 `[]` |
| | `gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` 清空送 `null`：恢復未設定，沿用 `gitlab.trusted_users` |
| | 空白時提示「同 GitLab 信任的使用者」，值為空清單時提示「沒有人」 |
| | WebUI 分頁除了 `web.idle_minutes`、`web.max_hours` 都唯讀 |
| | 密碼只顯示「最後變更」時間 |
| Secret 欄位 | 已設定：placeholder `••••••••  <設定日期>` |
| | 未設定：「輸入新值」 |
| | 不回填、不顯示輸入的值 |
| 下拉 | 自製元件，與輸入框同寬同邊框 |
| | 展開為浮動卡片，目前選項有底色與勾號 |
| | 卡片固定定位 (不撐大對話框、widget 的捲動範圍)，下方放不下時往上開，捲動時跟著按鈕 |
| | 上下鍵移動、Enter 選取、Esc 關閉，符合 ARIA listbox |
| 數值提示 (`data-tip`) | 整個畫面共用一個浮層 (popover，在對話框之上)，在元素上方置中、放不下時在下方，限制在視窗內；捲動時收起 |
| 高度 | 輸入框、下拉、按鈕、開關都是 32px |
| | 同一列的元件垂直置中 |

#### 顯示與操作

| 項目 | 行為 |
|---|---|
| 用量的色調 | 長條與圓餅以四捨五入到整數的百分比判斷 |
| | ≥ 80% 黃、≥ 90% 紅 |
| | hover 或鍵盤 focus 時顯示數值，百分比到小數一位 |
| | CPU 的數字、長條、圓餅都是占容器引擎全部 CPU 的百分比 |
| | RAM 以容器上限為準 |
| | Agent 的卡片、Agent 頁、總覽的 Agent 用 agent 容器的上限 |
| 系統 widget 的狀態 | 有已停止的服務：「N 個服務停止」，紅 |
| | 未建立的不算 |
| | 否則取 CPU、RAM、Swap、HDD 中最嚴重的色調，門檻為系統 widget 齒輪的設定 (預設 70%、85%) |
| | 紅：「用量過高」 |
| | 黃：「用量偏高」 |
| | 正常時不顯示 |
| 總覽的系統用量 | CPU：整台的用量 (`host_cpu_x10`；讀不到時為執行中容器 CPU% 的合計，取兩者較大的) 占全部 CPU 的比例 |
| | RAM：MemTotal − MemAvailable (讀不到時為執行中容器 RAM 的合計，取兩者較大的) / MemTotal |
| | Swap：整台的 SwapTotal − SwapFree (agent 容器 `/proc/meminfo`)；各 Environment 容器的量另讀 cgroup |
| | HDD：主機上 `df` 回報的資料目錄所在磁碟 |
| 待處理：`pending.list` | agent image 過舊 |
| | 網路白名單有現在不允許的網域 |
| | 設定遷移待確認 |
| | GitLab 啟用但 bot token 未設定 |
| | 待確認的設定提案 |
| | 學習模式待勾選 |
| | 誘餌檔被碰到而停止的 Environment 數 (`decoy`，連到主機稽核) |
| | 其他各自連到設定頁 |
| 待核准提醒 | 分頁標題 `(N) uran` |
| | 開啟使用者選單的「核准通知」時，瀏覽器詢問權限 |
| | 開啟後筆數增加時發通知，只寫筆數 |
| 自動更新 | 經[即時更新](#即時更新)，每 3 或 10 秒 (依資料)，不可調整也不可關閉 |
| 詳細頁的儲存 | Agent 頁、Environment 頁的每個表單各自儲存 |
| | 按鈕在表單底部右側，名稱寫出儲存的範圍 |
| | 沒有修改時停用，「建立 Environment」除外 |
| | 儲存後提示「已儲存」加上範圍，建立 Environment 後提示「已建立」加上名稱 |
| | 操作列只放整頁的動作 |
| 開啟 Auto | 每個 Agent 各自開啟 |
| | 確認對話框：一句風險 |
| | 事實：處理的任務、同時執行、ask 視為拒絕、核准仍需要 |
| | 分鐘數 1–1440，預填 `auto.duration_minutes`，顯示預計結束時間 |
| | GitLab 未就緒時另提醒 |
| | 條件同 `uran auto start <agent> --yes`：Agent 已設定 |
| | 沒有規則時只處理指定給它的任務 |
| | 只寫入期間，服務已在執行 |
| | 稽核記 `loosening: true` |
| 學習模式 | 開始前確認：一句風險，期間內不阻擋任何套件 |
| | 分鐘數 1–60，顯示預計結束時間 |
| | 稽核記 `loosening: true` |
| | 開始或結束失敗時也重新讀取狀態，例如已開始但 portia 重啟失敗 |
| | 勾選的套件必須是這次學到的 |
| | core 重讀報表確認，確認與寫入在同一把鎖內 |
| | 「全選」只勾篩選結果中的列，略過疑似 typosquat 的列 |
| | 沒勾選時「加入」停用 |
| | 「全部捨棄」確認後才送出 |
| | 到期後第一次以 `learn.review` 讀學到的套件時恢復阻擋 |
| | 恢復前先寫一筆 `settings_changed`：`op: end`、`reason: expired` |
| 一鍵允許：網站 | 只有因不在白名單而被封鎖的列 |
| | port 80、443，CONNECT 為 443 |
| | 其他 port 的封鎖加白名單也無效 |
| | 去掉 port 後以網域規則檢查 |
| 一鍵允許：套件 | 只有 `deny:not-allowlisted`，以套件規則檢查 |
| 一鍵允許：確認 | 對話框提醒「名稱來自 agent 的請求，請確認確實需要」 |
| | 網域含 `xn--` 或非 ASCII 字元時，另外標示可能仿冒 |
| | 確認後經網路與套件白名單的 API 加入，同設定頁 |
| | 之後同網域、同套件的列顯示「已允許」 |

畫面偏好存在瀏覽器的 `localStorage`，讀寫失敗時用預設值：

| 鍵 | 內容 |
|---|---|
| `uran.pageSize` | 每頁筆數 |
| `uran.theme` | 主題 |
| `uran.nav` | 導覽收合 |
| `uran.notify` | 核准通知 |
| `uran.bladeWidth` | 右側面板寬度 |
| `uran.boardCardMin` | 總覽處理序列、完成序列卡片的最小寬度 (px) |
| `uran.dashboard` | 總覽的版面：widget 的順序、大小、隱藏，時間範圍，略過的待處理，各 widget 的設定 (用量門檻、逾期分鐘數、Agent 列數) |
| `uran.dashBladeHalf` | 總覽的側邊欄是否放大到視窗的 50% |

### 前端 API

同源、JSON。回應的結構見 [titania 協定](../moons/titania/docs/protocol.md#前端-api-的回應)。

| Method 與路徑 | 用途 |
|---|---|
| `POST /api/login` | 登入，回 token |
| `POST /api/logout` | 登出 |
| `GET /api/session` | 確認 session，只回帳號 |
| `GET /api/overview` | 總覽，快取 5 秒 |
| `GET /api/dashboard?range=` | 總覽的 widget 資料：`range` 只接受 `1h`、`24h`、`7d` (位元組完全相等) |
| `GET /api/quota` | 訂閱配額：5 小時、每週的已用百分比 (0–100 的整數) 與重置時間 |
| `POST /api/decoy/ack` | 解除誘餌檔的鎖：`{name}` (Environment)，放寬；沒有鎖時拒絕；先寫稽核 `decoy` (`action: ack`)，寫不進去就不解除 |
| `GET /api/agents` | Agent |
| `GET /api/agents/detail?name=` | Agent 的設定、用量 |
| `POST /api/agents/save` | 儲存設定：Environment、並行數、分鐘數、規則、模型、監督的 Agent、Supervisor |
| `POST /api/agents/file` | 寫入 `CLAUDE.md` 或 Tool 權限：`{name, file: memory\|settings, text}` |
| `POST /api/agents/delete` | 刪除 Agent：`{name}` |
| | 有 session、Auto 開啟、持有或被指定任務時拒絕 |
| `POST /api/agents/rename` | Agent 改名：`{name, to}`，條件同 `uran agent --rename` |
| `GET /api/environments` | Environment，含 `settings`、`claude_edit` |
| `POST /api/environments/save`、`/api/environments/delete` | 儲存、刪除 |
| `POST /api/environments/rename` | Environment 改名：`{name, to}`，條件同 `uran env rename`；暫時轉送跟著改 |
| `POST /api/environments/claude/save` | Environment 的 CLAUDE.md、settings.json |
| | 高風險欄位要確認，同「設定 → Claude」 |
| `POST /api/environments/claude/edit` | 讓 Agent 修改：`{name, minutes}`，放寬 |
| `POST /api/environments/claude/edit/stop` | 結束 |
| `POST /api/environments/claude/review` | 檢視後套用或捨棄：`{name, apply}` |
| `POST /api/system/apply` | 重建設定已變更的 Environment 容器，即 `GET /api/system` 的 `outdated` |
| | 有 session 的等結束後由 daemon 重建，記在 daemon 的記憶體 |
| `GET /api/tasks?status=open\|all` | 任務 |
| `POST /api/tasks` | 新增 |
| `POST /api/tasks/{id}/cancel` | 取消 |
| `POST /api/tasks/{id}/requeue` | 送回佇列 |
| `POST /api/tasks/mr` | 由既有的 MR 或 Issue 建立任務：`{kind, project, iid, agent, body}`，`kind` 省略為 `mr`，`agent` 省略時由 Auto 的規則挑選 |
| `POST /api/tasks/transfer` | 轉移：`{id, to}` |
| `POST /api/tasks/answer` | 回答 agent 的提問 (`ask_human`)：`{question_id, text}`，任務重新排隊給提問的 agent |
| `GET /api/approvals?status=pending\|all`、`POST /api/approvals/{id}/approve\|deny` | 核准 |
| `GET /api/audit?source=&days=&q=&page=&size=` | 稽核 |
| `GET`、`POST /api/settings/network`、`POST …/network/remove` | 網路白名單 |
| `GET`、`POST /api/settings/packages`、`POST …/packages/remove` | 套件白名單 |
| `GET`、`POST /api/settings/config`、`POST …/config/cancel` | 設定：目前值、儲存、取消提案 |
| `GET`、`POST /api/settings/secrets` | Secret：是否已設定與更新時間、寫入 |
| `GET /api/settings/version` | 版本 |
| `POST /api/csp-report` | CSP 違規寫入 `daemon.log` 與主機稽核 |
| | titania 每分鐘最多轉給 core 10 筆，超過回 429 |
| `GET /api/system` | 系統：每個容器的資源用量、主機上資料目錄所在磁碟的用量 |
| `GET /api/agents/usage` | 每個 agent 的 CPU、RAM、Swap、Background 與程序 (所有 Environment 容器) |
| `GET /api/agents/todos` | 每個 agent 未完成的 todo，唯讀 |
| `GET /api/tasks/{id}/events` | 任務的事件、來源類型與 GitLab 連結 (MR／Issue、專案) |
| `GET /api/auto` | Auto 的狀態 |
| `POST /api/auto/start` | 開啟：`{agent, minutes}` |
| `POST /api/auto/stop` | 關閉：`{agent}` |
| | 空 body 或沒有 `agent` 時關閉全部 |
| `POST /api/auto/order` | 分派順序：`{agents}` |
| `GET /api/mirrors` | mirror 清單 |
| `GET /api/settings/claude` | 使用者層級的 `CLAUDE.md`、`settings.json`、status line 腳本 (`statusline`)，加入的 Skill、Rule、Plugin 等 (`items`) 與登錄的 marketplace (`marketplaces`) |
| `POST /api/settings/claude/save` | 儲存：`{file, text, confirmed}` |
| | `file` 只接受 `memory`、`settings`、`statusline` (固定的位置，不接受路徑) |
| | `statusline` 的 `text` 空白時移除 `hooks/statusline.sh` |
| `POST /api/settings/claude/add` | 取得並預覽，不寫入：`{source, kind?, name?}` |
| `POST /api/settings/claude/add/confirm` | 寫入預覽過的內容：`{token, typed}` |
| `POST /api/settings/claude/remove` | 移除：`{item}` |
| `POST /api/settings/claude/update` | 以追蹤的來源重新取得並預覽，不寫入：`{item}`；以 `/add/confirm` 寫入 |
| `POST /api/settings/claude/marketplaces/add` | 登錄 marketplace：`{source, name?}` |
| `POST /api/settings/claude/marketplaces/remove` | 移除登錄：`{name}` |
| `POST /api/settings/claude/marketplaces/browse` | 取得 `marketplace.json`，列出 plugin 與狀態：`{name}` |
| `GET /api/forwards` | 執行中的轉送 |
| | 永久轉送尚未開始時 `active` 為 false |
| `GET /api/forwards/ports` | Environment 容器內 listen 的 port |
| `POST /api/forwards/start` | 開始：`{environment, port, minutes, permanent}` |
| `POST /api/forwards/stop` | 停止：`{port}`，永久轉送一併從設定移除 |
| `GET /api/audit/summary?days=` | Prospero 報表的摘要 |
| `GET /api/audit/records?kind=&days=&q=&agent=&page=&size=` | Prospero 的逐筆紀錄 |
| `GET /api/audit/host?days=&q=&category=&origin=&event=&page=&size=` | 主機稽核，可篩選 |
| `GET /api/pending` | 待處理 |
| `GET /api/logs?service=&lines=` | log |
| `GET /api/learn` | 學習模式的狀態 |
| `POST /api/learn/start` | 開始：`{minutes}` |
| `POST /api/learn/stop` | 結束 |
| `GET /api/learn/review` | 學到的套件 |
| `POST /api/learn/apply` | 加入勾選的套件：`{packages}` |
| `POST /api/stream` | [即時更新](#即時更新)：`{topics}`，回 `text/event-stream` |
| | titania 處理，topic 的資料經 core 取得 |
| `GET /api/sessions` | 這個帳號的 session，不含 id 與 token |
| `POST /api/sessions/revoke-others` | 登出其他 session |
| | 兩者由 titania 處理，不經 core |

### 控制通道 (core ⇄ titania)

一行一個 JSON，每行 ≤ 1 MiB。

| 方向 | 內容 |
|---|---|
| core → titania 的第一行 | `init`：帳號、密碼雜湊、TLS 憑證與私鑰 (自備憑證優先，否則本機 CA 簽發的 `web.hostname` 憑證) |
| | `web.port`、`web.hostname`、`web.idle_minutes`、`web.max_hours` |
| | titania 再檢查範圍與網域格式，超出時拒絕 init |
| | 憑證的 SAN 不涵蓋 `web.hostname`、私鑰與憑證不配對時拒絕 init |
| titania → core | `{"id", "op", "actor", "args"}` |
| | 同時送出、還沒收到回覆的最多 8 個，其他在 titania 排隊 |
| | 名額在收到回覆或通道中斷時才釋放；titania 等待逾時 (504) 不釋放 |
| | 排隊的時間算在等待時間內 |
| core → titania | `{"id", "ok": true, "result"}` 或 `{"id", "ok": false, "error"}` |

| 情況 | core 的處理 |
|---|---|
| op 不在[權限](#權限)表 | 拒絕 |
| `actor` 不是 `web.user` | 拒絕 |
| 容器的 `io.uran.home` label 不是這個資料目錄 | 不連線 |
| `DOCKER_HOST`、`CONTAINER_HOST` 為未加密的 `tcp://` | 不啟動 WebUI |
| 寫入類 op | 先寫主機稽核，帶 `via: web`、帳號 |
| | 寫不進去就拒絕 |
| 每分鐘超過下表的上限 | 回錯誤，不執行 |
| 同時處理中的請求超過 8 個 | 回錯誤 `the core daemon is busy; try again` |
| | 名額在送出回覆之前釋放 (titania 收到回覆後立即送出的下一個不會被拒) |
| 容器指令：系統、程序、log、報表 | 固定參數 |
| | 服務名稱、行數、紀錄種類只來自列舉 |
| | 關鍵字與 agent 名稱只作為 `prospero records` 的參數值，不經 shell |
| | 只用 daemon 已偵測的容器引擎 |
| | 結果快取 5 秒 |
| | agent 容器內的指令以 `PATH=/usr/bin:/bin` 執行，不用 agent 可寫的 `~/.npm-global/bin`、`~/.local/bin` |
| | `stats` 只查 `ps` 篩出、執行中的 uran 容器 |
| | 系統頁：`ps` 4 秒，之後 `stats` 與 `/proc/meminfo` 平行，各 6 秒 |
| 容器指令的輸出 | 每個指令有時間上限與位元組上限 |
| | 位元組：2 MiB，學習模式的報表 16 MiB |
| | 在自己的程序群組執行 |
| | 逾時、超過上限、或結束後 stdout 仍被孫程序持有時，終止整個程序群組並視為失敗 |
| | 報表容器以 `compose run` 執行，每次用不同的 `--name` |
| | 失敗或逾時時 `rm -f` |
| 容器內的輸出：程序的指令列、log、Prospero | 嚴格解析，格式不符的項目略過 |
| | 遮蔽秘密、清除控制字元、截斷 |
| | 截斷：指令 200、log 每行 500 個字元 |
| | Prospero 紀錄的欄位：`detail` 1000、`name` 300、`outcome` 120、`agent` 64、`group` 32 個字元 |
| | `URAN_AGENT` 在容器內截到 64 bytes |
| Prospero 紀錄的關鍵字與 agent 篩選 | 秘密經 stdin 交給 `prospero records --secrets-stdin` |
| | 在無網路、唯讀的一次性容器執行 |
| | 每個欄位先遮蔽再比對，`total` 也只依遮蔽後的資料計算 |
| | 不能以關鍵字逐字探測秘密 |
| | 沒有秘密清單時 prospero 拒絕 |
| agent 寫的 todo：`agents.todos` | 沒有參數 |
| | 只回未完成的 todo：`open`、`doing` |
| | 遮蔽秘密、隱藏字元換成 `�`、截到 500 個字元 |
| | 合計 ≤ 768 KiB |
| Agent 的 `CLAUDE.md`：`agents.get`、`agents.file` | 檔案在 agent 可寫的 workspace，core 不在主機上讀寫 |
| | core 在 Environment 的容器內以 `exec` 執行固定的 `sh -c` |
| | `PATH=/usr/bin:/bin`，路徑以參數傳入 |
| | 寫入先寫暫存檔再 `mv` |
| | agent 換成 symlink 也只落在容器看得到的範圍 |
| | 讀取最多 64 KiB、15 秒 |
| | 稽核只記內容的 SHA-256 |
| 轉送：`forward.*` | daemon 在 `127.0.0.1:<port>` 監聽 |
| | 每條連線以 `exec` 接到 Environment 容器內的同一個 port，同 `uran forward` |
| | 同時 64 條 |
| | 暫時的轉送最長 480 分鐘，同時 8 個 |
| | 暫時的只在 daemon 的記憶體，daemon 重啟就關閉 |
| | 永久轉送：`permanent: true`，寫進 Environment 的 `forwards` |
| | 永久轉送放寬，稽核記 `loosening` |
| | daemon 啟動時與每 30 秒依設定恢復或停止永久轉送 |
| | port 小於 1024、等於 `web.port` 或已轉送時拒絕 |
| | 暫時的轉送綁不到主機 port 時拒絕 |

| 類別 | core 的每分鐘上限 | 超過時每分鐘另記 |
|---|---|---|
| 讀取 | 1200 | |
| 啟動容器或讀 GitLab 的讀取：`audit.summary`、`audit.records`、`learn.review`、`claude.market_browse` | 30 | |
| 寫入 | 60 | |
| Secret 寫入 | 5 | |
| 其他帳號登入失敗 | 30 | |
| `web.user` 登入失敗 | 20 | `web_login_failed_suppressed` |
| CSP 回報 | 30 | |
| 登入與登出，含 `web.suppressed` | 120 | `web_session_suppressed` |
| 查看 | 120 | `web_view_suppressed` |

## 權限

| 操作 | op |
|---|---|
| 查看狀態、Agent、任務、核准、稽核、設定、白名單、秘密是否已設定、版本 | `status`、`agents.list`、`tasks.list`、`approvals.list`、`audit.query`、`config.get`、`network.list`、`packages.list`、`secrets.status`、`version` |
| 新增、取消任務、送回佇列、指定 MR、轉移 | `tasks.add`、`tasks.cancel`、`tasks.requeue`、`tasks.mr`、`tasks.transfer` |
| 核准、拒絕 | `approvals.decide` |
| 加入、移除網路與套件白名單，包括子網域、`*` | `network.allow`、`network.remove`、`packages.allow`、`packages.remove` |
| 修改直接改的設定，提出、取消待確認的提案 | `config.set`、`config.cancel` |
| 寫入 4 個 Secret | `secrets.set` |
| 查看系統、Agent 的資源與程序、Agent 的 todo、任務詳情、Auto 狀態、稽核摘要與紀錄、主機稽核篩選、待處理、log、學習模式狀態與學到的套件 | `system.stats`、`agents.usage`、`agents.todos`、`tasks.detail`、`auto.status`、`audit.summary`、`audit.records`、`audit.host`、`pending.list`、`logs.get`、`learn.status`、`learn.review` |
| 查看 Agent 的設定與用量、Environment、mirror、使用者層級的 Claude 設定、轉送與 listen 的 port | `agents.get`、`environments.list`、`mirrors.list`、`claude.get`、`forward.list`、`forward.ports` |
| 查看總覽的 widget 資料、訂閱配額 | `dashboard.get`、`quota.get` |
| 解除誘餌檔的鎖 | `decoy.ack` |
| 開啟、關閉 Auto，分派順序 | `auto.start`、`auto.stop`、`auto.order` |
| 新增、修改、改名、刪除 Agent，寫入它的 `CLAUDE.md` 與 Tool 權限；新增、修改、改名、刪除 Environment；寫入使用者層級的 `CLAUDE.md`、`settings.json` | `agents.save`、`agents.rename`、`agents.delete`、`agents.file`、`environments.save`、`environments.rename`、`environments.delete`、`claude.set` |
| 從 GitHub、範圍內的 GitLab 或 marketplace 加入、更新 Skill、Rule、Plugin 等 (預覽後確認)，移除；登錄、移除、瀏覽 marketplace | `claude.add`、`claude.update`、`claude.add_confirm`、`claude.remove`、`claude.market_add`、`claude.market_remove`、`claude.market_browse` |
| 寫入 Environment 的 `CLAUDE.md`、`settings.json`；讓 Agent 修改、結束、檢視後套用或捨棄 | `environments.claude_set`、`environments.claude_edit`、`environments.claude_edit_stop`、`environments.claude_review` |
| 重建設定已變更的 Environment 容器，即系統頁的「套用」 | `system.apply` |
| 開始暫時或永久的轉送、停止轉送 | `forward.start`、`forward.stop` |
| 學習模式的開始、結束、加入勾選的套件 | `learn.start`、`learn.stop`、`learn.apply` |
| titania 自動送出：登入失敗、CSP 回報、登入、登出、查看、未送出的事件數 | `login.failed`、`csp.report`、`session.login`、`session.logout`、`web.view`、`web.suppressed` |

- 放寬的操作：開啟 Auto、讓 Agent 修改、開始轉送、開始學習模式、解除誘餌檔的鎖。
- 放寬的 Environment 修改，稽核記 `loosening: true`。
- 沒有套用提案的 op。
- `auto.start` 沒有指定任務或類型的參數。
- 只在 CLI 的操作：啟動停止整套服務、套用提案、刪除秘密、WebUI 與 db 的密碼、WebUI 的自備憑證 (`uran web cert`)、唯讀的鍵、從主機上的路徑加入 skill、rule、plugin 等、終端機…

### WebUI 的稽核

所有操作都寫主機稽核，帶 `via: web`、`actor`。

| 事件 | 內容 |
|---|---|
| `settings_changed` | 設定、白名單、Secret、Agent、Environment、Claude 設定、Auto、轉送、學習模式的變更，以及系統的套用 |
| `web` | 任務與核准 |
| `decoy` | 解除誘餌檔的鎖：`environment`、`action: ack`、`path`；先寫入，寫不進去就不解除 |
| `claude_add_preview`、`claude_update_preview`、`claude_added`、`claude_removed` | 加入 Skill 等的預覽 (`source`)、更新的預覽 (`item`)、確認 (`item`、`source`、`replacing`、`files`、`runs_code`)、移除 (`item`) |
| `claude_marketplace_add_request`、`claude_marketplace_remove_request` | 登錄、移除 marketplace 的請求 (`source`、`name`)；結果記 `claude_marketplace_add` (`name`、`source`)、`claude_marketplace_remove` (`name`) |
| `claude_market_browse` | 瀏覽 marketplace (`name`；取得前先寫，寫不進去就拒絕) |
| `web_login`、`web_login_failed` | 登入成功、失敗 |
| `web_logout` | `reason`：`user`，登出 |
| | `idle`：閒置超過 `web.idle_minutes` |
| | `expired`：登入滿 `web.max_hours` |
| | `others`：登出其他 session，`count` 為有效 session 的數量 |
| | 沒有其他有效 session 時，`others` 不記 |
| | `evicted`：超過 32 個被淘汰 |
| | `replaced`：同一個瀏覽器重新登入，換掉仍有效的 session |
| | 閒置與到期在之後的第一個請求、新登入或登出其他 session 時記錄 |
| | 帳號或密碼雜湊改變而失效的不記 |
| `web_view` | 使用者操作的 GET 驗證通過、成功回應後，記 `path`、`query` |
| | `query` 是正規化的參數：依 API 的參數順序、重新百分比編碼，最多 512 bytes |
| | core 遮蔽秘密後寫入 |
| | 同一個 API 與正規化的參數 1 分鐘內只記一次 |
| | 即時更新、帶 `X-Uran-Poll` 的背景請求與確認 session 不記 |
| `web_events_suppressed` | titania 沒送到 core 的 `logins`、`logouts`、`views` 數量 |
| | 原因：core 斷線或拒絕 |
| | 或同時送出的超過 16 個，登入登出與查看各自計算 |
| | 或查看超過每分鐘 60 筆 |
| | 在之後第一個送達的事件後補記 |
| | 登入不等 core 回覆，core 斷線時仍可登入 |
| `web_login_failed_suppressed` | `web.user` 登入失敗超過[每分鐘上限](#控制通道-core--titania) |
| `web_session_suppressed`、`web_view_suppressed` | core 端登入登出、查看超過每分鐘上限，記 `per_minute` |
| `web_csp_violation` | CSP 違規，記 `directive` |

主機稽核每天一個日檔，以 UTC 分日，保存 90 天。程序每天第一次寫入時刪除過期的。

| 來源 | 判斷 |
|---|---|
| WebUI | `via: web` 或 `web_*` |
| daemon | actor 不是 `user` 的任務轉換 |
| CLI | 其他 |

## 設定與資料

設定鍵見 [configuration.md](configuration.md#web)。

| 資料 | 位置 | 說明 |
|---|---|---|
| 密碼雜湊 | `~/.uran/secrets/web-password` | argon2id PHC |
| 本機 CA | `~/.uran/tls/web-ca.{crt,key}` | 效期 10 年 |
| | | 名稱限制 `DNS:localhost`：只能簽 `localhost` 與 `*.localhost` |
| | | 重新產生後要再 `uran web trust` |
| 網頁憑證 | `~/.uran/tls/web.{crt,key}` | 效期 397 天 |
| | | SAN 只有 `web.hostname` |
| | | 剩不到 30 天或 SAN 不是 `web.hostname` 時，daemon 下次連上 titania 或 `uran web trust` 時重簽 |
| 自備憑證 | `~/.uran/tls/web-custom.{crt,key}` | `uran web cert` 複製，私鑰 0600，各 64 KiB 以內 |
| | | 有時優先於本機 CA 的憑證；效期與更新由使用者管理 |
| session | titania 記憶體 | 不落地 |

## 限制

- 單一帳號，無角色。
- 一鍵允許的網域與套件名稱來自 agent 的請求，可能是仿冒或外洩用的名稱。
- WebUI 只提醒並標示國際化網域，不判斷名稱是否可信。
- Prompt 只在 `uran audit`。
- worker 稽核不在 WebUI。
- 網站紀錄只有來源 IP，不能依 agent 篩選。
- 自訂網域 (`web.hostname`) 的名稱解析由使用者處理；uran 不改 `/etc/hosts`，也不檢查名稱是否解析到 loopback。
- 自備憑證只檢查 SAN 與私鑰配對，不檢查效期；過期時瀏覽器顯示憑證錯誤。
- Agent 的用量與程序由 agent 容器內的程序自報，agent 可以規避或冒用歸屬，僅供參考。
  - 以 ppid 0 的 exec 根程序的 `URAN_AGENT` 歸屬。
  - 背景程序是根程序以外的程序數。
  - 每個 agent 最多 50 個程序，依 CPU 排序。
  - `/proc/meminfo` 是容器引擎 VM 的數值。
  - 輸出超過 2 MiB 時不顯示，例如數千個程序。
- Tool 頁的 Task、Agent 只顯示 `description`、`subagent_type`，不含給 subagent 的 prompt。
- `logs.get` 的 `daemon` log 含主機路徑，只遮蔽秘密。
- 其他回給 titania 的錯誤不含主機路徑。
- 清單只回最新 200 筆，合計約 768 KiB 內。
- 清單中的內文截到 1000 個字元。
- Agent 的用量來自 hook 的回報，agent 可以偽造或不送，見[用量回報](architecture.md#用量回報-hook)。
- 學習模式的審查沒有相依關係的分組，因為 Portia 不記錄 metadata 中的相依。
- 稽核查詢每個日檔只讀最後 16 MiB、合計 64 MiB。
- 每條連線一次 `exec`，啟動頻率無上限。
- 每個分頁的即時更新一直佔一條連線 (與一個 `exec`)。瀏覽器對同一網站的 HTTP/1.1 連線數有上限 (常見為 6 條)，同時開很多分頁時，其他請求會等待。
- 未加密 `tcp://` 的偵測只看環境變數，`docker context`、`podman system connection` 偵測不到。
- `DOCKER_TLS_VERIFY` 非空且不是 `0` 時視為加密。
- 本機其他程式可以：
  - 持續送錯誤登入，讓帳號一直退避。`uran stop` 後 `uran start` 重置。
  - 以同一個名稱其他 port 的頁面塞滿 `web.hostname` 的 cookie，讓請求超過 64 KiB 被拒。清除 cookie 就恢復。
  - 在 daemon 沒執行時先占用 port。如果也信任 mkcert 等其他 CA，瀏覽器不會警告。

## 實作位置

- `moons/titania`：伺服器在 `src/`、前端在 `web/`、共用驗證在 `proto/`
- `core` 的模組：
  - `commands::web`：控制通道、op 分派
  - `commands::web_admin`：稽核頁、待處理、任務詳情、學習模式、WebUI 事件
  - `commands::web_agents`：Agent、Environment、Auto、mirror、Claude 設定、轉送
  - `commands::monitor`：系統、程序、log
- `moons/prospero` 的 `records` 子指令：稽核頁的逐筆紀錄
