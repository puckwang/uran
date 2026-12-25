# feature/auto-static-scan

## 已確定的決定
- [x] checkout MR 與 push 前由 uran 自動跑 `uran-sinks`，核准卡片顯示結果 (Puck 2026-12-24 決定卡)
- [x] 只通知，不擋
- [x] 在 oberon 內執行，不另開容器 (Puck 2026-12-24 決定卡；後果：持有 token 的服務要解析不可信的程式碼)

## 實作規格
- [x] `uran-sinks` 加 `--lines` 與 `--json`，oberon 不需要工作目錄
- [x] oberon image 加入 ast-grep 的 musl 版 (固定 SHA-256) 與 bash、jq、GNU 工具；規則唯讀掛載
- [x] 掃描在另一個程序：清掉環境變數，限制時間、記憶體、檔案數與大小；oberon 設為不可 dump
- [x] core 重新驗證結果，寫進核准摘要、任務事件、通知與 agent 的回覆
- [x] 設定 `gitlab.static_scan`、`github.static_scan`，預設開

## 自行決定
- [x] 關閉設定算放寬，需 `--yes`：會少掉核准頁的提示
- [x] 不需要核准的 push 只在有 `supply`、`secret`、`hidden` 時通知；不列入鈴鐺，避免太吵
- [x] 核准頁把結果列為一般欄位，不是警告；掃描的位置不擠掉 CI 檔案清單
- [x] 失敗、逾時、結果格式不對時寫明「沒有掃描」，不寫成沒找到
- [x] 核准後推送的是同一個 commit，不重複掃描；因秘密被擋下的 push 不掃
- [x] GitHub 只有 push 掃描：connector 還沒有 checkout PR
