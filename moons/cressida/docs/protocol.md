# 協定

輸入與輸出都是 JSON，不認得的輸入欄位拒絕。成功時 exit code 0；失敗時原因在 stderr，沒有 stdout。

## `scan`

輸入最多 128 MB、200 個檔案：

| 欄位 | 說明 |
|---|---|
| `files[]` | `path`、`old` (新增的檔案為 `null`)、`new`、`skipped` (沒有取出內容的原因)、`manifest` (同一個資料夾的 `package.json`，只用於 npm) |
| `options.lookup` | 是否查 deps.dev，預設 `true` |
| `options.min_age_days` | 發佈不到這麼多天標 `fresh`，預設 7 |
| `options.private` | 私有套件的名稱，可用 `*` |
| `options.ambiguous` | 設了私有 registry 的生態系 |
| `options.portia`、`options.registries` | Portia 與私有 registry 的網址：不算可疑的來源 |
| `options.lookup_seconds` | 查詢的總時限，預設 40 |

輸出：

| 欄位 | 說明 |
|---|---|
| `data_hours` | 每個生態系的漏洞資料幾小時前更新；還沒下載為 `null` |
| `vulns_unchecked` | 漏洞沒有比對的原因；沒有這個欄位才算比對過 |
| `files[]` | `path`、`error`、`manifest_mismatch`、`registries` (檔案新指定的非官方來源)、`unresolved` (新出現、沒有固定版本的相依) |
| `changed` | 新增或換版本的套件數 |
| `packages[]` | 見下表，最多 300 個，有問題的在前 |
| `omitted` | 沒有列出的套件數 |
| `existing_vulnerable` | 這次沒改、原本就有漏洞的套件數 |

`packages[]` 的欄位，沒有值時省略：

| 欄位 | 說明 |
|---|---|
| `ecosystem`、`name`、`version`、`files` | 生態系為 `npm`、`PyPI`、`NuGet`、`crates.io` |
| `from`、`existing` | 原本的版本；版本沒變但仍要列出 |
| `via`、`dev` | 由哪個直接相依帶進來；只在開發時用 |
| `license`、`license_class`、`license_from` | 分類為 `ok`、`weak`、`unknown`、`gpl`、`agpl`；升級前的授權 |
| `license_claimed` | 授權只有 lockfile 自己寫，沒有查證過 |
| `published`、`age_days`、`fresh` | 發佈時間 |
| `vulns[]` | `id`、`malware`、`severity`、`fixed` |
| `missing` | registry 上沒有這個版本 |
| `scripts` | 多出來的安裝腳本 |
| `source` | 可疑的下載來源 |
| `integrity` | `changed`：同一版的 hash 變了；`registry`：與 registry 公布的不同 |
| `unchecked`、`unchecked_detail` | 沒有上網查的原因：`private`、`maybe_private`、`other_source` (不是從 registry 下載)、`off`、`limit`、`timeout`、`failed` |

## `info`

- 輸入：`ecosystem`、`name`、`version` (省略時為最新版)、`options` (同 `scan`)
- 輸出：`name`、`version`、`missing`、`license`、`license_class`、`downloads`、`downloads_monthly` (`false` 為累計)、`stars`、`repo`、`repo_verified`、`first_days`、`version_days`、`scripts`、`vulns`、`unchecked`
