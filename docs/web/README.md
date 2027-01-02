# WebUI

在瀏覽器查看狀態、與 Agent [對話](chats.md) (主對話可指揮 [Thread](threads.md))、讀寫 [GitLab](gitlab.md) 的 MR 與 Issue、管理 Agent 與 Environment、處理任務與核准、調整設定與白名單、寫入 Secret、查詢稽核。只在本機以 HTTPS 提供，預設 `https://uran.localhost:1781`。網域可改為 [`web.hostname`](../configuration.md#web)，仍只監聽 loopback。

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
| `web.hostname` 是 `localhost` 或 `*.localhost`，沒有自備憑證 | 用 uran 本機 CA 簽發的憑證 |
| 有自備憑證 | `web.hostname` 用自備憑證，不用本機 CA |
| `https://uran-artifact.localhost:<web.port>` | [Artifact](artifacts.md#隔離) 專用，只有固定的檔案，一律用本機 CA 的憑證；依 SNI 選憑證，下列請求檢查不適用 |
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
| | 頁面有未儲存的修改時留在該分頁的記憶體，以重新登入的畫面蓋住，期間不顯示頁面內容 |
| | 輸入中的 Secret、私有 registry 憑證立即從頁面與記憶體清掉，重新登入的畫面會說明 |
| | 同一個帳號登入後接著編輯，焦點回到原本的欄位；換帳號時清除。留言與對話的草稿相同 |
| | 一個分頁登入後，其他停在登入畫面的分頁一起恢復 (先確認是同一個帳號) |
| | 不延長 session，草稿不寫入瀏覽器的儲存空間 (按[重新整理](#前端是舊版時)時暫存除外) |
| | 以 wall clock 計時，主機睡眠的時間也算 |
| | 時鐘倒退到登入或最後操作之前時失效 |
| 背景請求 | 帶 `X-Uran-Poll: 1`，不算操作 |
| | [即時更新](#即時更新)的串流不論有沒有帶，都不算操作 |
| 登出 | 有未儲存的修改時先確認 |
| | 刪除 session，回 `Clear-Site-Data: "cache", "storage"` |
| | 清除同一個瀏覽器所有分頁的草稿 (以 BroadcastChannel 通知，不含資料) |
| titania 重啟、帳號或密碼雜湊改變 | 所有 session 失效 |
| session 超過 32 個 | 最舊的失效，記 `web_logout`、`reason: evicted` |

### 前端是舊版時

更新 uran 後，還開著的分頁與安裝成 app 的視窗 (PWA) 仍是舊的前端。頁面與每個回應都帶 build id，兩者不同時，頁首與登入畫面顯示「這是舊版畫面，請重新整理」與「重新整理」按鈕。

- **build id**：`index.html` 與所有前端檔案的 SHA-256 前 16 個 hex。前端沒有改變的更新不提示。
- **uran 已換成新版而服務還是舊版時**：重新整理仍是舊的前端。例如有回合執行中時執行 `uran start`，服務會沿用舊版。系統頁、設定頁與待辦顯示「uran 已更新」，按[套用並重啟](#重啟)後才換
- **何時發現**：任何回應都會比對。另外，切回視窗時問一次 (10 秒內收到過回應就不問)；登入畫面沒有即時更新，看得到時每分鐘問一次。一直開著、沒有操作的視窗因此也會提示
- **不自動重新整理**：按下才載入，不打斷輸入。按下後先確認 uran 有回應 (最多等 10 秒)，沒有回應時留在原頁並說明。
- **草稿**：留言、對話與任務回答的草稿保留，新對話連同選的 Agent。離開頁面時暫存在這個分頁的 `sessionStorage`，新的頁面一載入就讀回並刪除；以別的帳號登入時清除。確認有回應之後才停止而載入失敗時，暫存留到這個分頁下次載入或關閉，在別的分頁登出不會清除。
- **其他未儲存的修改**：不保留 (含選到一半的回答、學習模式與 GitLab 清單的勾選、設定頁填到一半的欄位、開著的對話框、正在送出的內容)，先確認才重新整理。Secret 與憑證不暫存。
- 寫入還沒收到結果，或草稿放不進 `sessionStorage` 時，也先確認才重新整理。
- **多個分頁**：一個分頁發現後，同一個瀏覽器的其他分頁一起提示。

### 即時更新

會自動更新的畫面資料由 titania 以 SSE 推送，分頁不輪詢 (隱藏分頁的瀏覽器通知除外)。同一份資料所有連線共用一次抓取。事件格式見 [titania 協定](../../moons/titania/docs/protocol.md)。

```
分頁 A (leader) ──POST /api/stream {A、B、C 的 topic 聯集}──► titania：每個 topic 每 3 或 10 秒取一次，內容改變才推送
   ▲  │ BroadcastChannel：事件與連線狀態                          │
   │  ▼                                                          ▼
分頁 B、視窗 C (送出自己的 topic)                                core (同時最多 8 個請求，見控制通道)
```

- **連線**：同一個瀏覽器的所有分頁與視窗 (含安裝成 App 的視窗) 共用一條 `POST /api/stream`，body `{"topics": [...]}`
    - titania 只用 HTTP/1.1，瀏覽器對同一個 origin 最多 6 條連線；共用後開再多視窗也只佔一條
    - 以 Web Locks 選出一個分頁 (leader) 連線，訂閱為所有分頁的聯集；事件與斷線狀態以 BroadcastChannel 分給其他分頁，各分頁只處理自己訂閱的 topic
    - 聯集超過 32 個 topic 時拆成多條；共用的連線被拒絕 (400，例如更新後仍開著舊版的分頁) 後，這個 leader 改為每個分頁各一條，有問題的分頁單獨重試
    - titania 只要有一個 topic 不收就拒絕整條連線，所以新增自動更新的 API 時要加進 `Route::streamable` (`web/tests/streamable.test.ts` 會檢查)
    - 分頁每 10 秒重送自己的訂閱，關閉時撤回；leader 超過 30 秒沒收到某分頁的訂閱就移除
    - leader 關閉時鎖釋放，下一個分頁接手並立即重新連線
    - 瀏覽器沒有 Web Locks 或 BroadcastChannel 時，每個分頁自己連線
    - 隱藏的分頁不訂閱，回到前景時重新加入；leader 隱藏時仍替其他分頁連線
    - 例外：開啟核准通知 (設定 → 一般) 時，隱藏的分頁每 60 秒以 `GET /api/overview` (帶 `X-Uran-Poll: 1`，不延長閒置時間) 讀待核准數，更新分頁標題，增加時發通知；開啟核准通知或 Agent 通知時同樣每 60 秒讀 `GET /api/notices`
    - 登入到期後收不到通知：隱藏的分頁發最後一則「已登出，重新登入前收不到通知」
    - leader 5 秒沒有回覆 (例如被瀏覽器凍結) 時，看得到的分頁先自己連線，它回覆後再共用
    - 連不上 (網路錯誤或 5xx) 時頂端顯示斷線與重試的秒數
    - 伺服器每秒至少送一次 (`: ping`)。10 秒沒收到時當作斷線：顯示在頂端並重新連線
    - 回到分頁、網路恢復、電腦喚醒時，3 秒沒收到資料的立即重連，等待重試的不再等；開著的對話從最後一筆之後補讀一次
    - 瀏覽器 15 秒不讀取時結束
- **第一次載入、重新整理按鈕**：用一般的 `GET`，算使用者操作
- **topic**：下表 `GET` API 的路徑加查詢字串，例如 `/api/logs?service=egress&lines=100`；[其他主機](../hosts.md)的為 `/api/h/<主機>/…`
    - 查詢參數的檢查同該 API
    - 每條 1–32 個，完全相同的重複時 400
- **抓取間隔**：`/api/approvals`、`/api/notices`、`/api/pending`、`/api/tasks`、`/api/chats`、`/api/chats/events`、`/api/chats/threads`、`/api/chats/artifacts`、`/api/schedules`、`/api/flows`、`/api/flows/run`、`/api/lobby`、`/api/system/restart/status`、`/api/confirmations`：3 秒
    - `/api/chats/jobs`、`/api/chats/job-log`：5 秒
    - `/api/gitlab/mine`、`/api/gitlab/watch`：60 秒
    - 其他：10 秒
    - WebUI 的寫入成功或逾時 (504) 後，所有 topic 立即重取；逾時或瀏覽器斷線後 core 才完成的，完成時再重取
    - 同時最多 4 個，core 的 8 個名額至少留一半給使用者
- **session**：每秒重新檢查 session 與 CSRF token，失效時結束串流
    - 不延長閒置時間，不記 `web_view`
- **上限**：同時 16 條串流，超過回 503
    - 所有串流的 topic 合計 64 個，超過回 503
    - 相同的 topic 只算一個

可訂閱的 API：

| API | 查詢參數 |
|---|---|
| `/api/overview`、`/api/agents`、`/api/agents/usage`、`/api/system`、`/api/system/restart/status`、`/api/settings/version`、`/api/auto`、`/api/environments`、`/api/forwards`、`/api/forwards/ports`、`/api/mirrors`、`/api/pending`、`/api/quota`、`/api/learn`、`/api/terms`、`/api/notices`、`/api/schedules`、`/api/flows`、`/api/confirmations` | 無 |
| `/api/tasks` | `status`、`q` |
| `/api/approvals`、`/api/chats` | `status` |
| `/api/chats/events` | `id`、`after` |
| `/api/chats/threads`、`/api/chats/jobs` | `id` |
| `/api/chats/job-log` | `id`、`name`、`lines` |
| `/api/dashboard`、`/api/usage` | `range` |
| `/api/usage/session` | `agent`、`session` |
| `/api/gitlab/mine` | `tab` |
| `/api/gitlab/watch` | 無 |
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
| JSON 符合[資料驗證](validation.md) | 400，回傳欄位名稱 |
| method 在白名單，不含 `OPTIONS` | 405，不回 `Access-Control-*` |

- 頁面導覽的 `Sec-Fetch-Site` 可為 `none`。
- `GET /probe` 接受跨站請求：固定回空的 204，供 Artifact 確認隔離有沒有生效。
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

- `web.hostname = localhost` 時，`localhost:<其他 port>` 的頁面收得到；`uran forward` 與轉送因此不接受 `localhost`。
- 預設的 `uran.localhost` 與 `localhost`、`127.0.0.1` 是不同 site，收不到 session cookie，也寫不進同名的 `__Host-` cookie。
- `uran.localhost:<其他 port>` 的頁面收得到也寫得進。`uran forward` 與 WebUI 的 http 轉送不接受這個名稱，見 [`uran forward`](../cli/agents.md#uran-forward)。不經 uran 開的伺服器不在此限。
- 只有 cookie 沒有 token 一律拒絕。

### 安全 header

| Header | 值 |
|---|---|
| `Content-Security-Policy` | `default-src 'none'; script-src 'nonce-<n>' 'strict-dynamic'; style-src 'nonce-<n>'; img-src 'self' data:; font-src 'self'; connect-src 'self'; manifest-src 'self'; form-action 'self'; frame-src https://uran-artifact.localhost:<web.port>; frame-ancestors 'none'; base-uri 'none'; object-src 'none'; worker-src 'none'; require-trusted-types-for 'script'; trusted-types 'none'; report-to csp` |
| `Reporting-Endpoints` | `csp="/api/csp-report"` |
| `Cross-Origin-Opener-Policy` | `same-origin` |
| `Cross-Origin-Embedder-Policy` | `require-corp` |
| `Cross-Origin-Resource-Policy` | `same-origin` |
| `Origin-Agent-Cluster` | `?1` |
| `X-Content-Type-Options` | `nosniff` |
| `X-Frame-Options` | `DENY` |
| `Referrer-Policy` | `no-referrer` |
| `Permissions-Policy` | 除 `clipboard-write=(self "https://uran-artifact.localhost:<web.port>")` 外全部關閉 |
| `Cache-Control` | `no-store` |
| `X-Uran-Build` | 前端內容的識別，16 個小寫 hex，見[前端是舊版時](#前端是舊版時) |
| `X-DNS-Prefetch-Control` | `off` |
| `Server`、`Strict-Transport-Security` | 不送 |

- HSTS 會作用到同一個網域的所有 port，例如 `uran.localhost`，所以不送。
- `<n>`：每次回應頁面產生的 128 bit 隨機值。
- `<script>`、`<link rel="stylesheet">` 帶同一個 nonce 與 `sha384` 的 SRI。

### 資料驗證

見 [validation.md](validation.md)。

### 設定

每個鍵的級別由 core 的級別表決定，表外的鍵一律拒絕。用 `null` 恢復預設也走同一張表。其中不會立即生效的設定，由[套用](#套用設定)或下次 `uran start` 套用。

| 級別 | 鍵 | 儲存時 |
|---|---|---|
| 直接改 | `engine`、`agent.memory`、`agent.cpus`、`agent.git_user_name`、`agent.git_user_email`、`agent.image_max_age_days`、`agent.npm_min_age_days`、`agent.telemetry`、`agent.audit_source`、`agent.git_discard`、`agent.lsp`、`agent.decoys`、`agent.decoy_locations`、`agent.prevent_sleep`、`agent.vm_cache`、`agent.remote_control`、`agent.browser_view`、`agent.project_maps`、`flows.enabled`、`schedules.enabled`、`updates.check`、`backup.enabled`、`backup.agent_files`、`cleanup.*` | 直接寫入，放寬的也不另外確認 |
| | `gitlab.*`，`gitlab.url` 除外 | |
| | `db.enabled`、`db.create_databases`、`web.dev_port`、`web.idle_minutes`、`web.max_hours`、`web.chat_minutes`、`web.background_minutes`、`web.chat_images`、`web.suggest_replies`、`web.artifacts`、`web.artifact_comments`、`web.reply`、`web.agent_reply`、`web.relay_words`、`web.step_reminder`、`web.search`、`web.new_chat_agent`、`web.self_wakes`、`web.watch_wakes_per_day`、`web.watch_pipelines`、`permissions.redefine`、`permissions.package_source`、`auto_restart`、`tool_scan.*` | |
| 要在終端機確認 | `workspace`、`gitlab.url` | 存成提案，在終端機執行 [`uran confirm`](../cli/README.md#uran-confirm) 才套用；`config.get` 回傳提議的值 (遮蔽秘密) |
| | | 與目前值相同時不建提案，包括未設定時恢復預設 |
| 唯讀 | `web.enabled`、`web.port`、`web.hostname`、`web.user`、`agent.apt_packages` | 顯示目前值與[在終端機怎麼改](components.md#顯示與操作) |

- `gitlab.*` 包括 `gitlab.mr.max_related`、`gitlab.force_push*`、`gitlab.exclude.*`、`gitlab.read_mr_out_of_scope`、`gitlab.comment_prefix`、`gitlab.comment_suffix`、`gitlab.mr.triggers`、`gitlab.issue.triggers`、`gitlab.mr.comments`、`gitlab.issue.comments`、`gitlab.comment_any`、`gitlab.label_any`、`gitlab.read.*`。
- 直接改的放寬變更，稽核記 `loosening: true`。放寬的條件同 CLI 的 `--yes`。

`[agents]`、`[environments]` 不在級別表，由 Agent、Environment 的 op 修改，規則相同。

- **寫入**：在全域鎖內重讀 `settings.toml`，有等待確認的遷移就拒絕
    - 一個變更不合格就全部不寫
    - 先寫稽核，寫不進去就拒絕
- **稽核**：`settings_changed`，帶 `via: web`、`actor`
    - 寫入：`op: set`，含每個鍵的 `old`、`new`、`loosening`
    - 提案：`op: propose`
    - 取消：`op: cancel`
- **提案**：每個鍵最多一筆，新的取代舊的
    - 全部最多 8 筆
    - 1 小時後過期
    - 綁定提出時該鍵的有效值 (套用預設值後)，之後該鍵改變就作廢；其他設定的變更、預設值的寫出不影響
    - 套用或拒絕後刪除
    - 不含 Secret
- **Secret**：只接受 `anthropic-api-key`、`claude-oauth-token`、`github`、`gitlab-bot-token`、`github-app-key`，`db-*`、`web-password` 拒絕
    - 私有 registry 的憑證 `registry-<名稱>` 只在新增 registry 時寫入
    - 已設定的也直接覆蓋
    - 不能刪除、不能讀出
    - core 寫入後立即把新值加入遮蔽
    - 稽核只記名稱
    - titania 不記錄、不回傳值

### 套用設定

執行中的 core daemon 讀入的設定與現在的不同，或 uran 已換成新版時，系統頁與設定頁顯示橫幅。按下後 daemon 以獨立的程序執行 `uran start`，只重啟有變更的部分：

| 變更 | 套用時 | 執行中的回合 |
|---|---|---|
| `gitlab.*`、`github.*` (下一列的除外)、Secret 的值、`web.idle_minutes`、`web.max_hours` | daemon 直接換上，重新連線到 oberon 或 titania | 繼續，立刻用新設定 |
| `agent.*` 的資源、git 作者、套件、LSP、`db.enabled` | 同上，另重建 image、db 或 agent 容器 | 繼續；容器等 session 結束後才重建 |
| `gitlab.enabled`、`gitlab.url`、`github.enabled`、`github.app_id`、GitHub App 私鑰、設定或移除 `gitlab-bot-token` | 重啟 daemon，重建 connector | 等它結束，或中斷 |
| `web.enabled`、`port`、`hostname`、`user`、設定或移除 WebUI 密碼、`workspace`、`engine`、uran 換版 | 重啟 daemon | 等它結束，或中斷 |

- 不必重啟的按「套用」就開始；會登出 WebUI 或中斷對外連線時先確認。同時有要重啟的變更時，整批都以重啟套用
- 換上設定前，先等進行中的 GitLab、GitHub 寫入送完；期間超過 1 分鐘時暫時不接新的，再過 1 分鐘仍沒送完就放棄，原本的設定照舊
    - 自動套用的，10 分鐘後再試；`uran agent` 只等 5 秒，沒換上時照樣開始 session
- 按下之後設定又改成要重啟的，這次就失敗並說明，不會中斷回合
- 換掉的 Secret，舊值在 daemon 重啟前仍算秘密：留言與 push 含有它時照樣擋下
- 在終端機執行 `uran start`、`uran agent` 也依同一張表

#### 重啟

要重啟的顯示「套用並重啟」，由 `uran start` 停止舊的 daemon、啟動新的。

```mermaid
stateDiagram-v2
    [*] --> 待套用: 設定改變
    [*] --> 待套用: uran 換成新版
    待套用 --> 等待: 等回合結束後重啟
    待套用 --> 重啟中: 立即重啟
    等待 --> 待套用: 取消重啟
    等待 --> 重啟中: 回合都結束，或立即重啟
    重啟中 --> [*]: 成功
    重啟中 --> 待套用: 失敗，舊的 daemon 還在時繼續執行
```

- **等待**：執行中的對話、Thread 與任務回合照常完成；不開始新的回合
    - 開始對話、送出下一句時回錯誤；在執行中的回合送出的照常排入
    - 排入的訊息、任務佇列、排程與喚醒留著，重啟後繼續；等待期間到時間的排程在重啟後執行一次，不算錯過 (原本就算[錯過](schedules.md#錯過)的除外)
    - 其他 uran 正在建置或啟動服務時，等它完成才開始
    - 等待期間把設定改回原樣，就不重啟並恢復
    - 只把要重啟的設定改回時，其餘的立刻套用，不再等回合
    - 等待不落地：daemon 在等待時停止的話，等待就取消
- **立即重啟**：中斷執行中的回合，標為失敗，不自動重跑；正在送出的 GitLab 留言與更新也會中斷，結果不明，先到 GitLab 確認
- **GitLab 的寫入**：等待時先送完進行中的留言與更新 (取得 Skill 等的內容時也是)，包括 agent 以 MCP tool 做的；重啟開始後的請求回錯誤，稍後再試；已核准、還沒送的回覆在重啟後送出
- **開著 session 的 Environment**：容器在 session 結束後才套用新設定，同系統頁的「套用」
- **`uran-bg` 的程式**：要重建環境容器時會停止
- **中斷的範圍**：WebUI 短暫斷線；暫時的轉送停止，主對話排定的代核准取消 (改由你決定)，詢問時選的暫時允許失效；`uran agent` 的 session 不中斷
    - WebUI 的開關、網址、帳號或密碼有變更時，頁面不會自動恢復，要以新的設定重新登入，確認對話框會寫明
    - `workspace`、`engine` 與換版會重建所有服務，另外登出 WebUI，session 的對外連線短暫中斷，確認對話框會寫明
- **拒絕**：沒有設定或新版要套用、有等待確認的設定遷移、重啟已在進行中
- **不略過確認**：`workspace`、`gitlab.url` 仍要先在終端機執行 `uran confirm`
- **放寬立即生效**：存檔的放寬在按下後生效，不必再到終端機執行 `uran start`
- **失敗**：橫幅顯示原因，最多 1 小時，之後重啟成功或設定改回原樣就不再顯示，詳細在 daemon log。舊的 daemon 已停止而新的沒有啟動時 WebUI 連不上，要在終端機執行 `uran start`
- agent 沒有套用或重啟的 MCP tool

#### 自動套用

[`auto_restart`](../configuration.md#auto_restart) (預設關閉) 開啟時，最後一次修改 2 分鐘後自動套用。不必重啟的不等回合；要重啟的，沒有執行中的回合時才開始，也不擋下新的回合來等待。

下列情況一律不自動套用，仍可自己按：

- 會重建 image、服務或執行中的 agent 容器的變更 (例如 `agent.lsp`、`db.enabled`、`agent.memory`)
- 改變 WebUI 的開關、網址、帳號或密碼
- uran 的執行檔換過
- 同一份設定已自動套用失敗，或你取消過
- 有等待確認的設定遷移

要重啟的，下列情況也不自動進行：

- 有開著的 `uran agent` session
- 有暫時的轉送 (含 `uran forward`)、主對話排定的代核准、還沒到期的暫時允許，或還沒確認的 Skill 等的預覽

### 更新 Claude Code

版本頁的「更新」在背景以獨立的程序執行 [`uran update claude`](../cli/README.md#uran-update)，輸出在 daemon log。與在終端機執行不同的是，它只換 image，不執行 `uran start`：不套用等著的設定，也不重啟 daemon。

- **沒有參數**：只能更新到 uran 自己查到的版本，不能指定版本或重建整個 image
- **進行中**：版本頁顯示「更新中」；離開頁面或 daemon 重啟都不影響
- **拒絕**：已在更新、有設定要重建整個 image 才生效、重啟等待或進行中、有等待確認的設定遷移、uran 的執行檔已換過
- **失敗**：版本頁顯示原因 24 小時，沿用舊的 image 與容器，可以再按一次
- agent 沒有更新的 MCP tool

## 介面

| 內容 | 文件 |
|---|---|
| 各頁的內容與操作 | [畫面](screens.md) |
| 各頁共用的元件與顯示 | [共用元件](components.md) |
| 設計規範與檢查流程 | [設計規範](design.md) |
| 對話的行為、API、稽核與限制 | [對話](chats.md) |
| GitLab 頁與總覽的 GitLab widget | [GitLab 頁](gitlab.md) |
| 主對話指揮 Thread、喚醒與上限 | [Thread](threads.md) |
| 用 `@` 直接指揮所有 Agent、Agent 之間接力 | [對話大廳](lobby.md) |
| 定期排程、Agent 自己的稍後喚醒、盯 MR | [排程](schedules.md) |
| 自訂 Agent 的工作流程：接續、迴圈、委員會、分頭進行、由你確認 | [流程](flows.md) |
| 等你的事：提問、通知、審核、追認 | [待辦](inbox.md) |
| Agent 的留言、label 與 reviewer 在送出前給你審核 | [送出前的審核](reviews.md) |
| Agent 先做、之後請你追認的決定 | [追認](confirmations.md) |
| Agent 的檢討：提出、核准、移除與整理到 `CLAUDE.md` | [自我改善](../improve.md) |
| 前端 API、core 與 titania 的控制通道 | [API](api.md) |

## 權限

| 操作 | op |
|---|---|
| 查看狀態、Agent、任務、核准、稽核、設定、白名單、秘密是否已設定、版本 | `status`、`agents.list`、`tasks.list`、`approvals.list`、`audit.query`、`config.get`、`network.list`、`packages.list`、`secrets.status`、`version`、`terms.get`、`config.check` (只模擬，不寫入) |
| 查看主機連線 (位址、指紋、公鑰、可指揮的 Agent、連進來的電腦)、自備憑證的到期日、資料目錄；不含私鑰與密碼 | `access.get` |
| 新增、取消任務、送回佇列、重新開啟、指定 MR、批次分派、轉移 | `tasks.add`、`tasks.cancel`、`tasks.requeue`、`tasks.reopen`、`tasks.mr`、`tasks.dispatch`、`tasks.transfer` |
| 回答 Agent 的提問 (`ask_human`) | `tasks.answer` |
| 核准、拒絕，核准回覆時送出編輯後的內容 | `approvals.decide` |
| 查看 Agent 提出的回覆 | `approvals.reply` |
| 查看核准的完整摘要與要送出的全文 | `approvals.text` |
| 查看 MR 任務上 bot 的 draft note | `tasks.drafts` |
| 送出看過的、刪除一則 bot 的 draft note | `tasks.draft_publish`、`tasks.draft_delete` |
| 加入、移除網路與套件白名單，包括子網域、`*` | `network.allow`、`network.remove`、`packages.allow`、`packages.remove` |
| 暫停、恢復白名單上的網域與套件 | `network.pause`、`packages.pause` |
| 修改直接改的設定，提出、取消要在終端機確認的提案 | `config.set`、`config.cancel` |
| 寫入 4 個 Secret | `secrets.set` |
| 查看一段遠端控制的對話 | `agents.remote_chat` |
| 查看系統、Agent 的資源與程序 | `system.stats`、`agents.usage` |
| 查看任務詳情、任務回合的狀態 | `tasks.detail`、`auto.status` |
| 查看稽核摘要與紀錄、主機稽核篩選 | `audit.summary`、`audit.records`、`audit.host` |
| 查看通知 | `notices.list` |
| 查看待辦的提醒、log、學習模式狀態與學到的套件 | `pending.list`、`logs.get`、`learn.status`、`learn.review` |
| 查看 Agent 的設定與用量、Environment、mirror | `agents.get`、`environments.list`、`mirrors.list` |
| 刪除沒有使用的 mirror | `mirrors.delete` |
| 查看自動清理的狀態、立即清理 | `cleanup.status`、`cleanup.run` |
| 查看使用者層級的 Claude 設定、轉送與 listen 的 port | `claude.get`、`forward.list`、`forward.ports` |
| 查看總覽的 widget 資料、訂閱配額 | `dashboard.get`、`quota.get` |
| 查看用量分析與 session 的時間軸 | `usage.get`、`usage.session` |
| 解除誘餌檔的鎖 | `decoy.ack` |
| 查看對話、事件、Thread 與 repo 的變更 | `chats.list`、`chats.events`、`chats.threads`、`chats.diff`、`chats.image`、`chats.file`、`chats.files`、`chats.browser`、`chats.upload_read`、`chats.commands` |
| 查看背景工作與輸出；停止 | `chats.jobs`、`chats.job_log`；`chats.job_stop` |
| 在電腦上開啟對話提到的檔案；給加入這台的另一台電腦抓副本 (WebUI 不能用) | `chats.file_open`；`chats.file_read` |
| 接手瀏覽器與交還；接手時的滑鼠與鍵盤 | `chats.browser_hold`；`chats.browser_input` |
| 開始對話、送出下一句 (回合中排入)、立即送出、附加檔案、取消排入、停止、封存、取消封存、改名、改模型與思考深度 | `chats.start`、`chats.send`、`chats.send_now`、`chats.upload`、`chats.unqueue`、`chats.stop`、`chats.close`、`chats.reopen`、`chats.rename`、`chats.model` |
| 查看排程；新增、修改；啟用、暫停、立即執行、刪除 | `schedules.list`、`schedules.save`、`schedules.act` |
| 查看流程與執行；新增、修改、刪除、執行；同意、退回、再試、跳步、停止、繼續、修改這次的流程；版本與還原 | `flows.list`、`flows.get`、`flows.run`、`flows.versions`、`flows.save`、`flows.restore`、`flows.remove`、`flows.start`、`flows.act` |
| 查看大廳的話題；`@` Agent；再試一次、繼續接力 | `lobby.list`、`lobby.send`、`lobby.act` |
| 查看 Agent 等你審核的留言與變更；採用、修改、略過；送出 | `reviews.list`、`reviews.decide`、`reviews.submit` |
| 還原後暫停的事：查看、繼續或不做 | `restored.list`、`restored.decide` |
| 其他主機改過的記憶：查看、收下或不收 | `memories.list`、`memories.decide` |
| 資料庫的一主一備：查看；設備庫、升級、換主庫、選一台留下、停止 | `db.pair`、`db.pair_act` |
| 查看追認；同意、之後再說、移回；修改 | `confirmations.list`、`confirmations.act`、`confirmations.change` |
| 查看 Agent 等你審核的留言與變更；採用、修改、略過；送出 | `reviews.list`、`reviews.context`、`reviews.decide`、`reviews.submit` |
| 查看追認；同意、之後再說、移回；修改 | `confirmations.list`、`confirmations.context`、`confirmations.act`、`confirmations.change` |
| 回答 Agent 的權限詢問 | `chats.permit` |
| 查看範圍內的 MR、Issue、我的 GitLab、追蹤 | `gitlab.list`、`gitlab.item`、`gitlab.milestones`、`gitlab.mine`、`gitlab.watch_list` |
| 以 bot 身分更新 MR、Issue 與留言，含 approve 與 merge | `gitlab.update` |
| 追蹤、記下已開啟 | `gitlab.watch`、`gitlab.seen` |
| 查看、修改內建規則與動作的權限模式 | `permissions.list`、`permissions.set` |
| 查看、修改內容掃描的規則，試一段文字 | `tool_scan.list`、`tool_scan.save`、`tool_scan.remove`、`tool_scan.try` |
| 解除對話「對外的動作都要核准」 | `tool_scan.release` |
| 查看、新增、移除私有套件 registry，換憑證，調整順序與轉向公有 registry 時的處理 | `upstreams.list`、`upstreams.add`、`upstreams.remove`、`upstreams.order`、`upstreams.redirect`、`upstreams.credential` |
| 刪除 agent 登記的 repo | `repos.remove` |
| 查看、套用等待確認的設定遷移 | `migrations.list`、`migrations.apply` |
| 新增、修改、改名、刪除 Agent | `agents.save`、`agents.rename`、`agents.delete` |
| 寫入 Agent 的 `CLAUDE.md` 與 Tool 權限 | `agents.file` |
| 移除 Agent 的檢討 | `agents.lesson_remove` |
| 查看、搜尋、修改、刪除 Agent 的記憶 | `agents.memories`、`agents.memory`、`agents.memory_save`、`agents.memory_delete` |
| 請 Agent 整理記憶之前先備份 | `agents.memory_backup` |
| 新增、修改、改名、刪除 Environment | `environments.save`、`environments.rename`、`environments.delete` |
| 新增、換值、改說明、暫停、恢復、移除給 agent 的 secret | `env_secrets.set`、`env_secrets.pause`、`env_secrets.unset` |
| 新增、更換、改說明與遮蔽、暫停、恢復、移除給 agent 的機密檔案 | `env_secret_files.set`、`env_secret_files.pause`、`env_secret_files.unset` |
| 新增、移除 MCP Server | `mcp.add`、`mcp.remove` |
| 抓取 SSH 主機的指紋；加入、修改、暫停、恢復、移除 SSH 登入 | `ssh.scan`；`ssh.add`、`ssh.edit`、`ssh.pause`、`ssh.remove` |
| 寫入使用者層級的 `CLAUDE.md`、`settings.json` | `claude.set` |
| 從 GitHub、範圍內的 GitLab 或 marketplace 加入、更新 Skill、Rule、Plugin 等，先預覽再確認 | `claude.add`、`claude.update`、`claude.add_confirm` |
| 移除 Skill、Rule、Plugin 等 | `claude.remove` |
| 登錄、移除、瀏覽 marketplace | `claude.market_add`、`claude.market_remove`、`claude.market_browse` |
| 寫入 Environment 的 `CLAUDE.md`、`settings.json` | `environments.claude_set` |
| 讓 Agent 修改、結束、檢視後套用或捨棄 | `environments.claude_edit`、`environments.claude_edit_stop`、`environments.claude_review` |
| 重建設定已變更的 Environment 容器，即系統頁的「套用」 | `system.apply` |
| 更新 Claude Code，即版本頁的「更新」 | `system.update_claude` |
| 套用設定，必要時重啟：等回合結束、立即、取消；查看狀態 | `system.restart`、`system.restart_status` |
| 開始暫時或永久的轉送、停止轉送 | `forward.start`、`forward.db`、`forward.stop` |
| 學習模式的開始、結束、加入勾選的套件 | `learn.start`、`learn.stop`、`learn.apply` |
| titania 自動送出：登入失敗、CSP 回報、登入、登出、查看、未送出的事件數 | `login.failed`、`csp.report`、`session.login`、`session.logout`、`web.view`、`web.suppressed` |

- 放寬的操作：重新開啟任務、讓 Agent 修改、加入 SSH 登入、修改它的主機、帳號或 key、新增給 agent 的 secret、新增 MCP Server、讓 Agent 使用 MCP Server、開始轉送、開始學習模式、解除誘餌檔的鎖、開始對話、送出下一句、接手瀏覽器、新增與修改排程、啟用與立即執行排程、新增、修改與還原流程、執行流程與接續執行、送出追認的修改、送出審核過的留言與變更、允許權限詢問、新增可指揮的 Agent、恢復暫停的網域、套件、SSH 登入、secret 與機密檔案、重新打開 Agent 關掉的內建 tool、調高 Agent 等待中的核准上限、GitLab 的 approve、merge、設為機密、新增私有 registry、把 `public` 排到私有 registry 之前、套用設定遷移、開啟 `auto_restart`。
- 放寬的 Environment 修改，稽核記 `loosening: true`。
- 沒有套用提案的 op。
- 只在 CLI 的操作：加入時匯入既有的 SSH 私鑰、讓一把 key 登入多台主機、停止整套服務、沒有設定要套用時的重啟、套用提案、刪除秘密、WebUI 與 db 的密碼、WebUI 的自備憑證 `uran web cert`、唯讀的鍵、從主機上的路徑加入 skill、rule、plugin 等、終端機…

### WebUI 的稽核

所有操作都寫主機稽核，帶 `via: web`、`actor`。

- `settings_changed`：設定、白名單、Secret、Agent、Environment、Claude 設定、轉送、SSH 登入、學習模式的變更，以及系統的套用
    - 給 agent 的 secret 記 `key: environments.<名稱>.secrets`、secret 的名稱與有沒有換值，不記值
    - 暫停、恢復記 `op: pause`、`resume`：一次一筆，多個時以 `items` 列出
    - MCP Server 記 `key: environments.<名稱>.mcp`、名稱、網址、`secret` 的名稱與開放的 `domain`；移除時記原本可用的 Agent
    - 加入 SSH 登入記 `key: ssh.<名稱>`、`environment`、目的地與核對過的 `host_key` 指紋
    - 修改 SSH 登入記 `op: set`、新的 `name`、`from` (原本的目的地)、`value`、`host_key` 指紋、公鑰的 `fingerprint` 與 `key_changed`；只改名稱時 `loosening: false`
    - 套用與重啟：`key: core`、`op: restart`、`mode` 為 `wait`、`now`、`reload` (不必重啟)、`cancel` (你按的) 與 `start`、`auto` (真正開始時由 daemon 記，`via: daemon`)，要套用的設定含放寬時 `loosening: true`。先寫入，寫不進去就不重啟
    - 不重啟就換上設定：`key: core`、`op: reload`、`via: daemon`、`loosening`，含由終端機的 `uran start` 觸發的。先寫入，寫不進去就不換
    - 更新 Claude Code：`key: agent.image`、`op: update_claude`。先寫入，寫不進去就不更新
- `web`：任務與核准，以及抓取 SSH 主機的指紋 (`op: ssh.scan`，連線前先寫，寫不進去就不連線)
    - 回覆的核准記 `reply`：`original_sha256`、`final_sha256`、`edited`，不記內容
    - 發出的內容與核准在同一個 UPDATE 寫入 (還在等待、內容與讀到的相同才生效)：`final_sha256` 就是存入的內容
    - 終端機的 `uran approval approve` 發出原提案，拿不到 WebUI 未完成的編輯
    - draft note 記 `task_id`、`project_id`、`iid`，送出另記 `draft_ids`、刪除另記 `draft_id`；先寫入，寫不進去就不送出、不刪除
- `gitlab_web`：GitLab 頁的更新與追蹤，見 [GitLab 頁](gitlab.md#稽核)
- `decoy`：解除誘餌檔的鎖，記 `environment`、`action: ack`、`path`
    - 先寫入，寫不進去就不解除
- `claude_add_preview`：加入 Skill 等的預覽，記 `source`
- `claude_update_preview`：更新的預覽，記 `item`
- `claude_added`：確認，記 `item`、`source`、`replacing`、`files`、`runs_code`
- `claude_removed`：移除，記 `item`
- `claude_marketplace_add_request`、`claude_marketplace_remove_request`：登錄、移除 marketplace 的請求，記 `source`、`name`
- `claude_marketplace_add`：登錄的結果，記 `name`、`source`
- `claude_marketplace_remove`：移除的結果，記 `name`
- `claude_market_browse`：瀏覽 marketplace，記 `name`
    - 取得前先寫，寫不進去就拒絕
- `web_login`、`web_login_failed`：登入成功、失敗
- `web_logout`：`reason`：`user`，登出
    - `idle`：閒置超過 `web.idle_minutes`
    - `expired`：登入滿 `web.max_hours`
    - `others`：登出其他 session，`count` 為有效 session 的數量
    - 沒有其他有效 session 時，`others` 不記
    - `evicted`：超過 32 個被淘汰
    - `replaced`：同一個瀏覽器重新登入，換掉仍有效的 session
    - 帳號或密碼雜湊改變而失效的不記
- `web_view`：使用者操作的 GET 驗證通過、成功回應後，記 `path`、`query`
    - `query` 是正規化的參數，最多 512 bytes，core 遮蔽秘密後寫入
    - 同一個 API 與正規化的參數 1 分鐘內只記一次
    - 即時更新、帶 `X-Uran-Poll` 的背景請求與確認 session 不記
- `web_events_suppressed`：titania 沒送到 core 的 `logins`、`logouts`、`views` 數量
    - 原因：core 斷線或拒絕
    - 或同時送出的超過 16 個，登入登出與查看各自計算
    - 或查看超過每分鐘 60 筆
    - 登入不等 core 回覆，core 斷線時仍可登入
- `web_login_failed_suppressed`：`web.user` 登入失敗超過[每分鐘上限](api.md#控制通道-core--titania)
- `web_session_suppressed`、`web_view_suppressed`：core 端登入登出、查看超過每分鐘上限，記 `per_minute`
- `web_csp_violation`：CSP 違規，記 `directive`

主機稽核以 UTC 每天一個日檔，保存 90 天。

| 來源 | 判斷 |
|---|---|
| WebUI | `via: web` 或 `web_*` |
| daemon | `via` 為 `agent`、`mcp` (agent 以 MCP tool 做的) 或 `daemon`、actor 不是 `user` 的任務轉換、GitLab 類別的事件 |
| CLI | 其他 |

## 設定與資料

設定鍵見 [configuration.md](../configuration.md#web)。

- **密碼雜湊**：`~/.uran/secrets/web-password`
    - argon2id PHC
- **本機 CA**：`~/.uran/tls/web-ca.{crt,key}`
    - 效期 10 年
    - 名稱限制 `DNS:localhost`：只能簽 `localhost` 與 `*.localhost`
    - 重新產生後要再 `uran web trust`
- **網頁憑證**：`~/.uran/tls/web.{crt,key}`
    - 效期 397 天
    - SAN 是 `web.hostname` (`localhost` 或 `*.localhost` 時) 與 `uran-artifact.localhost`
    - 剩不到 30 天或 SAN 不同時，daemon 連上 titania 或 `uran web trust` 時重簽
    - daemon 在剩 30 天時重新連線 titania 並重簽，不需重啟 (每小時檢查一次)
- **自備憑證**：`~/.uran/tls/web-custom.{crt,key}`
    - `uran web cert` 複製，私鑰 0600，各 64 KiB 以內
    - 有時 `web.hostname` 用它；`uran-artifact.localhost` 仍用本機 CA 的，要另外執行一次 `uran web trust`
    - 效期與更新由使用者管理
    - 已過期的 `uran web cert` 拒絕；剩不到 30 天時警告，待辦也列出
    - 讀不出到期日時照常存入，但不提醒
- **session**：titania 記憶體
    - 不落地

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
- 清單只回最新 200 筆，合計約 768 KiB 內。等待中的核准全部列出，放不下時縮短摘要並標示，全文以 `uran approval list` 看。
- 清單中的內文截到 1000 個字元。
- Agent 的用量來自 hook 的回報，agent 可以偽造或不送，見[用量回報](../tasks.md#用量回報-hook)。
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
