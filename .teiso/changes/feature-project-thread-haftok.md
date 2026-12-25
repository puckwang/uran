# feature/project-thread-haftok

## 已確定的決定
- [x] 加強 uran 內建的靜態掃描：補規則、減誤報，並由 uran 自動掃描 (Puck 2026-12-24 決定卡)。自動掃描的設計另外核准後再實作
- [x] 只通知，不擋

## 實作規格
- [x] `uran-sinks` 補 TypeScript、Python、C#、Rust 的規則；新增 `supply`、`secret`、`hidden` 三類
- [x] 只由全大寫常數組成的 regex、SQL 不列
- [x] 測試程式的項目排在最後，另外計數，不隱藏 (不能藉測試的路徑藏東西)

## 自行決定
- [x] `secret` 不顯示值；同一行其他類別的片段也不顯示
- [x] 先存進變數的 SQL 以「SQL 開頭的組出來的字串」比對，不追資料流
- [x] Rust 的一般讀檔與 HTTP 請求仍不列 (雜訊多)；React 的 `href={變數}` 也不列
- [x] 第三方 action 才要求 SHA：`actions/`、`github/` 不列
- [x] 文字比對以副檔名略過 binary，不看內容：放一個 NUL 不能讓檔案不檢查
- [x] shell 的 `eval` 與下載後執行以文字比對：沒有副檔名的 script 也看得到
- [x] 看不見的字元不含 U+200C、U+200D：emoji 與部分語言會用到
