# 設定

設定檔為 TOML，完整範例見 [`config/portia.example.toml`](../config/portia.example.toml)。

| 規則 | 說明 |
|---|---|
| 讀取順序 | `--config <path>` → `PORTIA_CONFIG` → `./portia.toml` → 內建預設值 |
| 未知欄位 | 直接報錯 |
| 變更生效 | 需重啟 |

## `[server]`

| 欄位 | 預設 | 說明 | 備註 |
|---|---|---|---|
| `listen` | `0.0.0.0:8080` | 監聽位址 | |
| `public_url` | 無 | 客戶端看到的網址 | 任一生態系為 `enforce` 時必填；未設定時依 Host header 推算，可被偽造 |
| `trust_forwarded` | `false` | 信任 `X-Forwarded-*` header | 前面有 reverse proxy 時才開；來源 IP 取 `X-Forwarded-For` 最後一個值 |
| `tls_cert`、`tls_key` | 未設定 | HTTPS 的憑證鏈與私鑰 (PEM) | 兩者都設定才以 HTTPS 服務 (rustls、ring、TLS 1.2 以上)；只設一個、讀不到或不成對時拒絕啟動。TLS 握手在背景進行 (逾時 10 秒)，慢的連線不會擋住其他連線。NuGet 要求 repository signatures 的網址是 HTTPS，所以 `public_url` 是 http 時 `dotnet restore` 會失敗 (NU1301) |

## `[audit]`

| 欄位 | 預設 | 說明 |
|---|---|---|
| `stdout` | `true` | 輸出到 stdout |
| `dir` | 無 | 同時寫入此目錄，每日一檔 `audit-YYYY-MM-DD.jsonl` |
| `retention_days` | `0` | 檔案保留天數 (含今天，以 UTC 分日)；日期前進換檔時刪除更早的 `audit-YYYY-MM-DD.jsonl`。`0` 為全部保留；只刪符合檔名格式的一般檔案 |

> 備註：刪除的基準日取「今天」與「既有檔案最新日期的隔天」兩者較早者。主機時鐘跳到未來時不會一次刪光歷史；長時間沒有紀錄時則會多保留一段時間 (只會少刪)。

格式見 [audit-log.md](audit-log.md)。

## `[learn]`

| 欄位 | 預設 | 說明 |
|---|---|---|
| `until_unix` | 無 | 學習模式的到期時間 (unix 秒)。到期前，`enforce` 的生態系對不在白名單的套件只記錄、不阻擋 (reason `learn-mode`)；無法辨識的請求仍拒絕。到期由 Portia 每個請求自行判斷，不需外部程序切回。超過 24 小時拒絕啟動；已過期的值視同未設定 |

## `[npm]`、`[nuget]`、`[pypi]`

| 欄位 | 預設 | 說明 | 備註 |
|---|---|---|---|
| `enabled` | `true` | 是否啟用 | |
| `upstream` | 見下表 | 上游網址 | |
| `hosts` | 見下表 | 允許經 `~/{host}/` 轉發的位置 | 可寫 `host`、origin 或帶路徑前綴的網址；只寫 host 時預設 https |
| `mode` | `record` | `record` 只記錄，`enforce` 不在白名單回 403 | |
| `allow` | `[]` | 白名單 | 支援 `*`，版本全放行 |

| 生態系 | `upstream` 預設 | `hosts` 預設 |
|---|---|---|
| npm | `https://registry.npmjs.org/` | 無 |
| nuget | `https://api.nuget.org/v3/index.json` | nuget.org 為整個主機；其他來源為 service index 所在目錄 |
| pypi | `https://pypi.org/simple/` | `files.pythonhosted.org` |

> 備註：PyPI 私有 index (Nexus、devpi) 的相對連結，例如 `../../packages/...`，會對應到 upstream 的上一層目錄，只轉發套件檔。

> 備註：Nexus、Artifactory 等同一主機有多個 repository 時，`hosts` 務必寫到 repository 路徑，例如 `https://nexus.local/repository/pypi/`，否則可經 proxy 存取同主機其他 repository 的檔案。NuGet 私有來源的 resource 若不在 service index 所在目錄之下，需在 `hosts` 明確列出，否則網址不會被改寫。

## 白名單

| 規則 | 說明 |
|---|---|
| 比對對象 | 正規化後的套件名稱，不看版本 |
| 萬用字元 | 只有 `*`，代表任意長度字元 |
| npm | 區分大小寫；scoped 套件寫 `@scope/name` 或 `@scope/*` |
| NuGet | 不分大小寫，例：`Microsoft.*` |
| PyPI | 依 PEP 503 正規化：`Django` 等同 `django`，`zope.interface` 等同 `zope-interface` |
| 非套件請求 | service index、search、ping 不受白名單影響 |
| 無法辨識的請求 | `enforce` 模式下，辨識不出套件且不是索引的請求一律拒絕 |
| 名稱格式 | 不符各生態系命名規則的名稱視為無法辨識 |

> 備註：npm 的 `JSONStream` 與 `jsonstream` 是不同套件，所以不轉小寫。索引包括 npm 的 `-/` API、NuGet 的 JSON 文件與 search、PyPI 的 `simple/` 根索引。

```toml
[npm]
mode = "enforce"
allow = ["react", "react-dom", "@company/*", "lodash*"]
```

## 客戶端設定

以 proxy 位於 `http://portia:8080` 為例：

| 工具 | 設定 |
|---|---|
| npm | `npm config set registry http://portia:8080/npm/` |
| pnpm、yarn | `.npmrc`：`registry=http://portia:8080/npm/` |
| dotnet | `nuget.config` 的 package source 設為 `http://portia:8080/nuget/v3/index.json`，並移除 `nuget.org` |
| pip | `pip config set global.index-url http://portia:8080/pypi/simple/` |
| uv | `UV_INDEX_URL=http://portia:8080/pypi/simple/` |

> 備註：使用 http 時，pip 需加 `trusted-host`，dotnet 需在 source 加 `allowInsecureConnections="true"`。正式環境建議前面放 TLS reverse proxy，並設定 `public_url`。
