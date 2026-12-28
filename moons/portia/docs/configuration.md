# 設定

設定檔為 TOML，完整範例見 [`config/portia.example.toml`](../config/portia.example.toml)。

| 規則 | 說明 |
|---|---|
| 讀取順序 | `--config <path>` → `PORTIA_CONFIG` → `./portia.toml` → 內建預設值 |
| 未知欄位 | 直接報錯 |
| 變更生效 | 要重啟 |

## `[server]`

- `listen` (預設 `0.0.0.0:8080`)：監聽位址
- `public_url` (預設 無)：客戶端實際連線的網址
    - 任一啟用的生態系為 `enforce` 時必填
    - 未設定時依 Host header 推算，可被偽造
    - 對外 port 或網域改變時要跟著改
- `trust_forwarded` (預設 `false`)：信任 `X-Forwarded-*` header
    - 前面有 reverse proxy 時才開
    - 來源 IP 取 `X-Forwarded-For` 最後一個值
- `tls_cert`、`tls_key` (預設 未設定)：PEM 格式的 HTTPS 憑證鏈與私鑰
    - 見下方
- `registry_hosts` (預設 `false`)：客戶端把 npm registry 的主機名稱指到 Portia 時，依 `Host` 找出上游
    - 見下方
- `registry_tls_ports`、`registry_http_ports` (預設 `[]`)：`registry_hosts` 另外監聽的 port，IP 同 `listen`
    - HTTPS 的用同一張憑證，要先設定 `tls_cert`、`tls_key`
    - 不可為 0、重複或與 `listen` 相同

`registry_hosts = true`：

- **用途**：專案的 `.npmrc` 為 scope 指定 registry (`@corp:registry=https://npm.corp.example/npm/`) 時，npm 不用預設的 registry，lock 檔也記著那個網址。把該主機指到 Portia，不必改專案
- **`Host` 是某個 `npm.upstreams` 的主機與 port**：路徑視為那個 registry 自己的網址
    - 先查排在它前面的私有上游，有這個套件時以前面的為準；都沒有才由它回應，不查後面的上游
    - 連線的 scheme 也要相同：以 HTTPS 連線的不會對應到 `http` 的上游。HTTPS 只算 Portia 自己的 `tls_cert`，不看 `X-Forwarded-Proto`
    - 同一主機有多個上游時，用路徑前綴最長的
    - 不在任何上游路徑之下時回 404 `registry-path-not-configured`
    - 它回應的網址不改寫，lock 檔不變
- **`Host` 是 `registry.npmjs.org`**：視為 `/npm/`，依設定的順序查詢，私有套件名稱不會因此改向公有 registry 查詢
- **其他 `Host`**：不變
- 白名單、稽核、`[[clients]]` 相同；客戶端的 `Authorization` 不轉送

HTTPS：

- 兩者都設定才以 HTTPS 服務，支援 TLS 1.2 以上。
- 只設一個、讀不到或不成對時拒絕啟動。
- TLS 握手在背景進行，慢的連線不會擋住其他連線。
- 握手逾時 10 秒。
- NuGet 要求 repository signatures 的網址是 HTTPS。`public_url` 是 http 時，`dotnet restore` 會失敗，錯誤碼 NU1301。

## `[audit]`

- `stdout` (預設 `true`)：輸出到 stdout
- `dir` (預設 無)：同時寫入這個目錄
    - 每日一檔 `audit-YYYY-MM-DD.jsonl`，以 UTC 分日
    - append 寫入
- `retention_days` (預設 `0`)：檔案保留天數，含今天
    - 日期前進換檔時刪除更早的檔案
    - `0` 為全部保留
    - 只刪符合檔名格式的一般檔案

<!-- -->

- 刪除的基準日取「今天」與「既有檔案最新日期的隔天」中較早的一天。
- 所以主機時鐘跳到未來時，不會一次刪光歷史。
- 長時間沒有紀錄時會多保留一段時間，只會少刪。

格式見 [audit-log.md](audit-log.md)。

## `[learn]`

- `until_unix` (預設 無)：學習模式的到期時間，單位 unix 秒

<!-- -->

- 到期前，`enforce` 的生態系對不在白名單的套件只記錄、不阻擋，reason 為 `learn-mode`。
- 無法辨識的請求仍然拒絕。
- Portia 每個請求自行判斷是否到期，不需外部程序切回。
- 超過 24 小時拒絕啟動。
- 已過期的值視同未設定。

## `[npm]`、`[nuget]`、`[pypi]`

- `enabled` (預設 `true`)：是否啟用
- `upstream` (預設 見下表)：上游網址
    - 多個上游見 [`upstreams`](#npmupstreamsnugetupstreams)
- `hosts` (預設 見下表)：允許經 `~/{host}/` 轉發的位置
    - 可寫 `host`、origin 或帶路徑前綴的網址
    - 只寫 host 時預設 https
- `mode` (預設 `record`)：`record` 只記錄，`enforce` 不在白名單回 403
- `allow` (預設 `[]`)：白名單
    - 支援 `*`，版本全放行
- `restore_tarball_urls` (預設 `false`)：metadata 內的網址不改寫成 Portia
    - 只限 npm，不可與 `hosts` 併用
    - 有 `upstreams` 時只有公有 registry 的不改寫
    - 見下方

| 生態系 | `upstream` 預設 | `hosts` 預設 |
|---|---|---|
| npm | `https://registry.npmjs.org/` | 無 |
| nuget | `https://api.nuget.org/v3/index.json` | nuget.org：整個主機 |
| | | 其他來源：service index 所在目錄 |
| pypi | `https://pypi.org/simple/` | `files.pythonhosted.org` |

`restore_tarball_urls = true`：

- **npm metadata (packument)**：原樣轉送
    - `dist.tarball` 保留上游網址
    - `package-lock.json` 的 `resolved` 因此是 `registry.npmjs.org`
- **下載**：客戶端要設定 npm 的 `replace-registry-host`
    - npm 的預設值 `npmjs` 把 `registry.npmjs.org` 換成設定的 registry
    - 替換時保留路徑前綴
    - 仍經 Portia 下載
- **redirect、白名單、稽核**：不變
    - redirect 仍改寫回 Portia，改寫不了的回 502
- **不支援的客戶端，例如依 lock 網址下載的 yarn v1**：直連上游
    - 上游不在 egress 白名單時被擋

其他生態系的 lock 檔：

- NuGet 的 `packages.lock.json` 只有 hash，沒有網址。
- PyPI 的 `uv.lock`、`poetry.lock` 記錄 index 給的網址，也就是 Portia 的網址。

私有來源：

| 情況 | 行為 |
|---|---|
| PyPI 私有 index 的相對連結，例如 Nexus、devpi 的 `../../packages/...` | 對應到 upstream 的上一層目錄 |
| | 只轉發套件檔 |
| Nexus、Artifactory 等同一主機有多個 repository | `hosts` 要寫到 repository 路徑，例如 `https://nexus.local/repository/pypi/` |
| | 否則可經 proxy 存取同主機其他 repository 的檔案 |
| NuGet 私有來源的 resource 不在 service index 所在目錄之下 | 要在 `hosts` 明確列出，否則網址不會被改寫 |
| `upstream` 含帳密，例如 `https://user:pass@…` | 拒絕啟動 |
| | 需要驗證的來源改用下方的 `upstreams` |

## `[[npm.upstreams]]`、`[[nuget.upstreams]]`

設定多個上游，依設定檔中的順序查詢。以套件為單位，第一個有該套件的上游為準。PyPI 不支援。設定後，同一生態系再設 `upstream`、`hosts` 時拒絕啟動。

- `name` (必填)：小寫英數字與 `-`，最長 32 字元
    - 開頭不可為 `-`
    - 同一生態系內不重複
    - 寫入稽核的 `upstream_name`
- `url` (必填)：npm：registry 根網址
    - NuGet：結尾為 `.json` 的 service index 網址
    - 只接受 `https`
    - 不含帳密、query、fragment
- `auth` (預設 `none`)：`basic`：`Authorization: Basic`
    - `bearer`：`Authorization: Bearer`
    - `apikey`：`X-NuGet-ApiKey`，只限 NuGet
- `credential_file` (預設 無)：憑證檔：單行可見 ASCII，4096 bytes 以內
    - `basic` 為 `帳號:密碼`，密碼可含 `:`
    - 其餘為 token
    - `auth` 不是 `none` 時必填，是 `none` 時不可設
- `ca_file` (預設 無)：PEM 憑證，可放多張
    - 設定後這個上游只信任其中的 CA，不用系統的 CA
- `allow_http` (預設 `false`)：接受 `http://`
    - 請求與憑證以明文傳送
- `public_redirect` (預設 `"deny"`)：套件的 metadata redirect 到公有 registry 時的處理，見下方「redirect 到公有 registry」
    - `"deny"`：回 502
    - `"next"`：視為這個上游沒有這個套件，改查下一個上游
    - 其他值拒絕啟動

<!-- -->

- **啟動檢查**：網址不合規則、`credential_file` 或 `ca_file` 讀不到或格式不符時拒絕啟動
    - 錯誤訊息只含檔案路徑
- **往下一個上游**：只在上游對套件的 metadata 回 404，或 `public_redirect = "next"` 的上游 redirect 到公有 registry 時
    - 這裡的 metadata 是 npm 的 packument、NuGet 的 `{id}/index.json`
    - 401、403、5xx、其他 redirect、逾時、連線失敗不往下，回 502
    - 直接請求 metadata 時的 redirect 見下方「redirect」
- **上游回 5xx**：一律回 502，reason 為 `upstream-error`
    - 不轉送上游的 body
- **redirect**：不跟隨
    - `Location` 在該上游的資源根之下時，改寫回 Portia 轉給客戶端
    - 否則回 502，reason 為 `redirect-outside-proxy`；查擁有者時為 `upstream-probe-failed`
- **redirect 到公有 registry**：上游把找不到的套件這樣轉向時 (例如 GitLab 的 package forwarding)，在上游關閉讓它回 404，或設 `public_redirect = "next"`
    - `next` 只在套件的 metadata 回 301、302、303、307、308，且目標是公有 registry 上同一個套件的 metadata 時適用
    - 公有 registry 只指 `https://registry.npmjs.org` (npm)、`https://api.nuget.org` (NuGet)；host 完全相等、預設 port、不含帳密
    - 名稱不同 (npm 含大小寫不同)、套件檔、其他 host、多個 `Location` 都照上面拒絕
    - Portia 不向 redirect 的目標請求，下一個上游照設定的順序；之後都沒有時回 404
    - 白名單在查詢任何上游之前檢查，不受影響
    - 60 秒內確認過有這個套件 (查擁有者，或轉送 metadata 得到 2xx、304) 的上游不適用，照常回 502
    - 略過的上游記在稽核的 `deferred_upstreams`
- **套件檔與其他 metadata**：只向擁有該套件的上游請求
    - 有兩個以上的上游時，每個請求先依序以 metadata 查出擁有者 (「有」快取 60 秒)
- **索引：npm 的根路徑與 `-/` API**：只允許 `-/ping`
    - `-/ping` 逐字元比對原始路徑，編碼與大小寫變形都拒絕
    - `-/ping` 只問第一個上游，不附憑證
    - 其餘不分 `mode` 回 403，reason 為 `index-not-allowed`
    - 其餘包括 `-/whoami`、`-/npm/v1/user`、`-/npm/v1/tokens`、`-/v1/search` 等
    - npm、pnpm、yarn 安裝只用 packument 與套件檔
    - audit 是 POST，本來就拒絕
- **客戶端的 query**：不轉送
- **無法辨識的請求**：不分 `mode` 一律回 403
- **請求範圍**：npm：`url` 之下
    - NuGet：service index 所在目錄之下
    - `api.nuget.org` 為整個主機
    - 憑證只附在這個範圍內的請求
- **客戶端的 header**：只轉送 `Accept`、`User-Agent`、`If-None-Match`、`If-Modified-Since`
    - `Authorization` 等不轉送
- **`~/{host}/` 轉發**：不提供，回 403 或 404
- **NuGet 的 service index**：由 Portia 產生
    - 只含 `PackageBaseAddress` 與 `RegistrationsBaseUrl`
    - 兩者分別是 `{public}/nuget/v3/flat/`、`{public}/nuget/v3/registration/`
    - 各上游的 service index 快取 5 分鐘，讀取失敗快取 5 秒
- **上游回 401、403**：回 502，reason 為 `upstream-auth-failed`
    - 不轉送上游的 body

順序與 dependency confusion 的風險：

| 順序 | 風險 |
|---|---|
| 私有在前 | 私有 registry 故障時，該生態系的安裝全部失敗 |
| | 不改用公有的同名套件 |
| 公有在前 | 任何人可在公有 registry 註冊與私有套件同名的套件，取代它 |
| 私有在前，且 `public_redirect = "next"` | 私有套件被刪除，或憑證失效、權限不足而被轉向時，公有的同名套件會取代它 |

```toml
[[npm.upstreams]]
name = "nexus"
url = "https://nexus.example.internal/repository/npm-group/"
auth = "bearer"
credential_file = "/etc/portia/registry/nexus"

[[npm.upstreams]]
name = "public"
url = "https://registry.npmjs.org/"
```

## `[[clients]]`

依 TCP 連線的來源 IP 套用另一份白名單。uran 的每個 Environment 一筆。

- `name` (必填)：稽核紀錄的 `client_name`
    - 規則同上游名稱
- `ips` (必填)：來源 IP，要完全相等
    - 不支援網段
    - 同一個 IP 只能屬於一個 client
- `npm`、`nuget`、`pypi` (預設 `[]`)：該 client 的白名單
    - **取代**生態系的 `allow`，不是附加
    - `mode` 與學習模式沿用生態系的設定

| 情況 | 行為 |
|---|---|
| 來源 IP 符合某個 client | 用它的白名單 |
| 不符任何 client | 用生態系的 `allow` |
| 請求帶 `X-Forwarded-For` | 不影響對應，`trust_forwarded = true` 時也只看 TCP 來源 |
| 名稱不合法或重複、`ips` 空的、IP 重複或為 `0.0.0.0`、`::` | 拒絕啟動 |

```toml
[[clients]]
name = "web"
ips = ["10.231.0.11"]
npm = ["react", "@company/*"]
```

## 白名單

| 規則 | 說明 |
|---|---|
| 比對對象 | 正規化後的套件名稱，不看版本 |
| 萬用字元 | 只有 `*`，代表任意長度字元 |
| npm | 大小寫要完全相同：`JSONStream` 與 `jsonstream` 是不同套件，允許其中一個不會放行另一個 |
| | 網址中的 percent-encoding 解碼後比對：`%4aSONStream` 等同 `JSONStream` |
| | scoped 套件寫 `@scope/name` 或 `@scope/*` |
| NuGet | 不分大小寫，例：`Microsoft.*` |
| PyPI | 依 PEP 503 正規化：`Django` 等同 `django`，`zope.interface` 等同 `zope-interface` |
| 索引 | service index、search、ping 等索引不受白名單影響 |
| | 包括 npm 的 `-/` API、NuGet 的 JSON 文件與 search、PyPI 的 `simple/` 根索引 |
| | 設定 `upstreams` 的生態系只有 npm 的 `-/ping` 與 Portia 產生的 NuGet service index，見 [`upstreams`](#npmupstreamsnugetupstreams) |
| 無法辨識的請求 | 辨識不出套件且不是索引的請求，`enforce` 模式下一律拒絕 |
| | 名稱不符各生態系命名規則，也算辨識不出套件 |

```toml
[npm]
mode = "enforce"
allow = ["react", "react-dom", "@company/*", "lodash*"]
```

## 客戶端設定

以 uran 的設定 `https://portia:8443` 為例：

| 工具 | 設定 |
|---|---|
| npm | `npm config set registry https://portia:8443/npm/` |
| pnpm、yarn | `.npmrc`：`registry=https://portia:8443/npm/` |
| dotnet | `nuget.config` 的 package source 設為 `https://portia:8443/nuget/v3/index.json`，並移除 `nuget.org` |
| pip | `pip config set global.index-url https://portia:8443/pypi/simple/` |
| uv | `UV_INDEX_URL=https://portia:8443/pypi/simple/` |

dotnet 要用 HTTPS，見上方 HTTPS。pip 改用 http 時要加 `trusted-host`。正式環境見[上線前檢查](deployment.md#上線前檢查)。
