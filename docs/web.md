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
| session 超過 32 個 | 最舊的失效 |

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

顯示 agent 或 GitLab 產生的文字：core 遮蔽秘密 (8 bytes 以上的)；前端只以純文字顯示，看不見的字元換成 `�`。

### 設定

每個鍵的級別由 core 的級別表決定；表外的鍵一律拒絕。恢復預設值 (`null`) 走同一張表。設定改變後下次 `uran start` 套用 (同 `uran config set`)。

| 級別 | 鍵 | 行為 |
|---|---|---|
| 直接改 | `engine`、`agent.memory`、`agent.cpus`、`agent.git_user_name`、`agent.git_user_email`、`agent.image_max_age_days`、`agent.npm_min_age_days`、`agent.telemetry`、`gitlab.*` (`gitlab.url` 除外)、`auto.*`、`db.enabled` | 儲存即寫入；放寬的變更 (條件同 CLI 的 `--yes`) 不另外確認，稽核記 `loosening: true` |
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
| 總覽 | 服務狀態、待核准、任務數 (佇列中、處理中、今日完成、今日失敗)、Agent、最近的主機稽核；每 10 秒更新，右上角顯示更新時間與手動重新整理 |
| Agent | 卡片：狀態、目前任務 |
| 任務 | 清單 (標題、狀態篩選)、新增、取消 |
| 核准 | 待核准與歷史；核准、拒絕 |
| 稽核 | 主機稽核與任務事件；關鍵字、天數篩選 (伺服器分頁) |
| 設定 | 左側選單：一般、Agent、GitLab、Auto、資料庫、WebUI、網路白名單、套件白名單、Secret、版本。白名單為表格 (名稱篩選；套件可依生態系篩選；含子網域或 `*` 時先確認範圍)；版本為唯讀 (uran；執行中 agent 容器內的 Claude Code、Playwright、Chromium；agent image 建置時間，超過 `agent.image_max_age_days` 時以警示色顯示天數；取不到的顯示 —)；其他為表單 |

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
| 設定表單 | 分組卡片，每列「名稱 \| 控制項」；底部固定列「儲存」「復原」，有修改才可按，儲存成功後重新讀取。唯讀的鍵控制項停用；有提案的鍵旁顯示「待確認」與「取消」。清單清空送 `[]`；`gitlab.mr.trusted_users`、`gitlab.issue.trusted_users` 清空送 `null` (恢復未設定，沿用 `gitlab.trusted_users`)，空白時提示「同 GitLab 信任的使用者」(值為空清單時提示「沒有人」)。WebUI 分頁全部唯讀 (密碼只顯示設定時間)，沒有底部列 |
| Secret 欄位 | 已設定：placeholder `••••••••  <設定日期>`；未設定：「輸入新值」。不回填、不顯示輸入的值 |
| 下拉 | 自製元件：與輸入框同寬同邊框；展開為浮動卡片，目前選項有底色與勾號；上下鍵移動、Enter 選取、Esc 關閉 (ARIA listbox) |
| 高度 | 輸入框、下拉、按鈕、開關都是 32px；同一列的元件垂直置中 |

每頁筆數、主題、導覽收合存在瀏覽器的 `localStorage` (只是偏好；讀寫失敗時用預設值)。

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
| `POST /api/csp-report` | CSP 違規 → `daemon.log` (每分鐘 ≤ 10 筆) |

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
| 每分鐘超過：讀取 1200、寫入 60、Secret 寫入 5、其他帳號登入失敗 30、`web.user` 登入失敗 20、CSP 回報 30 | 回錯誤，不執行；`web.user` 的另寫一筆 `web_login_failed_suppressed` |

## 權限

| 操作 | op |
|---|---|
| 查看狀態、Agent、任務、核准、稽核、設定、白名單、秘密是否已設定、版本 | `status`、`agents.list`、`tasks.list`、`approvals.list`、`audit.query`、`config.get`、`network.list`、`packages.list`、`secrets.status`、`version` |
| 新增、取消任務 | `tasks.add`、`tasks.cancel` |
| 核准、拒絕 | `approvals.decide` |
| 加入、移除網路與套件白名單 (含子網域、`*`) | `network.allow`、`network.remove`、`packages.allow`、`packages.remove` |
| 修改直接改的設定；提出、取消待確認的提案 | `config.set`、`config.cancel` |
| 寫入 4 個 Secret | `secrets.set` |
| (titania 自動送出) 登入失敗、CSP 回報 | `login.failed`、`csp.report` |

沒有套用提案的 op。其他操作 (啟動停止、套用提案、刪除秘密、WebUI 與 db 的密碼、唯讀的鍵、Claude 設定、auto mode…) 只在 CLI。設定、白名單與 Secret 的變更記為 `settings_changed`，任務與核准記為 `web`。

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
- 只查主機稽核與任務事件；其他稽核用 `uran audit`。
- 清單只回最新 200 筆 (合計約 768 KiB 內)；清單中的內文截到 1000 個字元。
- Agent 頁只列開著 `uran agent` session，或最近 7 天有任務或核准紀錄的 agent；狀態依序判斷：有待核准 `waiting`、有處理中的任務 `working`、開著 session `session`、否則 `idle`。
- 稽核查詢每個日檔只讀最後 16 MiB、合計 64 MiB。
- 每條連線一次 `exec`，啟動頻率無上限。
- 只檢查環境變數：`docker context`、`podman system connection` 的未加密 `tcp://` 偵測不到；`DOCKER_TLS_VERIFY` 為非空且非 `0` 時視為加密。
- 本機其他程式可以：持續送錯誤登入讓帳號一直退避 (`uran stop` 後 `uran start` 重置)；以其他 port 的頁面塞滿 `localhost` 的 cookie，讓請求超過 64 KiB 被拒 (清除 cookie 即恢復)；在 daemon 沒執行時先占用 port (若也信任 mkcert 等其他 CA，瀏覽器不會警告)。

## 實作位置

- `moons/titania`：伺服器 (`src/`)、前端 (`web/`)、共用驗證 (`proto/`)
- `core` 的 `commands::web` 模組
