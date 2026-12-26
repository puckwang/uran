# 架構

titania 內部的設計。系統層級的設計見 [docs/web/README.md](../../../docs/web/README.md) 與 [docs/security.md](../../../docs/security.md#信任邊界)，包括 titania 被攻破時的影響、cookie 外洩、HSTS 與 `Clear-Site-Data` 的取捨。

```
瀏覽器 ──HTTPS──▶ core daemon：127.0.0.1:1781、[::1]:1781，只轉送位元組
                   │ 每條連線：exec -i uran-titania /titania pipe
                   ▼
titania serve：uran-titania 容器，network_mode: none
  ├─ 127.0.0.1:8443：TLS 1.3 + HTTP/1.1，收到 init 後才監聽
  │    請求檢查 → session / CSRF → 前端 API 或靜態檔 /web
  └─ /tmp/titania/control.sock：tmpfs，0700 目錄、0600 socket
       ▲ stdio：exec -i uran-titania /titania control
主機上的 uran core：op 白名單、再驗證、執行、稽核
```

| 子指令 | 執行者 | 用途 |
|---|---|---|
| `serve` | 容器主程序 | 控制 socket |
| | | init 後提供 HTTPS |
| `control` | core 經 `exec -i` 執行 | stdin/stdout ⇄ 控制 socket |
| | | stdin 結束時結束，exit 0 |
| `pipe` | core，每條瀏覽器連線一個 | stdin/stdout ⇄ `127.0.0.1:8443` |
| `health` | compose healthcheck | 控制 socket 存在且可連線 |

每個子指令失敗時都 exit 2。例如 `serve` 還沒執行時的 `control`、`pipe`、`health`，或還沒收到 init 時的 `pipe`。

以下環境變數供測試與開發用。

| 環境變數 | 預設 |
|---|---|
| `TITANIA_SOCKET` | `/tmp/titania/control.sock` |
| `TITANIA_WEB` | `/web` |
| `TITANIA_LISTEN` | `127.0.0.1:8443` |

## 請求的處理順序

依序檢查，第一個不符合的決定回應。header 值與狀態碼見 [docs/web/README.md](../../../docs/web/README.md#請求檢查)。

| 順序 | 檢查 |
|---|---|
| 1 | request target 為 origin-form，拒絕 absolute-form 與 authority-form |
| 2 | `Host` 正好一個，等於 init 的 `<hostname>:<port>` |
| | `Host` 等於 `uran-artifact.localhost:<port>` 時到此為止：只回 [Artifact 網域](../../../docs/web/artifacts.md#前端-api)的固定檔案，沒有 session 與 API |
| | 沒有 `Upgrade`、`HTTP2-Settings` |
| 3 | `Sec-Fetch-Site` |
| 4 | 路徑白名單，未知的 API 路徑 404 |
| | method |
| 5 | POST 的 `Origin` |
| 6 | `X-Uran-Poll` |
| 7 | 登入與 CSP 報告以外的 API 要有 session cookie |
| 8 | `X-Uran-CSRF` |
| | token 錯誤的請求、背景輪詢不延長閒置時間 |
| 9 | POST 的 `Content-Type` |
| 10 | body 上限，見下表 |
| 11 | 查詢字串：key 白名單、不可重複、全部必填 |
| | JSON：先以 proto 嚴格解析，再逐欄套用 proto 的型別 |

| 請求 | body 上限 |
|---|---|
| 登入與一般 POST | 4 KiB |
| Secret | 8 KiB |
| 儲存設定 | 64 KiB |
| 學習模式的勾選 | 160 KiB |
| 新增任務、Agent 的 `CLAUDE.md` 與 Tool 權限、指定 MR | 192 KiB |
| Agent 的設定 | 256 KiB |
| 使用者層級、Environment 的 Claude 設定 | 640 KiB |
| Environment | 1 MiB |
| CSP 報告 | 8 KiB |
| GET | 0 |

所有回應都覆寫安全 header，錯誤回應也一樣。每次回應產生新的 CSP nonce。

啟動時由前端檔案算出 build id，寫進 `index.html` 並在每個回應帶 `X-Uran-Build`，見 [docs/web/README.md](../../../docs/web/README.md#前端是舊版時)。

## 信任邊界

- **控制 socket**：只在容器內的 tmpfs
    - core 經容器引擎的 `exec` 連入
    - 第一行必須是 init
    - init 之前的連線不佔用通道，最多 4 條
    - 每條連線要在 10 秒內送出 init，否則關閉
    - 所以 healthcheck 不會擋住 core
- **一條控制通道**：已有通道時，新的連線直接關閉
    - 通道中斷時，等待中的請求立即失敗
- **送往 core 的請求**：同時最多 8 個 (core 的上限)，其他排隊
    - 慢的 op (`Op::slow` 與 `claude.add` 等取得) 另外要拿 4 個名額之一：再多也只佔 4 個，總覽、任務、核准的讀取不必等它們
    - 名額跟著等待中的請求，收到回覆或通道中斷時才釋放；HTTP 端逾時不釋放，所以 core 端不會超過上限
    - 通道中斷後的 API 回 503，session 保留
- **init 更新**：新通道的 init 可更新帳密、憑證、port、網域與 session 的時間上限
    - 已存在的 session 立即套用新的上限
- **靜態檔**：啟動時讀進記憶體
    - 只有 `index.html`、`assets/` 第一層與根目錄的固定檔案 (`uran-logo.svg`、PWA 的 `manifest.webmanifest`、`icon-192.png`、`icon-512.png`)
    - 有符號連結時拒絕啟動
    - 以完整路徑查表，沒有路徑解析
    - index.html 引用外部或不存在的檔案時拒絕啟動
- **連線逾時**：TLS 握手與 header 各 10 秒
    - body 30 秒，超過回 408
- **登入**：argon2id，一次算一個
    - 帳號以常數時間比較
    - 帳號錯誤時仍計算雜湊
- **session 清單**：只回是否為目前的 session 與時間，不含 id、token 與 cookie
    - 登出其他 session 只刪除同一個表中目前以外的項目
- **查看的稽核**：通過 session、CSRF 與參數驗證、成功回應的使用者操作 GET 才送 `web.view`
    - 以 `路徑?正規化的參數` 合併 1 分鐘，表最多 512 筆
- **WebUI 事件的送出**：不等回覆
    - 登入登出與查看各自最多 16 個同時送出
    - 查看每分鐘最多 60 筆
    - 因上限、core 斷線或拒絕而送不出去的會計數
    - 之後第一個事件送達後，以 `web.suppressed` 補記
- **順便清掉的 session**：新登入、重新登入、登出其他 session 時清掉的 session 記下原因，送 `session.logout`
    - 原因為 idle、expired、evicted、replaced
- **即時更新 (`/api/stream`)**：一般 API 的全部檢查都通過才開始 (POST：Origin、CSRF、JSON Content-Type、4 KiB)
    - topic 先以路由白名單、可訂閱清單與該 API 的查詢參數檢查，再正規化
    - topic 的資料由共用的抓取以 `web.user` 呼叫同一套 API 處理，與 `GET` 的結果相同
    - 可訂閱的 API 都不依 session 而不同 (不含 `/api/sessions`)
    - 每秒以不延長閒置的方式重新驗證 session 與 token，失效就結束
    - 串流 16 條、topic 64 個，超過回 503
    - 每條串流送往瀏覽器的佇列最多 4 個事件；瀏覽器不讀時只有該串流落後，不影響共用的抓取
    - 各串流的事件共用同一份資料的位元組，不逐條複製
    - 共用的抓取同時最多 4 個，core 的名額至少留一半給使用者的請求
