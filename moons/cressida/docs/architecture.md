# 架構

cressida 是常駐的容器，平常只更新漏洞資料。每次檢查由 core 以 `exec` 執行一次性的子指令，內容從 stdin 送入，結果由 stdout 取回；不開 port。

| 子指令 | 作用 |
|---|---|
| `serve` | 每天更新漏洞資料，寫心跳檔 |
| `scan` | 比對新舊 lockfile |
| `info` | 一個套件的資料，給審查套件的人看 |
| `health` | 心跳檔是否在期限內更新 |

## `scan` 的流程

```mermaid
flowchart TD
  IN["新舊 lockfile"] --> TMP["寫到 tmpfs<br/>檔名由 cressida 決定"]
  TMP --> OSV["OSV-Scanner，離線"]
  DB[("/data<br/>OSV 資料")] --> OSV
  IN --> LOCK["lockfile 的 parser<br/>來源、hash、相依關係"]
  OSV --> DIFF["新增或換版本的套件"]
  LOCK --> DIFF
  DIFF --> LOOK["registry、deps.dev<br/>授權、發佈時間、hash"]
  LOOK --> OUT["結果，有問題的在前"]
```

- **確認真的比對過**：每次掃描另放每個生態系一個已知有漏洞的套件，掃不出它時，結果標明沒有比對漏洞。OSV-Scanner 讀不到資料時不一定回報錯誤
- **NuGet 專案檔**：沒有 `packages.lock.json` 時，把寫明版本的直接相依轉成 OSV-Scanner 讀得懂的格式

## 資料來源

| 主機 | 用途 |
|---|---|
| `osv-vulnerabilities.storage.googleapis.com` | 四個生態系的漏洞與惡意套件，每天下載；沒有變更時不重新下載 |
| `registry.npmjs.org`、`pypi.org`、`api.nuget.org` | 授權、發佈時間、安裝腳本、hash |
| `api.deps.dev` | 授權、發佈時間、下載數、star、確認過的原始碼；`lookup` 為 `false` 時不連 |

## 安全設計

- **端點寫死**：不使用 lockfile 裡的網址，不跟隨 redirect；名稱與版本編碼後才放進網址，含 `.`、`..` 段的拒絕
- **不執行 repo 的內容**：不呼叫套件管理工具，requirements 的 `-r`、`-c` 不讀別的檔案
- **OSV-Scanner**：環境變數全部清掉，所以沒有 proxy、連不到網路；限 90 秒
- **私有套件不送出**：名稱符合 `private`，或來源是 `registries` 的只比對漏洞
- **失敗不當成通過**：查詢失敗、逾時、超過上限與讀不懂的檔案各自標明
- **輸出**：只留可見的 ASCII，去掉 Markdown 與 HTML 的符號並限制長度
- **漏洞資料**：先寫暫存檔，確認是完整的 ZIP 才取代舊的
