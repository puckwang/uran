# 架構

umbriel 只做三件事：解開 TLS、比對 Host、轉送 HTTP；同一個 image 另有[資料庫的轉接](#資料庫的轉接)與[其他主機的對外網路](#其他主機的對外網路)。它沒有網路，每條連線都由 core 以 `exec -i` 接進來。系統層級的說明見 [docs/architecture.md](../../../docs/architecture.md#https-轉送)。

```mermaid
sequenceDiagram
  participant B as 瀏覽器
  participant C as core daemon
  participant U as umbriel
  participant A as agent 容器
  B->>C: 連到 127.0.0.1:1782
  C->>U: exec umbriel pipe (TLS 原樣轉送)
  U->>U: 解開 TLS、比對 Host
  U->>C: 控制通道：open {id, name}
  C->>C: 由自己的清單查出 Environment 與 port
  C->>U: exec umbriel attach id
  C->>A: exec，連到 127.0.0.1:port
  U->>A: HTTP 請求，經 core 的兩個 pipe
  A-->>B: 回應，原路送回
```

容器內有三個 unix socket，都在 tmpfs 的 `/tmp/umbriel` (目錄 0700)：

| socket | 接上的指令 | 用途 |
|---|---|---|
| `control.sock` | `umbriel control` | 控制通道，只有一條 |
| `tls.sock` | `umbriel pipe` | 每條瀏覽器連線一個 |
| `upstream.sock` | `umbriel attach <id>` | 每條到 dev server 的連線一個 |

到 dev server 的連線會重複使用：閒置 4 秒內再用，每個名稱最多留 6 條。開一條新的要兩次 `exec`，約 0.1 秒。

## 資料庫的轉接

`umbriel relay` 是另一個容器 `db-relay`，只在這台的 PostgreSQL 是[備庫](../../../docs/hosts.md#資料庫)時執行。它和 db 共用 network namespace，不處理 TLS 與 HTTP。

| 監聽 | 誰連 | 接到 |
|---|---|---|
| 容器在 `agents` 的位址，port 5432 | agent | `off`：關閉<br>`upstream`：主庫<br>`local`：這台的備庫 |
| `127.0.0.1:5434` | 這台的 PostgreSQL，用來複製 | 主庫 |

- 到主庫的連線由 core 以 `umbriel attach <id>` 接進來
- 剛啟動或控制通道中斷時為 `off`
- 改變模式時切斷 agent 既有的連線：備庫的連線不會在接上主庫後留著

## 其他主機的對外網路

[對外網路經 manager](../../../docs/architecture.md#對外網路經-manager) 時的兩端，各是一個容器。都只轉送 bytes，不解析 HTTP。

| 指令 | 在哪台 | 網路 | 做什麼 |
|---|---|---|---|
| `umbriel uplink` | worker | 只有這台的 egress 與 portia，沒有對外路由 | 在 port 3128 收連線，經控制通道交給 core |
| `umbriel outlet` | manager | 只有 `egress-hosts` | core 開的每一條接到 `egress-hosts:5140`，先寫一行標明是哪一台 |

- 所有連線在一條控制通道內[分流](protocol.md#對外網路的分流)，不必每條一個 `exec`
- 控制通道沒接上時，`uplink` 立刻關閉收到的連線
- `outlet` 的編號由 core 給，worker 送來的內容接在那一行之後，改不了它

## 信任邊界

- **umbriel 被攻破**：可以讀取、竄改經過的流量，連到清單上的 dev server，並冒充目前的名稱
    - 不能連外，不能指定位址或 port：core 只收名稱，再查自己的清單
    - 拿不到 WebUI 的 session、密碼雜湊、憑證
- **憑證私鑰**：只在記憶體，憑證只涵蓋目前的名稱
- **控制通道**：已有連線時，新的連線直接關閉；格式錯誤就中斷
- **沒有人在等的 `attach`**：直接關閉
- **`outlet` 被攻破**：可以冒充任一台 worker 的編號，範圍是所有 worker 規則的聯集；連不到這台的其他容器

## 上限

| 項目 | 上限 |
|---|---|
| 名稱 | 100 |
| 瀏覽器連線 | 128 (core 先限制為 96) |
| 請求的 header | 64 KiB，另加最多一次讀取 |
| TLS 握手 | 10 秒 |
| 讀完 header、連線閒置 | 60 秒 |
| 等 core 接上 dev server | 20 秒 |
| 容器 | 記憶體 256 MB、1024 個程序 |
