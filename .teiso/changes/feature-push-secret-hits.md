# feature/push-secret-hits

(本紀錄只含併入的自動壓縮變更；原 `feature/auto-compact-window`)

## 已確定的決定
- [x] 預設維持 1M context，自動壓縮容量 400k (`CLAUDE_CODE_AUTO_COMPACT_WINDOW=400000`) (Puck 2026-12-21：「自動壓縮 照建議，1M + 400k 壓縮」)
- [x] `compact` 百分比只用來關閉，`compact_tokens` 最小值統一 100000，含 `tune_self` (同上，研究建議第 3 點)
- [x] 自動壓縮的 commit 併進 PR 49 (`feature/push-secret-hits`) 並 push (Puck 2026-12-21 選擇卡)
- [x] 採事後審查：文件與 code 一起完成，合併前由 Puck 審查

## 實作規格
- `session_env`：`compact == Some(0)` 帶 `DISABLE_AUTO_COMPACT=1`；其他一律帶 `CLAUDE_CODE_AUTO_COMPACT_WINDOW` = 範圍內的 `compact_tokens`，否則 400000。不再帶 `CLAUDE_AUTOCOMPACT_PCT_OVERRIDE`
- 沒有 `agents.<名稱>` 的 Agent 以 `AgentEntry::default()` 產生 env (也帶 400000)
- 設定遷移 `2026122101_compact_window`：`compact` 為整數 1..=100 時刪除；`compact_tokens` 為整數 0..100000 時改為 100000；其他值不動，交給設定檢查

## 自行決定的細項
- `tune_self` 移除 `compact` (只剩關閉一個值，關閉會增加用量，不屬於省用量的調整)
- WebUI 容量選單加 1M 選項；「自動壓縮」選單只剩開啟、關閉
