# 協定

## 控制通道 (core ⇄ umbriel)

一行一個 JSON，每行最多 256 KiB。不認得的欄位、第一行不是 `init` 或格式錯誤時中斷。

| 方向 | 內容 | 說明 |
|---|---|---|
| core → umbriel | `{"init": {cert_pem, key_pem, port, routes}}` | 第一行必須是它，10 秒內送出；之後再送就整份換掉 |
| | | `routes`：`{"<名稱>": {environment, port}}`，只用來比對名稱與顯示錯誤頁 |
| | | 憑證要涵蓋每個名稱並與私鑰配對 |
| umbriel → core | `{"open": {id, name}}` | 要一條到 `name` 的連線；core 以 `umbriel attach <id>` 接進來 |
| core → umbriel | `{"failed": {id, reason}}` | 接不上：`refused` (沒有程式在聽)、`stopped` (容器沒在執行)、`other` |

通道斷掉時保留設定，但開不了新的連線，直到 core 重新接上。

## 資料庫轉接的控制通道 (core ⇄ umbriel relay)

同樣一行一個 JSON，不認得的欄位或格式錯誤時中斷。

| 方向 | 內容 | 說明 |
|---|---|---|
| core → umbriel | `{"mode": "off"}` | agent 的連線接到哪裡：`off`、`upstream`、`local` |
| umbriel → core | `{"open": {id}}` | 要一條到主庫的連線；core 以 `umbriel attach <id>` 接進來 |
| core → umbriel | `{"failed": id}` | 接不上 |

## 對外網路的分流

`uplink`、`outlet` 的控制通道 (`umbriel control`) 是一串 frame，格式與 [core 之間的轉送](../../../docs/hosts.md#轉送)相同：種類 1 byte、連線編號 4、長度 4 (big endian)、內容。

| 種類 | 內容 | 說明 |
|---|---|---|
| 2 | bytes，最多 16 KiB | 資料 |
| 3 | 無 | 這一方不再送 |
| 4 | 無 | 結束這條連線 |
| 5 | 4 bytes | 對方可以再送多少。每條一開始是 1 MiB |
| 6 | 無 | 確認還連著。接上後 10 秒內要先收到一個 frame |
| 7 | 目的地，最多 64 bytes | 開一條連線。core 用單數編號，umbriel 用雙數 |

- `uplink` 只開 `egress`；core 要在它上面開連線時拒絕
- core 在 `outlet` 只開 `guest:<編號>`，0 到 199，不收前導的 0 與正負號。`outlet` 先寫 `PROXY TCP4 10.231.2.<編號 + 10> 10.231.2.1 1 5140`，再接上內容
- 已有一條控制通道時，新的直接關閉。格式錯誤、超出額度時整條中斷，所有連線一起關閉

## 請求

| 條件 | 不符時 |
|---|---|
| 只有一個 Host，HTTP/1.1，路徑不是絕對網址，不是 `CONNECT` | 400 |
| Host 與 `<名稱>.localhost:<port>` 位元組完全相同 | 421 |

轉送前改寫的 header：

- 加上 `X-Forwarded-Proto: https`、`X-Forwarded-Host`。瀏覽器帶來的 `Forwarded`、`X-Forwarded-*` 不採用。
- 移除只給一段連線的 header，例如 `Connection` 與它列出的、`Proxy-Authorization`。
- Host 不改。
- `Upgrade` 只收 `websocket`；dev server 沒被要求升級卻回 101 時回錯誤頁。

沿用的連線剛好被 dev server 關閉時，換一條新的再送一次。只限還沒送出的請求，或沒有內容的 `GET`、`HEAD`。

## 錯誤頁

回應內容由 dev server 決定；umbriel 只在下列情況自己回應，頁面是固定的文字，沒有外部資源。

| 情況 | 狀態碼 | 顯示 |
|---|---|---|
| Host 不是目前的名稱 | 421 | 這個網址沒有轉送 (不寫出收到的 Host) |
| `refused` | 502 | 容器的 port 5173 沒有程式在聽 |
| `stopped` | 502 | 環境的容器沒在執行 |
| `other`、dev server 沒回應就關閉 | 502 | 容器的 port 沒有回應 |
| 控制通道沒接上、20 秒內沒接上 dev server | 504 | uran 暫時連不到容器 |
