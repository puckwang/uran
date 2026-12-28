# 架構

Portia 代理 npm、NuGet、PyPI 的唯讀請求，以白名單過濾，每個請求都留下稽核紀錄。

## 範圍

- **v0.1**
    - 做
        - npm、NuGet V3、PyPI Simple API 唯讀轉發
        - 套件名稱白名單，`record`／`enforce` 兩種模式
        - JSON Lines 稽核紀錄
        - 改寫回應內網址，讓套件檔都經過 proxy
    - 不做
        - publish、NuGet V2
        - 版本過濾、cooldown、聲望判斷
        - 使用者認證
        - 套件與 metadata 的 cache、回應壓縮

## 請求流程

| # | 步驟 | 模組 | 備註 |
|---|---|---|---|
| 1 | 依路徑前綴選 adapter | `proxy` | `/npm/`、`/nuget/`、`/pypi/` |
| 2 | 檢查 method | `proxy` | 只允許 GET、HEAD |
| 3 | 路徑轉成上游網址 | `adapters` | `~/{host}/` 開頭的走 host 轉發 |
| 4 | 辨識套件、版本、請求類型 | `adapters` | |
| 5 | 正規化名稱後比對白名單 | `adapters`、`policy` | |
| 6 | 拒絕回 403，允許則請求上游 | `proxy` | |
| 7 | metadata 整份改寫網址後回傳 | `proxy` | json、html、xml |
| 8 | 套件檔串流轉送，同時計算 sha256 | `proxy` | |
| 9 | 寫入稽核紀錄 | `audit` | 串流結束或中斷時寫入 |

設定 `upstreams` 的生態系，步驟 3、6 改為：

| # | 步驟 | 模組 | 備註 |
|---|---|---|---|
| 3 | 路徑轉成資源根之下的相對路徑 | `proxy` | npm：`/npm/{路徑}` |
| | | | NuGet：`/nuget/v3/flat/…`、`/nuget/v3/registration/…` |
| | | | NuGet 的 service index 由 Portia 產生 |
| 6a | 依序以套件的 metadata 查出擁有者 | `upstream` | 404 才問下一個；`public_redirect = "next"` 的上游 redirect 到公有 registry 時同 404 |
| | | | 其他失敗回 502 |
| 6b | 向擁有者請求，附上它的憑證 | `upstream` | 網址為「該上游的資源根 + 相對路徑」 |
| | | | 不在該上游範圍內不送出 |
| | | | 不轉送 query |
| 6c | 索引：只允許 npm 的 `-/ping` | `proxy` | 只問第一個上游，不附憑證 |
| | | | 其餘索引回 403 |

## 模組

`src/` 下：

| 模組 | 職責 |
|---|---|
| `main` | 讀設定、啟動 server、停止 (有期限)、`health` 與 `latest` 子指令 |
| `latest` | 查 `registry.npmjs.org` 上 Claude Code 可安裝的最新版本 |
| `config` | TOML 設定 |
| `proxy` | 共通轉發流程 |
| `policy` | 白名單與 `*` 比對 |
| `audit` | 稽核紀錄寫入 stdout 與每日檔案 |
| `adapters` | `Adapter` trait、`Hosts`、各生態系的協定細節 |
| `upstream` | 多個上游：範圍、憑證、CA、NuGet service index 的資源 |
| `tls` | HTTPS：憑證載入與 TLS 握手 |

## Adapter

新增生態系只要實作 `Adapter`，再到 `proxy` 註冊。

| 方法 | 用途 |
|---|---|
| `ecosystem` | 名稱，也是路由前綴 |
| `upstream_url` | proxy 路徑轉成上游網址 |
| `classify` | 從上游網址辨識套件、版本、類型 |
| `normalize` | 白名單比對前的名稱正規化 |
| `is_index` | 無法辨識套件的請求是否為索引 |
| `rewrites` | 回應內要改寫的上游網址前綴 |
| `default_hosts` | 預設允許的額外上游主機 |

| 項目 | npm | NuGet | PyPI |
|---|---|---|---|
| metadata | packument | flat container、`.nuspec`、registration | simple page |
| 套件檔 | `.tgz` | `.nupkg` | `.whl`、sdist |
| 套件檔主機 | 同 upstream | service index 所在主機 | `files.pythonhosted.org` |

客戶端網址見[客戶端設定](configuration.md#客戶端設定)，名稱比對規則見[白名單](configuration.md#白名單)。

## 網址改寫

上游回應中的網址改寫成指向 proxy，否則客戶端會直接向上游下載，繞過白名單與稽核。下表的 `{public}` 是 `server.public_url`。

| 上游 | 改寫後 |
|---|---|
| `https://registry.npmjs.org/react/-/react-19.0.0.tgz` | `{public}/npm/react/-/react-19.0.0.tgz` |
| `https://api.nuget.org/v3-flatcontainer/` | `{public}/nuget/~/api.nuget.org/v3-flatcontainer/` |
| `https://files.pythonhosted.org/packages/…` | `{public}/pypi/~/files.pythonhosted.org/packages/…` |
| `upstreams`：npm 上游的 `url` | `{public}/npm/` |
| `upstreams`：NuGet 上游的 `PackageBaseAddress`、`RegistrationsBaseUrl` | `{public}/nuget/v3/flat/`、`{public}/nuget/v3/registration/` |

`upstreams` 的回應只改寫回應它的那個上游的資源根。以 registry 自己的主機名稱連到 Portia 的請求 ([`registry_hosts`](configuration.md#server)) 不改寫。

## 安全設計

| 風險 | 做法 |
|---|---|
| 被當成開放 proxy | `~/{host}/` 只轉發到 `hosts` 列出的位置 |
| | `hosts` 可限定路徑前綴 |
| | 不跟隨 redirect |
| 同主機其他 repository | NuGet 私有來源預設只允許 service index 所在目錄 |
| 以 query 換取其他物件 | 套件檔請求不轉送 query |
| 繞過白名單 | 見[白名單](configuration.md#白名單)的「無法辨識的請求」 |
| 名稱解析差異 | 名稱依各生態系規則嚴格驗證 |
| | 只接受協定定義的路徑結構 |
| | 解碼後含 `..`、`%`、`\` 的路徑視為無法辨識 |
| redirect 繞過 | 上游 redirect 到 proxy 以外的位置時回 502 |
| 連到本機或 metadata | 連線上游時 DNS 解析的結果剔除 loopback、未指定位址、link-local (含 `169.254.169.254`、`fe80::/10`)、廣播、multicast、`100.100.100.200`、`fd00:ec2::254`；IPv4-mapped、IPv4-compatible、NAT64 (`64:ff9b::`)、6to4 (`2002::/16`) 的 IPv6 依內嵌的 IPv4 判斷 |
| | 全部被剔除時連線失敗；每次連線時檢查 (DNS 之後改變也擋)；網址是 IP 字面時由 uran 寫出設定時檢查 |
| 名稱混淆 | 依各生態系規則正規化，見[白名單](configuration.md#白名單) |
| 偽造 Host header | `enforce` 模式要設定 `public_url` |
| | `registry_hosts` 只用 `Host` 從設定的 npm 上游中選一個，不能指定其他目的地，白名單照舊 |
| 把私有套件名稱導向公有 registry | `Host` 為 `registry.npmjs.org` 時仍依設定的上游順序查詢 |
| 偽造稽核 IP | 要開啟 `trust_forwarded`，且只取 `X-Forwarded-For` 最後一個值 |
| 資源耗盡 | metadata 上限 64 MB |
| | 同時最多 48 份 metadata，由送出上游請求到送完給客戶端；每個來源 IP 32 份、每個上游 40 份、同一來源對同一上游 24 份，等不到 (300 秒) 時回 503 |
| | 上游讀取逾時 60 秒；一份 metadata 最多讀 300 秒 |
| | 連線：每個來源 IP 2048 條、全部 8192 條，超過時直接關閉；容器的 fd 上限 20480 (`runtime/compose.yml`)，大於連線與上游連線的總和 |
| | 上游與客戶端都只用 HTTP/1.1：每個下載各用一條上游連線，不讀內容的客戶端不會停住別人的下載 |
| | 連線期限：送出請求 60 秒、閒置 300 秒、不讀回應 120 秒 |
| | 容器記憶體上限 4 GB (`runtime/compose.yml`) |
| | 稽核佇列見[輸出](audit-log.md#輸出) |
| 竄改套件檔 | 套件檔一律原樣串流，不改寫網址，也不依 `Content-Encoding` 解壓 |
| 稽核遺漏 | 見[稽核紀錄的輸出](audit-log.md#輸出) |
| 網址未改寫 | `enforce` 模式下，metadata 不是 UTF-8 時回 502 |
| 編碼的 `/` | NuGet 索引與 PyPI 相對連結的路徑，任一段解碼後可疑或含 `/` 就視為無法辨識 |

設定 `upstreams` 時，也就是多個上游或私有 registry：

- **dependency confusion：私有上游故障時改用公有的同名套件**：只有套件的 metadata 回 404 才問下一個上游
    - 401、403、5xx、逾時、連線失敗回 502
    - redirect 不往下：查擁有者時回 502
    - 例外：`public_redirect = "next"` 的上游 redirect 到公有 registry 的同一個套件時，視為沒有而問下一個；不跟隨 redirect，見[設定](configuration.md#npmupstreamsnugetupstreams)
    - 直接請求時的 redirect 見上方「redirect 繞過」
- **以套件檔網址指定上游**：擁有者以套件為單位
    - 套件檔與其他 metadata 只向第一個有該套件的上游請求
    - 沒有 `~/{host}/` 轉發
- **憑證送到其他位置**：憑證只在建立上游請求時附加
    - 網址要在該上游的範圍之下：scheme、host、port、路徑前綴
    - 不跟隨 redirect
    - metadata 內指向其他位置的網址，Portia 不會去請求
- **service index 把資源指到其他位置**：NuGet 的資源網址不在該上游範圍內時不採用，回 502
- **客戶端指定憑證或目的地**：客戶端的 `Authorization`、`X-NuGet-ApiKey`、`Cookie` 與 query 不轉送
    - 路徑只能落在各上游的資源根之下
- **以索引 API 讀帳號或列舉私有套件**：索引不經白名單，所以只允許 npm 的 `-/ping`
    - `-/ping` 以原始路徑逐字元比對，不附憑證
    - `-/whoami`、`-/npm/v1/user`、`-/npm/v1/tokens`、`-/v1/search`、根路徑等回 403
    - NuGet 只有 Portia 產生的 service index，search 等不轉送
- **帶憑證的請求跳出 repository**：路徑段解碼後為 `.`、`..` 或含 `\` 時回 404
    - 無法辨識套件的請求不分 `mode` 回 403
- **憑證外洩**：憑證只在 `credential_file`，不在設定檔、環境變數、稽核、log
    - 網址含帳密時拒絕啟動
    - 上游的 401、403、5xx 不轉送 body
- **明文與私有 CA**：只接受 `https`
    - `http` 要設 `allow_http`
    - 私有 CA 要設 `ca_file`，該上游就只信任它
- **設定錯誤時不帶憑證照常服務**：`credential_file`、`ca_file` 讀不到或格式不符時拒絕啟動

## 已知限制

| 限制 | 影響 |
|---|---|
| NuGet search 主機不在預設 hosts | IDE 搜尋套件時直連 nuget.org |
| | restore 不受影響 |
| metadata 的 Content-Type 不含 json、html、xml | 不改寫網址，客戶端可能直連上游 |
| metadata 內的網址指向未列入 `hosts` 的主機 | 不改寫，客戶端直連，下載不經稽核 |
| 上游未提供 Content-Length | 完整下載可能記為 `stream-interrupted`，且無 sha256 |
| metadata 回應不壓縮 | 大型 packument 傳輸量較大 |
| `upstreams`：公有上游排在私有之前 | 任何人可在公有 registry 註冊同名套件取代私有套件 |
| | 順序由設定者負責 |
| `upstreams`：上游以 404 回應驗證失敗或權限不足 | 無法與「沒有這個套件」區分，會往下一個上游查 |
| `upstreams`：`public_redirect = "next"` 的上游以 redirect 到公有 registry 回應驗證失敗或權限不足 | 同上 |
| `upstreams`：有兩個以上的上游 | 套件檔與版本 metadata 的每個請求，都先對排在前面的上游各探測一次 metadata |
| | 「有這個套件」快取 60 秒；「沒有」與錯誤不快取，私有上游新增套件後立即以它為準 |
| | 延遲與上游負載隨上游數與檔案數增加 |
| `upstreams`：npm 的索引 API 只有 `-/ping` | `npm search`、`npm whoami`、`npm dist-tag ls` 等不可用 |
| | 安裝不受影響 |
| `upstreams`：學習模式期間 | 任何名稱都會依序查詢各上游，不在白名單的也一樣 |
| | 名稱也會送到私有 registry |
| `upstreams`：NuGet 只提供 `PackageBaseAddress` 與 `RegistrationsBaseUrl` | search、漏洞資訊 (`VulnerabilityInfo`)、catalog 不可用 |
| | restore 不受影響 |
| `upstreams`：NuGet 上游的資源不在 service index 所在目錄之下，`api.nuget.org` 除外 | 該上游不可用，回 502 |
| `upstreams`：NuGet 上游更換資源網址 | 最慢 5 分鐘後生效 |
| `upstreams`：metadata 內的網址指向上游資源根以外 | 不改寫，客戶端直連 |
| `upstreams`：憑證含空白或非 ASCII 字元 | 不支援 |
