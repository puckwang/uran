# feature/project-thread-vdb6wo

## 已確定的決定
- [x] TLS 在新的衛星容器 `umbriel` 解開，沒有網路 (Puck 2026-12-26，提案第 1 題 A)
- [x] 網址為 `https://<名稱>.localhost:1782`，名稱在轉送時填，先填 Environment 的名稱 (第 2 題)
- [x] HTTPS 預設不用，以 checkbox「用 HTTPS 開啟」選擇，勾了才填名稱 (Puck 2026-12-26)
- [x] 第一版不開放區域網路的裝置 (第 3 題)
- [x] 流量經 core daemon；先量 HMR 與下載速度，太慢再改作法：量測後不用改

## 實作規格
- core 監聽 `web.dev_port`，每條瀏覽器連線一個 `umbriel pipe`；到 dev server 的連線由 umbriel 以名稱請求，core 查自己的清單後以 `umbriel attach` 與 agent 容器的 `exec` 接起來
- 憑證由 WebUI 的本機 CA 簽發，只涵蓋目前的名稱，私鑰只在記憶體；名稱改變或 300 天後重發
- umbriel 在第一個 HTTPS 轉送時建置與啟動，最後一個停止後移除；uran 更新後重建
- `uran forward --https` 把請求寫成檔案交給 daemon，結束時移除

量測 (Linux、Docker、本機 dev server)：

| | http 轉送 | HTTPS 轉送 |
|---|---|---|
| HMR 來回 | 0.42 ms | 1.03 ms |
| 同一條連線的 GET | 0.47 ms | 1.27 ms |
| 200 MiB 下載 | 約 430 MB/s | 約 200 MB/s |

## 自行決定
- [x] 名稱只收一層的小寫標籤，不收 punycode：畫面上的名稱與憑證一致，不會看起來像別的名稱
- [x] port 衝突只在有 HTTPS 轉送時檢查：已經把 1782 用在別處的設定升級後仍可載入
- [x] 勾選 HTTPS 時，對話框不顯示主機 port
- [x] 核准畫面的網址寫出 `http://` 或 `https://`，看得出有沒有用 HTTPS
- [x] 容器 port 在 1024 以下時，HTTPS 也不能永久轉送，和原本的規則相同
- [x] `web.dev_port` 在 WebUI 唯讀，同 `web.port`
- [x] 只用 HTTP/1.1：dev server 多半只有它，WebSocket 也較單純
- [x] 主機沒有 IPv6 時只監聽 127.0.0.1；有 IPv6 而 `[::1]` 被占用時算失敗，避免別的程式接到 `*.localhost` 的連線
- [x] 轉送的連線加上 TCP_NODELAY (原本的 http 轉送也一起受惠)
