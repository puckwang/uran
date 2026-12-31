# 設定

## 掛載點

- `/etc/squid/allowlist.txt` (必要：否)：網域白名單，唯讀掛載
    - 未掛載時使用內建的空白名單，全部拒絕
- `/etc/squid/access.conf` (必要：否)：放行規則，以 `include` 載入
    - 載入位置在 port 檢查之後、`http_access deny all` 之前
    - 未掛載時為 image 內建的 `http_access allow allowlist`
- `/etc/squid/env/` (必要：否)：`access.conf` 引用的白名單檔，格式同 allowlist
    - uran 為每個 Environment 寫一個 `<名稱>.txt`，全域白名單為 `_global.txt`
    - uran 不掛載 `/etc/squid/allowlist.txt`，白名單都在這個目錄
    - `ports.conf`：`host:port` 與 IP 的放行規則，在 port 檢查之前以 `include` 載入；image 內建空檔
- `/etc/squid/extra.conf` (必要：否)：附加的設定，最先載入；image 內建空檔。uran 用在[對外網路經 manager](../../../docs/architecture.md#對外網路經-manager)
    - worker 的每個 egress (`runtime/config/uplink-peer.conf`)：全部交給上一層 proxy，不直接連線
    - manager 的 `egress-hosts` (`runtime/config/egress-hosts.conf`)：另聽 5140，來源以 PROXY protocol 的第一行為準

`config/squid.conf` 已建入 image，不開放覆寫。

`access.conf` 只能用 `src` 與 `dstdomain -n` 的 ACL，這兩種不觸發 DNS。`ports.conf` 另用 `port`、`proto`，以及放在最後的 `dst`。uran 產生的規則見 [uran 設定](../../../docs/configuration.md#environments名稱)，內容如下：

```
acl uran_env_0 src 10.231.0.10/32
acl uran_env_0_domains dstdomain -n "/etc/squid/env/default.txt"
http_access allow uran_env_0 uran_env_0_domains
acl uran_dynamic src 10.231.0.128/25
acl uran_dynamic_domains dstdomain -n "/etc/squid/env/_global.txt"
http_access allow uran_dynamic uran_dynamic_domains
```

## 稽核接收端

部署端要提供 access log 的 TCP 接收端，格式見[稽核紀錄](audit-log.md)。

- **主機名稱**：`audit.invalid`，是 network alias
    - 只接 egress 與稽核端所在的 network
    - RFC 2606 保留網域不會被 DNS 轉送到外部
    - 稽核端不在時，紀錄不會送往外部主機
- **協定與 port**：TCP 5140，換行分隔
    - 不用 UDP：Squid 會暫存約 1.4 KB 才送出
    - 用 UDP 時最後幾筆會延遲，或在停止時遺失
- **啟動時解析不到**：squid FATAL 結束，egress 不啟動
    - fail closed
- **解析得到但未在監聽**：squid 重連並暫存，照常放行
    - 部署端要讓 egress 等稽核端就緒再啟動
    - 例如 compose 的 `depends_on: condition: service_healthy`
- **執行中中斷**：每 0.5 秒重連，期間的紀錄暫存後補送
    - 暫存滿時 `on-error=die` 終止 worker
    - 中斷當下正在寫入的那一筆遺失
    - stdout 仍有完整紀錄
- **開發與測試**：`compose.yml` 的 `audit` service，使用 busybox `nc`

## allowlist 格式

| 寫法 | 比對 |
|---|---|
| `github.com` | 只有 `github.com` |
| `.githubusercontent.com` | `githubusercontent.com` 及所有子網域 |
| `#` 開頭 | 註解 |

比對不分大小寫。範例見 [`config/allowlist.example.txt`](../config/allowlist.example.txt)。

| 規則 | 原因 |
|---|---|
| 只列需要的網域，避免 `.` 開頭的寬鬆項目 | 白名單網域本身就是外洩管道 |
| 不可加入 `nip.io`、`sslip.io` 等萬用 DNS 網域 | 白名單網域解析到內網也會放行，可被用來觸及 LAN |
| 不可加入可由他人自訂 DNS 的網域 | 同上 |

套用變更的指令如下。Squid 以 `pid_filename none` 執行，不能用 `squid -k reconfigure`，要對 PID 1 送 SIGHUP。uran 也這樣重新載入，再以 log 的 `Reconfiguring Squid Cache` 與 `Accepting HTTP Socket connections` 確認完成，確認不到時重建 egress。

單檔的 bind mount 在檔案以 rename 取代後仍指向舊檔，要重新載入的白名單放在目錄掛載 (`/etc/squid/env/`)。

```sh
podman compose exec egress kill -HUP 1
```

## 客戶端設定

agent 容器只接 internal network，並設定：

```sh
HTTPS_PROXY=http://egress:3128
HTTP_PROXY=http://egress:3128
```
