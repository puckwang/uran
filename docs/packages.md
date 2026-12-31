# 套件檢查

uran 在 checkout MR 與 push 時檢查改到的 lockfile：有沒有漏洞或惡意套件、授權能不能用、版本是不是剛發佈、下載來源對不對。預設只提醒，不擋下。

例：push 升級了 `axios`，核准的內容或通知會寫

```
"npm axios@1.14.1 from 1.13.0" (malware MAL-2026-1, needed by app)
```

## 什麼時候檢查

| 時機 | 檢查的套件 | 結果 |
|---|---|---|
| checkout GitLab 的 MR | 與目標分支的 merge base 相比，新增或換版本的 | agent 收到的 `packages` |
| push | 同[自動掃描的基準](code-analysis.md#自動掃描) | 需要核准時寫在核准的內容，否則記在任務，要注意的另外通知你；agent 也收到 |
| agent 呼叫 [`scan_packages`](mcp-tools.md#套件檢查) | 資料夾內全部的套件 | agent |
| 你審查套件：核准 `request_package`、勾選學到的套件 | 那個套件的最新版本 | 授權、下載數、star、原始碼、第一次發佈、漏洞 |

原本就有、這次沒改的套件只列有漏洞的數量；它是惡意套件，或下載來源、hash 被改過時仍會列出。

## 檢查什麼

| 項目 | 說明 | 通知你 |
|---|---|---|
| 惡意套件、已知漏洞 | 含間接相依，列出修好的版本 | 惡意、嚴重與高 |
| AGPL、SSPL、GPL 授權 | 升級後授權變嚴時附原本的授權 | 是 |
| 查不到或不認得的授權 | | 否 |
| 剛發佈的版本 | 發佈不到 `sca.min_age_days` 天 | 是 |
| 下載來源 | 不是官方或你設定的 registry，或網址指到別的套件 | 是 |
| hash | 同一版的 hash 變了，或與 registry 公布的不同 | 是 |
| registry 上沒有這個版本 | | 是 |
| `package.json` 與 `package-lock.json` 不一致 | 只比對直接相依 | 是 |
| 安裝腳本 | 這一版多出來的安裝步驟 | 否 |
| 沒寫固定版本的相依 | 例如 `requirements.txt` 的 `requests>=2`，列出名稱但查不了 | 否 |

- **授權**：`OR` 取最寬的，`AND` 取最嚴的。registry 與 deps.dev 不同時用較嚴的。LGPL、MPL 不提醒
- **沒有檢查到**：查詢失敗、讀不懂或換成 symlink 的檔案、漏洞資料超過 3 天沒更新都會寫出來，不當成沒有問題
- **全部的授權**：每種授權各有幾個套件，列在核准的內容與給 agent 的結果

### 認得的檔案

| 生態系 | 檔案 |
|---|---|
| npm | `package-lock.json`、`npm-shrinkwrap.json`、`yarn.lock`、`pnpm-lock.yaml`、`bun.lock` |
| PyPI | `uv.lock`、`poetry.lock`、`pdm.lock`、`Pipfile.lock`、`requirements*.txt` |
| NuGet | `packages.lock.json`；沒有時讀 `*.csproj`、`*.fsproj`、`*.vbproj`、`Directory.Packages.props`、`packages.config` |
| Cargo | `Cargo.lock` |

NuGet 的專案檔只有寫明版本的直接相依，間接相依不檢查。要完整檢查時開啟 `RestorePackagesWithLockFile`，並提交 `packages.lock.json`。

## 設定

| 設定 | 預設 | 說明 |
|---|---|---|
| `sca.enabled` | `true` | 關閉時不啟動檢查的容器；變更後要重新啟動 |
| `sca.license_agpl` | `warn` | AGPL、SSPL：`warn` 提醒、`ask` 要核准才能 push、`off` 不提醒 |
| `sca.license_gpl` | `warn` | GPL、EUPL、OSL 等，選項同上 |
| `sca.license_unknown` | `warn` | 查不到或不認得的授權，選項同上；私有套件不算 |
| `sca.min_age_days` | `7` | 0 到 365；0 為不提醒 |
| `sca.lookup` | `true` | 查 deps.dev；關閉時多數套件查不到授權 |
| `sca.private` | `[]` | 私有套件的名稱，可用 `*`，例如 `@acme/*`；不上網查 |

- 放寬 (關閉、提醒變少、`sca.lookup` 由關變開、增減 `sca.private` 的項目) 需 `--yes`。
- 授權設成 `ask` 時，oberon 先停下 push，檢查完再推。有要核准的授權，或授權沒有查證時 (查詢失敗、沒寫固定版本、只有 lockfile 自己寫、來源或 hash 可疑、分不出是不是私有)，停下來等你核准；主對話不能代為核准。

## 送出什麼

檢查在 [cressida](../moons/cressida/README.md) 容器內執行。它不持有 token，也讀不到 workspace。

- **漏洞**：每天下載 OSV 的資料 (約 270 MB)，在本機比對，不送出套件名稱
- **授權、發佈時間、下載數、star**：把套件名稱與版本送到 `registry.npmjs.org`、`pypi.org`、`api.nuget.org` 與 `api.deps.dev`
- **私有套件**：名稱符合 `sca.private`、來源是你設定的私有 registry 時不送出
    - 設了 [私有 registry](configuration.md#私有套件-registry) 而沒填 `sca.private` 時，從 lockfile 分不出是不是私有的套件也不送出；填了之後，其他的才會查
    - 沒查的是授權、發佈時間、安裝腳本、版本是否存在、hash 與 registry 是否相同。漏洞與惡意套件在本機比對，仍會列出，並標明沒有上網查其他資料

`sca.lookup` 關閉時不連 `api.deps.dev`，仍向 registry 查剛發佈的版本與 hash。

## 限制

- 下載數、star 與原始碼的網址由套件作者或公開網站提供，可以造假。deps.dev 沒有確認過的原始碼網址會標明「套件作者自己填的」。
- 沒有公告的惡意套件查不出來。
- 一次最多查 500 個套件的授權與發佈時間，超過的只比對漏洞並寫明。
- 自己改過授權文字、只在 repo 寫授權的套件，可能列為查不到。
- 這不是法律意見：授權能不能用，由你判斷。
