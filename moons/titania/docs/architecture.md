# 架構

titania 內部的設計。系統層級的設計 (titania 被攻破時的影響、cookie 外洩、HSTS 與 `Clear-Site-Data` 的取捨) 見 [docs/web.md](../../../docs/web.md) 與 [docs/architecture.md](../../../docs/architecture.md#信任邊界)。

```
瀏覽器 ──HTTPS──▶ core daemon (127.0.0.1:1781、[::1]:1781，只轉送位元組)
                   │ exec -i uran-titania /titania pipe   (每條連線)
                   ▼
titania serve (uran-titania 容器，network_mode: none)
  ├─ 127.0.0.1:8443：TLS 1.3 + HTTP/1.1 (收到 init 後才監聽)
  │    請求檢查 → session / CSRF → 前端 API 或靜態檔 (/web)
  └─ /tmp/titania/control.sock (tmpfs，0700 目錄、0600 socket)
       ▲ exec -i uran-titania /titania control   (stdio)
uran core (主機)：op 白名單、再驗證、執行、稽核
```

| 子指令 | 執行者 | 用途 |
|---|---|---|
| `serve` | 容器主程序 | 控制 socket；init 後提供 HTTPS |
| `control` | core (`exec -i`) | stdin/stdout ⇄ 控制 socket；stdin 結束時結束 (exit 0) |
| `pipe` | core (每條瀏覽器連線) | stdin/stdout ⇄ `127.0.0.1:8443`；連不上時 exit 2 |
| `health` | compose healthcheck | 控制 socket 存在且可連線 |

| 環境變數 (測試與開發用) | 預設 |
|---|---|
| `TITANIA_SOCKET` | `/tmp/titania/control.sock` |
| `TITANIA_WEB` | `/web` |
| `TITANIA_LISTEN` | `127.0.0.1:8443` |

## 請求的處理順序

依序檢查，第一個不符合的決定回應；header 值與狀態碼見 [docs/web.md](../../../docs/web.md#請求檢查)。

| 順序 | 檢查 |
|---|---|
| 1 | request target 為 origin-form (拒絕 absolute-form 與 authority-form)；沒有 `Upgrade` |
| 2 | `Host` 正好一個 |
| 3 | `Sec-Fetch-Site` |
| 4 | 路徑白名單 (未知的 API 路徑 404)、method |
| 5 | POST 的 `Origin` |
| 6 | `X-Uran-Poll` |
| 7 | session cookie (登入與 CSP 報告以外的 API) |
| 8 | `X-Uran-CSRF`；token 錯誤的請求、背景輪詢不延長閒置時間 |
| 9 | POST 的 `Content-Type` |
| 10 | body 上限：登入與一般 POST 4 KiB、Secret 8 KiB、儲存設定 64 KiB、學習模式的勾選 160 KiB、新增任務、Agent 的 `CLAUDE.md` 與 Tool 權限、指定 MR 192 KiB、Agent 的設定 256 KiB、使用者層級的 Claude 設定 640 KiB、Environment 1 MiB、CSP 報告 8 KiB、GET 0 |
| 11 | 查詢字串 (key 白名單、不可重複、全部必填) 與 JSON (proto 的嚴格解析，再逐欄套用 proto 的型別) |

所有回應 (含錯誤) 都覆寫安全 header；每次回應產生新的 CSP nonce。

## 信任邊界

| 項目 | 設計 |
|---|---|
| 控制 socket | 只在容器內的 tmpfs；core 經容器引擎的 `exec` 連入。第一行必須是 init；init 之前的連線不佔用通道 (最多 4 條、10 秒)，healthcheck 不會擋住 core |
| 一條控制通道 | 已有通道時新的連線直接關閉；通道中斷時等待中的請求立即失敗，之後的 API 回 503，session 保留 |
| init 更新 | 新通道的 init 可更新帳密、憑證、port 與 session 的時間上限 (已存在的 session 立即套用新的上限) |
| 靜態檔 | 啟動時讀進記憶體 (不跟隨符號連結)，以完整路徑查表，沒有路徑解析；index.html 引用外部或不存在的檔案時拒絕啟動 |
| 連線逾時 | TLS 握手與 header 各 10 秒、body 30 秒 |
| 登入 | argon2id (spawn_blocking，一次一個)；帳號以常數時間比較，帳號錯誤時仍計算雜湊 |
| session 清單 | 只回是否為目前的 session 與時間，不含 id、token 與 cookie；登出其他 session 只刪除同一個表中目前以外的項目 |
| 查看的稽核 | 通過 session、CSRF 與參數驗證、成功回應的使用者操作 GET 才送 `web.view`；以 `路徑?正規化的參數` 合併 1 分鐘 (表最多 512 筆) |
| WebUI 事件的送出 | 不等回覆；登入登出與查看各自最多 16 個同時送出，查看每分鐘最多 60 筆；送不出去 (上限、core 斷線或拒絕) 的計數，之後第一個送達的事件後以 `web.suppressed` 補記 |
| 順便清掉的 session | 新登入、重新登入、登出其他 session 時清掉的 session 記下原因 (idle、expired、evicted、replaced)，送 `session.logout` |
