# 架構

Portia 代理 npm、NuGet、PyPI 的唯讀請求，以白名單過濾，每個請求都留下稽核紀錄。

## 範圍

| 版本 | 做 | 不做 |
|---|---|---|
| v0.1 | npm、NuGet V3、PyPI Simple API 唯讀轉發 | publish、NuGet V2 |
| | 套件名稱白名單，`record`／`enforce` 兩種模式 | 版本過濾、cooldown、聲望判斷 |
| | JSON Lines 稽核紀錄 | 使用者認證 |
| | 改寫回應內網址，讓套件檔都經過 proxy | cache、回應壓縮 |

## 請求流程

| # | 步驟 | 模組 | 備註 |
|---|---|---|---|
| 1 | 依路徑前綴選 adapter | `proxy` | `/npm/`、`/nuget/`、`/pypi/` |
| 2 | 檢查 method | `proxy` | 只允許 GET、HEAD |
| 3 | 路徑轉成上游網址 | `adapters` | `~/{host}/` 開頭者走 host 轉發 |
| 4 | 辨識套件、版本、請求類型 | `adapters` | |
| 5 | 正規化名稱後比對白名單 | `adapters`、`policy` | |
| 6 | 拒絕回 403，允許則請求上游 | `proxy` | |
| 7 | metadata 整份改寫網址後回傳 | `proxy` | json、html、xml |
| 8 | 套件檔串流轉送，同時計算 sha256 | `proxy` | |
| 9 | 寫入稽核紀錄 | `audit` | 串流結束或中斷時寫入 |

## 模組

`src/` 下：

| 模組 | 職責 |
|---|---|
| `main` | 讀設定、啟動 server、graceful shutdown |
| `config` | TOML 設定 |
| `proxy` | 共通轉發流程 |
| `policy` | 白名單與 `*` 比對 |
| `audit` | 稽核紀錄寫入 stdout 與每日檔案 |
| `adapters` | `Adapter` trait、`Hosts`、各生態系的協定細節 |

## Adapter

新增生態系只需實作 `Adapter`，再於 `proxy` 註冊。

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

上游回應中的網址改寫成指向 proxy (`{public}` 為 `server.public_url`)，否則客戶端會直接向上游下載，繞過白名單與稽核。

| 上游 | 改寫後 |
|---|---|
| `https://registry.npmjs.org/react/-/react-19.0.0.tgz` | `{public}/npm/react/-/react-19.0.0.tgz` |
| `https://api.nuget.org/v3-flatcontainer/` | `{public}/nuget/~/api.nuget.org/v3-flatcontainer/` |
| `https://files.pythonhosted.org/packages/…` | `{public}/pypi/~/files.pythonhosted.org/packages/…` |

## 安全設計

| 風險 | 做法 |
|---|---|
| 被當成開放 proxy | `~/{host}/` 只轉發到 `hosts` 列出的位置，可限定路徑前綴；不跟隨 redirect |
| 同主機其他 repository | NuGet 私有來源預設只允許 service index 所在目錄 |
| 以 query 換取其他物件 | 套件檔請求不轉送 query |
| 繞過白名單 | 見[白名單](configuration.md#白名單)的「無法辨識的請求」 |
| 名稱解析差異 | 名稱依各生態系規則嚴格驗證，只接受協定定義的路徑結構；解碼後含 `..`、`%`、`\` 的路徑視為無法辨識 |
| redirect 繞過 | 上游 redirect 到 proxy 以外的位置時回 502 |
| 名稱混淆 | 依各生態系規則正規化，見[白名單](configuration.md#白名單) |
| 偽造 Host header | `enforce` 模式必須設定 `public_url` |
| 偽造稽核 IP | 需開啟 `trust_forwarded`，且只取 `X-Forwarded-For` 最後一個值 |
| 資源耗盡 | metadata 上限 64 MB、同時最多 32 份；上游讀取逾時 60 秒；稽核佇列見[輸出](audit-log.md#輸出) |
| 竄改套件檔 | 套件檔一律原樣串流，不做網址改寫 |
| 稽核遺漏 | 見[稽核紀錄的輸出](audit-log.md#輸出) |
| 網址未改寫 | `enforce` 模式下，metadata 不是 UTF-8 時回 502 |
| 編碼的 `/` | NuGet 索引與 PyPI 相對連結的路徑，任一段解碼後可疑或含 `/` 即視為無法辨識 |

## 已知限制

| 限制 | 影響 |
|---|---|
| NuGet search 主機不在預設 hosts | IDE 搜尋套件時直連 nuget.org；restore 不受影響 |
| metadata 的 Content-Type 不含 json、html、xml | 不改寫網址，客戶端可能直連上游 |
| metadata 內的網址指向未列入 `hosts` 的主機 | 不改寫，客戶端直連，下載不經稽核 |
| 上游未提供 Content-Length | 完整下載可能記為 `stream-interrupted`，且無 sha256 |
| metadata 回應不壓縮 | 大型 packument 傳輸量較大 |
