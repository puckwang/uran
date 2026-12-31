# feature/project-thread-0uwm88

## 已確定的決定
- [x] 改善 `uran-sinks` 與 `scan_packages` 的七項 (Puck 2026-12-31)：PowerShell／Groovy／Razor、動態排序、外送環境變數標成高風險、Prompt Injection 的說法、減少誤報、`jq` 錯誤、說明哪些資料沒查

## 實作規格
- [x] `runtime/agent/sinks/text/`：沒有 ast-grep 語法的語言以 PCRE 逐行比對；Jenkins 步驟的指令可跨行
- [x] 類別 `exfil`：`exfil.awk` 把敘述接成一行，`exfil.jq` 在同一個檔案內追變數；排第一，測試的路徑也照列，核准頁為警告，不需要核准時通知
- [x] 官方函式庫以內容的 SHA-256 判斷 (`known-libraries.txt`)，Office 檔以開頭的 zip 判斷；略過的都列出原因
- [x] 只在 checkout 改過的 AI 設定檔分開列，不算進數量
- [x] `jq: Expected JSON value` 在目前版本重現不出來 (0.5.0 時檔名有空白會發生)，只補回歸測試
- [x] `scan_packages` 的 `not_looked_up_online` 說明沒查與仍檢查的資料

## 自行決定
- [x] 沒有新設定：沿用 `gitlab.static_scan`、`github.static_scan`
- [x] 函式庫的檔名不算數，清單內建、執行時不連網；沒有清單時不略過
- [x] `.docx`、`.pptx` 比照 `.xlsx`
- [x] 只把環境變數當網址的不列；token 放進 `Authorization` 的照列，由人判斷送到哪裡
- [x] shell 只看整份環境變數：shell 的變數幾乎都是環境變數，逐一列會太多
